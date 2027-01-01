//! Reads the URL of a database, such as `postgres://user@host:5432/shop`.

use std::path::PathBuf;

use yorozu_core::{DatabaseKind, Engine, StoreKind, Tls, store::dynamodb::region_of_host};

/// The port of Neo4j for its own protocol. Yorozu uses the HTTP API at another port.
const BOLT_PORT: u16 = 7687;
/// The end of the names of the servers of Neo4j AuraDB, which use the standard port of HTTPS.
const AURA_DOMAIN: &str = ".databases.neo4j.io";
const HTTP_PORT: u16 = 80;
const HTTPS_PORT: u16 = 443;
/// The ports of Neo4j for its HTTP API, without and with encryption. Another port of a web
/// address belongs to a search engine.
const NEO4J_PORTS: [u16; 2] = [7474, 7473];
/// The explanation for a web address with a path.
const PATH_IGNORED: &str = "Yorozu uses only the host and the port of the URL. It does not \
                            support a path, for example the path of a reverse proxy.";

/// The parts of a URL. A URL does not need to contain all parts.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Address {
    pub kind: DatabaseKind,
    /// The path of a SQLite file.
    pub file: Option<PathBuf>,
    pub host: String,
    pub port: Option<u16>,
    pub user: String,
    pub password: Option<String>,
    pub database: Option<String>,
    pub tls: Option<Tls>,
    /// Whether the name of the server stands for a list of servers in the DNS.
    pub is_seed_list: bool,
    /// The options of a MongoDB cluster that have no field.
    pub options: String,
    /// The reason why the app does not use a part of the URL.
    pub problem: Option<&'static str>,
}

