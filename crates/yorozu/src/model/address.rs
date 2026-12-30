//! Reads the URL of a database, such as `postgres://user@host:5432/shop`.

use std::path::PathBuf;

use yorozu_core::{Engine, Tls};

/// The parts of a URL. A URL does not need to contain all parts.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Address {
    pub engine: Engine,
    /// The path of a SQLite file.
    pub file: Option<PathBuf>,
    pub host: String,
    pub port: Option<u16>,
    pub user: String,
    pub password: Option<String>,
    pub database: Option<String>,
    pub tls: Option<Tls>,
}

/// Reads a URL. Returns `None` if the text is not the URL of a database that
/// Yorozu supports.
pub fn parse_address(text: &str) -> Option<Address> {
    let (scheme, rest) = text.trim().split_once(':')?;
    // JDBC adds a scheme before the scheme of the database.
    if scheme.eq_ignore_ascii_case("jdbc") {
        return parse_address(rest);
    }
    let engine = match scheme.to_ascii_lowercase().as_str() {
        "mysql" | "mariadb" | "mysql2" => Engine::MySql,
        "postgres" | "postgresql" => Engine::PostgreSql,
        "sqlite" | "sqlite3" | "file" => Engine::Sqlite,
        "sqlserver" | "mssql" => Engine::SqlServer,
        _ => return None,
    };
    if engine == Engine::Sqlite {
        let path = rest.strip_prefix("//").unwrap_or(rest);
        let path = path.split('?').next().unwrap_or(path);
        return (!path.is_empty()).then(|| Address {
            file: Some(PathBuf::from(decode(path))),
            ..Address::empty(engine)
        });
    }
    let rest = rest.strip_prefix("//")?;
    // SQL Server separates its options with semicolons.
    let (rest, options) = match rest.find(['?', ';']) {
        Some(position) => (&rest[..position], &rest[position + 1..]),
        None => (rest, ""),
    };
    let (authority, path) = rest.split_once('/').unwrap_or((rest, ""));
    // A password can contain an at sign.
    let (sign_in, server) = match authority.rsplit_once('@') {
        Some((sign_in, server)) => (sign_in, server),
        None => ("", authority),
    };
    let (user, password) = match sign_in.split_once(':') {
        Some((user, password)) => (user, Some(decode(password))),
        None => (sign_in, None),
    };
    let (host, port) = split_port(server)?;
    let mut address = Address {
        host,
        port,
        user: decode(user),
        password,
        database: Some(decode(path)).filter(|name| !name.is_empty()),
        ..Address::empty(engine)
    };
    for (name, value) in options
        .split(['&', ';'])
        .filter_map(|option| option.split_once('='))
    {
        address.set_option(&name.to_ascii_lowercase(), &decode(value));
    }
    Some(address)
}

impl Address {
    fn empty(engine: Engine) -> Self {
        Self {
            engine,
            file: None,
            host: String::new(),
            port: None,
            user: String::new(),
            password: None,
            database: None,
            tls: None,
        }
    }

    fn set_option(&mut self, name: &str, value: &str) {
        match name {
            "sslmode" | "ssl-mode" => {
                self.tls = match value.to_ascii_lowercase().as_str() {
                    "disable" | "disabled" => Some(Tls::Off),
                    "verify-ca" | "verify-full" | "verify_ca" | "verify_identity" => {
                        Some(Tls::Verified { ca_file: None })
                    }
                    _ => Some(Tls::Unverified),
                };
            }
            "database" | "databasename" => self.database = Some(value.to_owned()),
            "user" => self.user = value.to_owned(),
            "password" => self.password = Some(value.to_owned()),
            _ => {}
        }
    }
}

/// Separates the port from the name or from an IPv6 address in brackets.
fn split_port(server: &str) -> Option<(String, Option<u16>)> {
    if let Some(rest) = server.strip_prefix('[') {
        let (host, port) = rest.split_once(']')?;
        let port = match port.strip_prefix(':') {
            Some(port) => Some(port.parse().ok()?),
            None => None,
        };
        return Some((host.to_owned(), port));
    }
    match server.split_once(':') {
        Some((host, port)) => Some((decode(host), Some(port.parse().ok()?))),
        None => Some((decode(server), None)),
    }
}

/// Replaces sequences such as `%40`.
fn decode(text: &str) -> String {
    let digit = |byte: Option<&u8>| byte.and_then(|byte| char::from(*byte).to_digit(16));
    let bytes = text.as_bytes();
    let mut decoded = Vec::with_capacity(bytes.len());
    let mut position = 0;
    while let Some(&byte) = bytes.get(position) {
        let value = (byte == b'%')
            .then(|| Some(digit(bytes.get(position + 1))? * 16 + digit(bytes.get(position + 2))?))
            .flatten()
            .and_then(|value| u8::try_from(value).ok());
        match value {
            Some(value) => {
                decoded.push(value);
                position += 3;
            }
            None => {
                decoded.push(byte);
                position += 1;
            }
        }
    }
    String::from_utf8_lossy(&decoded).into_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_complete_url_has_all_parts() {
        let address =
            parse_address("postgres://mina:a%40b@db.example.com:5433/shop?sslmode=verify-full&x=1")
                .unwrap();
        assert_eq!(address.engine, Engine::PostgreSql);
        assert_eq!(address.host, "db.example.com");
        assert_eq!(address.port, Some(5433));
        assert_eq!(address.user, "mina");
        assert_eq!(address.password.as_deref(), Some("a@b"));
        assert_eq!(address.database.as_deref(), Some("shop"));
        assert_eq!(address.tls, Some(Tls::Verified { ca_file: None }));
    }

    #[test]
    fn a_short_url_leaves_parts_out() {
        let address = parse_address(" mysql://localhost ").unwrap();
        assert_eq!(address.engine, Engine::MySql);
        assert_eq!((address.host.as_str(), address.port), ("localhost", None));
        assert_eq!((address.user.as_str(), address.password), ("", None));
        assert_eq!((address.database, address.tls), (None, None));
    }

    #[test]
    fn other_forms_work() {
        let address = parse_address("jdbc:sqlserver://db:1433;databaseName=shop;user=sa").unwrap();
        assert_eq!(address.engine, Engine::SqlServer);
        assert_eq!(address.database.as_deref(), Some("shop"));
        assert_eq!(address.user, "sa");
        let address = parse_address("postgresql://a:b@c@[::1]:5432/x").unwrap();
        assert_eq!((address.host.as_str(), address.port), ("::1", Some(5432)));
        assert_eq!(address.password.as_deref(), Some("b@c"));
        let address = parse_address("sqlite:///tmp/my%20shop.db").unwrap();
        assert_eq!(address.file, Some(PathBuf::from("/tmp/my shop.db")));
    }

    #[test]
    fn other_texts_are_not_an_address() {
        for text in [
            "",
            "shop",
            "https://example.com",
            "mysql://host:port",
            "sqlite:",
            "mysql:x",
        ] {
            assert_eq!(parse_address(text), None, "{text}");
        }
    }
}
