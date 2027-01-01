//! The names and the examples of the fields, which depend on the kind of the database.

use yorozu_core::store::dynamodb::{host_of_region, region_of_host};

use super::*;

pub(super) const DYNAMO_DB: DatabaseKind = DatabaseKind::Store(StoreKind::DynamoDb);
const LOCAL_HOST: &str = "127.0.0.1";
const REGION_MISSING: &str = "Enter the region, such as ap-northeast-1.";

/// The texts of the fields for a kind of database.
pub(super) struct Texts {
    pub host_hint: &'static str,
    pub user: &'static str,
    pub user_hint: &'static str,
    pub password: &'static str,
    /// The name of the field for the first database. A search engine has no databases.
    pub database: Option<&'static str>,
    pub database_hint: &'static str,
    pub command_hint: &'static str,
    /// Explains what the command prints.
    pub command: &'static str,
}

impl Texts {
    pub fn of(kind: DatabaseKind) -> Self {
        let texts = Self {
            host_hint: LOCAL_HOST,
            user: "User",
            user_hint: "User",
            password: "Password",
            database: Some("Database name"),
            database_hint: "The server selects one",
            command_hint: "aws rds generate-db-auth-token --hostname …",
            command: "The complete output of the command is the password. Yorozu runs the command \
                      again only after the server rejects the password.",
        };
        match kind {
            DatabaseKind::Store(StoreKind::Redis) => Self {
                database: Some("Database number"),
                ..texts
            },
            DatabaseKind::Store(StoreKind::Search) => Self {
                user: "User name",
                user_hint: "Leave the field empty for an API key",
                password: "Password or API key",
                database: None,
                ..texts
            },
            DYNAMO_DB => Self {
                host_hint: "dynamodb.<region>.amazonaws.com",
                user: "Access key ID",
                user_hint: "Leave empty for the key of a command",
                password: "Secret access key",
                database: Some("Region"),
                database_hint: "ap-northeast-1",
                command_hint: "aws configure export-credentials --profile <name>",
                command: "The command prints the secret access key, or a complete temporary key \
                          as JSON. An example is aws configure export-credentials --profile \
                          <name>. Yorozu runs the command again only after the server rejects \
                          the key.",
            },
            DatabaseKind::Store(StoreKind::Cassandra) => Self {
                database: Some("Keyspace"),
                database_hint: "Optional",
                ..texts
            },
            DatabaseKind::Sql(_) | DatabaseKind::Store(StoreKind::MongoDb | StoreKind::Neo4j) => {
                texts
            }
        }
    }
}

/// Explains an empty field for the password. `is_known` tells whether the app
/// saved the connection before.
pub(super) fn password_hint(
    kind: DatabaseKind,
    saved: &SavedConnection,
    is_known: bool,
) -> &'static str {
    let is_key = kind == DYNAMO_DB;
    match (&saved.password, is_known) {
        (PasswordSource::Keychain, true) if is_key => "Leave empty to keep the secret key",
        (PasswordSource::Keychain, true) => "Leave empty to keep the password",
        // The Keychain has a password for each identifier, and a copy has a new
        // one.
        (PasswordSource::Keychain, false) if !saved.name.is_empty() => {
            if is_key {
                "The copy does not contain the secret key"
            } else {
                "The copy does not contain the password"
            }
        }
        _ => Texts::of(kind).password,
    }
}

/// Returns the sources that a kind supports. Every request to DynamoDB needs a key.
pub(super) fn sources(kind: DatabaseKind) -> Vec<Source> {
    let sources = SOURCES.into_iter();
    sources
        .filter(|source| *source != Source::None || kind != DYNAMO_DB)
        .collect()
}

/// Returns whether a server of the kind can accept a connection without a sign-in.
pub(super) fn accepts_no_sign_in(kind: DatabaseKind) -> bool {
    matches!(kind, DatabaseKind::Store(_)) && kind != DYNAMO_DB
}

/// Returns the host of the connection. The region selects the host of DynamoDB, and the host
/// can contain the region.
pub(super) fn read_host(
    kind: DatabaseKind,
    host: Option<String>,
    database: Option<&str>,
) -> Result<String, SharedString> {
    if kind != DYNAMO_DB {
        return Ok(host.unwrap_or_else(|| LOCAL_HOST.to_owned()));
    }
    let (host, is_valid) = match host {
        Some(host) => {
            let is_valid = database.is_some() || region_of_host(&host).is_some();
            (host, is_valid)
        }
        None => {
            let host = host_of_region(database.unwrap_or_default());
            let is_valid = region_of_host(&host) == database;
            (host, is_valid && database.is_some())
        }
    };
    is_valid.then_some(host).ok_or(REGION_MISSING.into())
}