/// Reads a URL. Returns `None` if the text is not the URL of a database that
/// Yorozu supports.
pub fn parse_address(text: &str) -> Option<Address> {
    let (scheme, rest) = text.trim().split_once(':')?;
    // JDBC adds a scheme before the scheme of the database.
    if scheme.eq_ignore_ascii_case("jdbc") {
        return parse_address(rest);
    }
    let scheme = scheme.to_ascii_lowercase();
    let (kind, tls) = read_scheme(&scheme)?;
    if kind == DatabaseKind::Sql(Engine::Sqlite) {
        let path = rest.strip_prefix("//").unwrap_or(rest);
        let path = path.split('?').next().unwrap_or(path);
        return (!path.is_empty()).then(|| Address {
            file: Some(PathBuf::from(decode(path))),
            ..Address::empty(kind)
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
    // Each server of a cluster knows the complete list.
    let server = match kind {
        DatabaseKind::Store(StoreKind::MongoDb | StoreKind::Cassandra) => {
            server.split(',').next().unwrap_or(server)
        }
        _ => server,
    };
    let (host, port) = split_port(server)?;
    let web_port = match scheme.as_str() {
        "http" => Some(HTTP_PORT),
        "https" => Some(HTTPS_PORT),
        _ => None,
    };
    let region = web_port.and_then(|_| region_of_host(&host).map(str::to_owned));
    let kind = match port {
        _ if region.is_some() => DatabaseKind::Store(StoreKind::DynamoDb),
        Some(port) if web_port.is_some() && NEO4J_PORTS.contains(&port) => {
            DatabaseKind::Store(StoreKind::Neo4j)
        }
        _ => kind,
    };
    let mut address = Address {
        host,
        port: port.or(web_port),
        user: decode(user),
        password,
        tls,
        ..Address::empty(kind)
    };
    if web_port.is_some() || kind == DatabaseKind::Store(StoreKind::Search) {
        // The path and the options of a web address do not describe a connection.
        address.problem = (!path.is_empty()).then_some(PATH_IGNORED);
        address.database = region;
        return Some(address);
    }
    address.database = Some(decode(path)).filter(|name| !name.is_empty());
    address.is_seed_list = scheme == "mongodb+srv";
    for option in options.split(['&', ';']) {
        let Some((name, value)) = option.split_once('=') else {
            continue;
        };
        let (name, value) = (name.to_ascii_lowercase(), decode(value));
        if kind != DatabaseKind::Store(StoreKind::MongoDb) {
            address.set_option(&name, &value);
        } else if !address.set_cluster_option(&name, &value) {
            let separator = if address.options.is_empty() { "" } else { "&" };
            address.options = format!("{}{separator}{option}", address.options);
        }
    }
    if kind == DatabaseKind::Store(StoreKind::Neo4j) {
        address.port = match address.port {
            _ if address.host.ends_with(AURA_DOMAIN) => Some(HTTPS_PORT),
            Some(BOLT_PORT) => None,
            port => port,
        };
    }
    Some(address)
}

/// Returns the database and the encryption that a scheme stands for.
fn read_scheme(scheme: &str) -> Option<(DatabaseKind, Option<Tls>)> {
    let sql = |engine| (DatabaseKind::Sql(engine), None);
    let store = |kind, tls| (DatabaseKind::Store(kind), Some(tls));
    let verified = Tls::Verified { ca_file: None };
    Some(match scheme {
        "mysql" | "mariadb" | "mysql2" => sql(Engine::MySql),
        "postgres" | "postgresql" => sql(Engine::PostgreSql),
        "sqlite" | "sqlite3" | "file" => sql(Engine::Sqlite),
        "sqlserver" | "mssql" => sql(Engine::SqlServer),
        "mongodb" => store(StoreKind::MongoDb, Tls::Off),
        "mongodb+srv" => store(StoreKind::MongoDb, verified),
        "redis" | "valkey" => store(StoreKind::Redis, Tls::Off),
        "rediss" | "valkeys" => store(StoreKind::Redis, verified),
        "neo4j" | "bolt" => store(StoreKind::Neo4j, Tls::Off),
        "neo4j+s" | "bolt+s" => store(StoreKind::Neo4j, verified),
        "neo4j+ssc" | "bolt+ssc" => store(StoreKind::Neo4j, Tls::Unverified),
        "cassandra" | "cql" => store(StoreKind::Cassandra, Tls::Off),
        // The host and the port of a web address decide between DynamoDB, Neo4j, and a search
        // engine.
        "elasticsearch" | "opensearch" | "es" | "http" => store(StoreKind::Search, Tls::Off),
        "https" => store(StoreKind::Search, verified),
        _ => return None,
    })
}

impl Address {
    fn empty(kind: DatabaseKind) -> Self {
        Self {
            kind,
            file: None,
            host: String::new(),
            port: None,
            user: String::new(),
            password: None,
            database: None,
            tls: None,
            is_seed_list: false,
            options: String::new(),
            problem: None,
        }
    }

    /// Reads an option of MongoDB. Returns `false` if no field contains the option.
    fn set_cluster_option(&mut self, name: &str, value: &str) -> bool {
        let is_on = value.eq_ignore_ascii_case("true");
        let ca_file = match &self.tls {
            Some(Tls::Verified { ca_file }) => ca_file.clone(),
            _ => None,
        };
        match name {
            "tls" | "ssl" => {
                self.tls = Some(match &self.tls {
                    _ if !is_on => Tls::Off,
                    Some(Tls::Unverified) => Tls::Unverified,
                    _ => Tls::Verified { ca_file },
                });
            }
            "tlsinsecure" | "tlsallowinvalidcertificates" => {
                if is_on {
                    self.tls = Some(Tls::Unverified);
                }
            }
            "tlscafile" => {
                let ca_file = Some(PathBuf::from(value));
                self.tls = Some(Tls::Verified { ca_file });
            }
            _ => return false,
        }
        true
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
            // The option of the JDBC driver for Cassandra.
            "enablessl" if value.eq_ignore_ascii_case("true") => {
                self.tls = Some(Tls::Verified { ca_file: None });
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
        assert_eq!(address.kind, DatabaseKind::Sql(Engine::PostgreSql));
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
        assert_eq!(address.kind, DatabaseKind::Sql(Engine::MySql));
        assert_eq!((address.host.as_str(), address.port), ("localhost", None));
        assert_eq!((address.user.as_str(), address.password), ("", None));
        assert_eq!((address.database, address.tls), (None, None));
    }

    #[test]
    fn other_forms_work() {
        let address = parse_address("jdbc:sqlserver://db:1433;databaseName=shop;user=sa").unwrap();
        assert_eq!(address.kind, DatabaseKind::Sql(Engine::SqlServer));
        assert_eq!(address.database.as_deref(), Some("shop"));
        assert_eq!(address.user, "sa");
        let address = parse_address("postgresql://a:b@c@[::1]:5432/x").unwrap();
        assert_eq!((address.host.as_str(), address.port), ("::1", Some(5432)));
        assert_eq!(address.password.as_deref(), Some("b@c"));
        let address = parse_address("sqlite:///tmp/my%20shop.db").unwrap();
        assert_eq!(address.file, Some(PathBuf::from("/tmp/my shop.db")));
    }

    #[test]
    fn the_url_of_a_cluster_has_its_first_server_and_its_options() {
        let address = parse_address(
            "mongodb://mina:x@db1:27018,db2:27019/shop?replicaSet=rs0&tls=true&authSource=a%26b",
        )
        .unwrap();
        assert_eq!(address.kind, DatabaseKind::Store(StoreKind::MongoDb));
        assert_eq!((address.host.as_str(), address.port), ("db1", Some(27018)));
        assert_eq!(address.options, "replicaSet=rs0&authSource=a%26b");
        assert_eq!(address.tls, Some(Tls::Verified { ca_file: None }));
        assert!(!address.is_seed_list);
        let address = parse_address("mongodb+srv://mina@cluster0.example.net").unwrap();
        assert!(address.is_seed_list);
        assert_eq!(address.tls, Some(Tls::Verified { ca_file: None }));
        let address = parse_address("mongodb://localhost").unwrap();
        assert_eq!((address.tls, address.port), (Some(Tls::Off), None));
    }

    #[test]
    fn the_order_of_the_encryption_options_has_no_influence() {
        let tls = |options: &str| {
            parse_address(&format!("mongodb://db/?{options}"))
                .unwrap()
                .tls
        };
        let ca_file = Some(PathBuf::from("/ca.pem"));
        let verified = Some(Tls::Verified { ca_file });
        assert_eq!(tls("tlsCAFile=/ca.pem&tls=true"), verified);
        assert_eq!(tls("tls=true&tlsCAFile=/ca.pem"), verified);
        assert_eq!(tls("tlsInsecure=true&tls=true"), Some(Tls::Unverified));
        assert_eq!(tls("tls=true&tlsInsecure=true"), Some(Tls::Unverified));
    }

    #[test]
    fn the_scheme_of_redis_and_neo4j_contains_the_encryption() {
        let address = parse_address("rediss://:secret@cache:6380/2").unwrap();
        assert_eq!(address.kind, DatabaseKind::Store(StoreKind::Redis));
        assert_eq!((address.user.as_str(), address.port), ("", Some(6380)));
        assert_eq!(address.password.as_deref(), Some("secret"));
        assert_eq!(address.database.as_deref(), Some("2"));
        assert_eq!(address.tls, Some(Tls::Verified { ca_file: None }));
        assert_eq!(parse_address("valkey://cache").unwrap().tls, Some(Tls::Off));
        // The app uses the port of the HTTP API.
        let address = parse_address("neo4j://localhost:7687").unwrap();
        assert_eq!((address.port, address.tls), (None, Some(Tls::Off)));
        let address = parse_address("neo4j+s://1a2b.databases.neo4j.io").unwrap();
        assert_eq!(address.port, Some(443));
        let address = parse_address("bolt+ssc://graph").unwrap();
        assert_eq!(address.tls, Some(Tls::Unverified));
    }

    #[test]
    fn the_scheme_and_the_port_select_a_search_engine() {
        let verified = || Tls::Verified { ca_file: None };
        let rows = [
            ("elasticsearch://search", StoreKind::Search, None, Tls::Off),
            (
                "opensearch://search:9201/",
                StoreKind::Search,
                Some(9201),
                Tls::Off,
            ),
            ("es://search", StoreKind::Search, None, Tls::Off),
            (
                "http://search:9200",
                StoreKind::Search,
                Some(9200),
                Tls::Off,
            ),
            ("http://search", StoreKind::Search, Some(80), Tls::Off),
            ("https://search", StoreKind::Search, Some(443), verified()),
            (
                "HTTPS://search:9243/",
                StoreKind::Search,
                Some(9243),
                verified(),
            ),
            ("http://search:7474", StoreKind::Neo4j, Some(7474), Tls::Off),
            (
                "https://search:7473/",
                StoreKind::Neo4j,
                Some(7473),
                verified(),
            ),
        ];
        for (url, kind, port, tls) in rows {
            let address = parse_address(url).unwrap();
            assert_eq!(address.kind, DatabaseKind::Store(kind), "{url}");
            assert_eq!((address.host.as_str(), address.port), ("search", port));
            assert_eq!(address.tls, Some(tls), "{url}");
            assert_eq!((address.database, address.problem), (None, None), "{url}");
        }
    }

    #[test]
    fn the_url_of_cassandra_has_its_first_server_and_its_keyspace() {
        let verified = || Tls::Verified { ca_file: None };
        let rows = [
            ("cassandra://db", None, None, Tls::Off),
            ("cql://db:9043/", Some(9043), None, Tls::Off),
            ("CQL://db/shop", None, Some("shop"), Tls::Off),
            (
                "jdbc:cassandra://db:9042/shop?localdatacenter=dc1",
                Some(9042),
                Some("shop"),
                Tls::Off,
            ),
            (
                "cassandra://db:9043,db2:9044/shop?consistency=QUORUM",
                Some(9043),
                Some("shop"),
                Tls::Off,
            ),
            (
                "jdbc:cassandra://db/shop?localdatacenter=dc1&enableSsl=true",
                None,
                Some("shop"),
                verified(),
            ),
            (
                "cassandra://db/shop?enablessl=false",
                None,
                Some("shop"),
                Tls::Off,
            ),
        ];
        for (url, port, keyspace, tls) in rows {
            let address = parse_address(url).unwrap();
            assert_eq!(address.kind, DatabaseKind::Store(StoreKind::Cassandra));
            assert_eq!((address.host.as_str(), address.port), ("db", port), "{url}");
            assert_eq!(address.database.as_deref(), keyspace, "{url}");
            assert_eq!((address.tls, address.problem), (Some(tls), None), "{url}");
            assert_eq!((address.user.as_str(), address.password), ("", None));
            assert_eq!(address.options, "", "{url}");
        }
        let address = parse_address("cassandra://mina:a%40b@[::1]:9042/shop").unwrap();
        assert_eq!((address.host.as_str(), address.port), ("::1", Some(9042)));
        assert_eq!(address.user, "mina");
        assert_eq!(address.password.as_deref(), Some("a@b"));
    }

    #[test]
    fn the_host_of_a_web_address_selects_dynamodb() {
        for (host, region) in [
            ("dynamodb.ap-northeast-1.amazonaws.com", "ap-northeast-1"),
            ("dynamodb.cn-north-1.amazonaws.com.cn", "cn-north-1"),
            ("dynamodb-fips.us-east-1.amazonaws.com", "us-east-1"),
            ("dynamodb.eu-west-1.api.aws", "eu-west-1"),
            (
                "dynamodb.cn-north-1.api.amazonwebservices.com.cn",
                "cn-north-1",
            ),
            ("123456789012.ddb.us-east-2.amazonaws.com", "us-east-2"),
        ] {
            for (start, end, port) in [
                ("https://", "", 443),
                ("https://", "/", 443),
                // The port of Neo4j has no influence.
                ("HTTPS://", ":7473", 7473),
            ] {
                let url = format!("{start}{host}{end}");
                let address = parse_address(&url).unwrap();
                let kind = DatabaseKind::Store(StoreKind::DynamoDb);
                assert_eq!(address.kind, kind, "{url}");
                assert_eq!((address.host.as_str(), address.port), (host, Some(port)));
                assert_eq!(address.database.as_deref(), Some(region), "{url}");
                assert_eq!(address.tls, Some(Tls::Verified { ca_file: None }));
                assert_eq!((address.user.as_str(), address.password), ("", None));
                assert_eq!(address.problem, None, "{url}");
            }
        }
        let host = "dynamodb.us-east-1.amazonaws.com";
        let address = parse_address(&format!("https://AKIA1:a%2Fb@{host}")).unwrap();
        assert_eq!(address.user, "AKIA1");
        assert_eq!(address.password.as_deref(), Some("a/b"));
        let address = parse_address(&format!("http://{host}")).unwrap();
        assert_eq!((address.port, address.tls), (Some(80), Some(Tls::Off)));
        let address = parse_address(&format!("https://{host}/shop")).unwrap();
        assert_eq!(address.problem, Some(PATH_IGNORED));
        assert_eq!(address.database.as_deref(), Some("us-east-1"));
    }

    #[test]
    fn other_hosts_of_aws_are_search_engines() {
        for host in [
            "streams.dynamodb.us-east-1.amazonaws.com",
            "search-shop-1a2b.us-east-1.es.amazonaws.com",
            "dynamodb.us-east-1.example.com",
        ] {
            let address = parse_address(&format!("https://{host}")).unwrap();
            assert_eq!(
                address.kind,
                DatabaseKind::Store(StoreKind::Search),
                "{host}"
            );
            assert_eq!(address.database, None, "{host}");
        }
    }

    #[test]
    fn a_web_address_has_a_sign_in_but_no_path() {
        let address = parse_address("https://elastic:a%40b@search.example.com:9243").unwrap();
        assert_eq!(address.user, "elastic");
        assert_eq!(address.password.as_deref(), Some("a@b"));
        // An API key needs no user name.
        let address = parse_address("opensearch://:key@search").unwrap();
        assert_eq!((address.user.as_str(), address.port), ("", None));
        assert_eq!(address.password.as_deref(), Some("key"));
        for url in [
            "https://example.com/search/",
            "elasticsearch://search/orders?user=mina&database=shop",
            "http://localhost:7474/browser/",
        ] {
            let address = parse_address(url).unwrap();
            assert_eq!(address.problem, Some(PATH_IGNORED), "{url}");
            assert_eq!(address.database, None, "{url}");
            assert_eq!(address.user, "", "{url}");
        }
    }

    #[test]
    fn other_texts_are_not_an_address() {
        for text in [
            "",
            "shop",
            "ftp://example.com",
            "aws://us-east-1",
            "arn:aws:dynamodb:us-east-1:123456789012:table/orders",
            "mysql://host:port",
            "https://host:port",
            "sqlite:",
            "mysql:x",
        ] {
            assert_eq!(parse_address(text), None, "{text}");
        }
    }
}