/// Returns the text for the field with the host of a saved connection or a URL. The field stays
/// empty for the host that the region selects, so another region also selects another host.
pub(super) fn shown_host(kind: DatabaseKind, host: String, database: Option<&str>) -> String {
    let is_selected = |region: &str| host == host_of_region(region);
    if kind == DYNAMO_DB && database.is_some_and(is_selected) {
        return String::new();
    }
    host
}

/// Returns a name for a connection without one.
pub(super) fn default_name(saved: &SavedConnection) -> String {
    if let Target::Sqlite(file) = &saved.profile.target {
        let name = file.file_stem().unwrap_or_default();
        return name.to_string_lossy().into_owned();
    }
    let Some(server) = saved.profile.server() else {
        return String::new();
    };
    let database = server.database.as_deref();
    match (&saved.profile.target, database) {
        (Target::DynamoDb(_), _) => match database.or_else(|| region_of_host(&server.host)) {
            Some(region) => format!("{} in {region}", DYNAMO_DB.name()),
            None => server.host.clone(),
        },
        (Target::Redis(_), Some(number)) => format!("Database {number} on {}", server.host),
        (_, Some(database)) => format!("{database} on {}", server.host),
        (_, None) => server.host.clone(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_saved_password_stays_after_an_empty_field() {
        let sqlite = DatabaseKind::Sql(Engine::Sqlite);
        let hint = |kind, name: &str, password, is_known| {
            let profile = Profile::new(Target::Sqlite(PathBuf::from("/shop.db")));
            let mut saved = SavedConnection::new(name.to_owned(), 0, profile);
            saved.password = password;
            password_hint(kind, &saved, is_known)
        };
        for (kind, keep, copy, empty) in [
            (
                sqlite,
                "Leave empty to keep the password",
                "The copy does not contain the password",
                "Password",
            ),
            (
                DYNAMO_DB,
                "Leave empty to keep the secret key",
                "The copy does not contain the secret key",
                "Secret access key",
            ),
        ] {
            assert_eq!(hint(kind, "Shop", PasswordSource::Keychain, true), keep);
            // The Keychain has nothing for a connection with another source.
            assert_eq!(hint(kind, "Shop", PasswordSource::Ask, true), empty);
            assert_eq!(hint(kind, "", PasswordSource::Keychain, false), empty);
            assert_eq!(
                hint(kind, "Shop copy", PasswordSource::Keychain, false),
                copy
            );
        }
    }

    #[test]
    fn the_field_hides_only_the_host_of_the_region() {
        let host = "dynamodb.us-east-1.amazonaws.com";
        let show = |host: &str, region| shown_host(DYNAMO_DB, host.to_owned(), region);
        assert_eq!(show(host, Some("us-east-1")), "");
        // Only the host contains the region, so an empty field would lose it.
        assert_eq!(show(host, None), host);
        assert_eq!(show(host, Some("eu-west-1")), host);
        assert_eq!(show("localhost", Some("local")), "localhost");
        let other = DatabaseKind::Store(StoreKind::Search);
        assert_eq!(shown_host(other, host.to_owned(), Some("us-east-1")), host);
    }

    #[test]
    fn the_region_or_the_host_is_necessary() {
        let read =
            |host: Option<&str>, region| read_host(DYNAMO_DB, host.map(str::to_owned), region).ok();
        let host = "dynamodb.ap-northeast-1.amazonaws.com";
        assert_eq!(read(None, Some("ap-northeast-1")).as_deref(), Some(host));
        assert_eq!(
            read(None, Some("cn-north-1")).as_deref(),
            Some("dynamodb.cn-north-1.amazonaws.com.cn")
        );
        assert_eq!(read(Some(host), None).as_deref(), Some(host));
        // A server of the user accepts every name.
        assert_eq!(
            read(Some("localhost"), Some("local")).as_deref(),
            Some("localhost")
        );
        assert_eq!(read(Some("localhost"), None), None);
        assert_eq!(read(None, None), None);
        assert_eq!(read(None, Some("Tokyo")), None);
        let other = DatabaseKind::Store(StoreKind::Cassandra);
        assert_eq!(read_host(other, None, None).unwrap(), LOCAL_HOST);
    }
}
