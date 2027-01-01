//! The settings of a connection. They contain no password.

use std::{path::PathBuf, time::Duration};

use serde::{Deserialize, Serialize};

use crate::{Engine, StoreKind};

/// The connect timeout of a new profile.
const DEFAULT_CONNECT_TIMEOUT: Duration = Duration::from_secs(10);

/// The settings of a connection. The app can store them.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Profile {
    /// The database.
    pub target: Target,
    /// The statements that run after each sign-in, without separators.
    pub startup: Vec<String>,
    /// The longest time for the SSH tunnel, and for the sign-in.
    pub connect_timeout: Duration,
    /// Whether the connection rejects changes until the user allows them.
    pub is_protected: bool,
}

/// The address of a database.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Target {
    /// MySQL, MariaDB, or Aurora MySQL.
    MySql(Server),
    /// PostgreSQL or Aurora PostgreSQL.
    PostgreSql(Server),
    /// The path of a SQLite file.
    Sqlite(PathBuf),
    /// Microsoft SQL Server.
    SqlServer(Server),
    /// MongoDB, or a database with its protocol.
    MongoDb(Cluster),
    /// Redis or Valkey. The name of the first database is its number.
    Redis(Server),
    /// Neo4j. The port belongs to the HTTP API.
    Neo4j(Server),
    /// Elasticsearch or OpenSearch. The port belongs to the REST API.
    Search(Server),
    /// Amazon DynamoDB. The user is the ID of an access key, and the password is its secret
    /// part. The name of the first database is the region, for a host without a region in
    /// its name.
    DynamoDb(Server),
    /// Apache Cassandra. The name of the first database is a keyspace.
    Cassandra(Server),
}

/// The kind of a database.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum DatabaseKind {
    /// A database with SQL. [`Connection`](crate::Connection) opens it.
    Sql(Engine),
    /// A database without SQL. [`DataStore`](crate::DataStore) opens it.
    Store(StoreKind),
}

impl DatabaseKind {
    /// Returns the name for the screen.
    pub fn name(self) -> &'static str {
        match self {
            Self::Sql(engine) => engine.name(),
            Self::Store(kind) => kind.name(),
        }
    }

    /// Returns the port that a new installation uses. A file has no port.
    pub fn default_port(self) -> Option<u16> {
        match self {
            Self::Sql(engine) => engine.default_port(),
            Self::Store(kind) => Some(kind.default_port()),
        }
    }
}

/// The address and the sign-in of a server.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Server {
    /// The name or the IP address. With a tunnel, the SSH server resolves the
    /// name.
    pub host: String,
    /// The TCP port.
    pub port: u16,
    /// The user name. The text can be empty for a server without a sign-in.
    pub user: String,
    /// The first database. The server selects one if this field is `None`.
    pub database: Option<String>,
    /// The encryption.
    pub tls: Tls,
    /// The SSH server between this Mac and the database.
    pub tunnel: Option<Tunnel>,
}

/// The address and the sign-in of a MongoDB server or of a group of servers.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Cluster {
    /// One server of the group, and the sign-in.
    pub server: Server,
    /// Whether the name of the server stands for a list of servers in the DNS, as in a
    /// URL with `mongodb+srv`. The list contains the ports.
    #[serde(default)]
    pub is_seed_list: bool,
    /// More settings as in a URL, such as `replicaSet=rs0&authSource=admin`.
    #[serde(default)]
    pub options: String,
}

/// The encryption of a connection.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Tls {
    /// No encryption.
    Off,
    /// Encryption without a check of the certificate. Another computer can
    /// pretend to be the server.
    #[default]
    Unverified,
    /// Encryption with a check of the certificate and of the host name.
    Verified {
        /// A PEM file with the trusted certificate authorities. macOS supplies
        /// them if this field is `None`.
        ca_file: Option<PathBuf>,
    },
}

impl Tls {
    /// Reports whether only the server of the user can read the messages. Yorozu
    /// sends a password as plain text only then.
    pub(crate) fn identifies_server(&self) -> bool {
        matches!(self, Self::Verified { .. })
    }
}

/// An SSH server that forwards the connection. The configuration, the keys, and
/// the agent of the user apply.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Tunnel {
    /// A host of `~/.ssh/config`, or an address such as `user@example.com`.
    pub destination: String,
    /// More arguments for `ssh`, such as `-p` and `2222`.
    pub arguments: Vec<String>,
}

impl Profile {
    /// Creates a profile with default settings.
    pub fn new(target: Target) -> Self {
        Self {
            target,
            startup: Vec::new(),
            connect_timeout: DEFAULT_CONNECT_TIMEOUT,
            is_protected: false,
        }
    }

    /// Returns the kind of the database.
    pub fn kind(&self) -> DatabaseKind {
        match self.target {
            Target::MySql(_) => DatabaseKind::Sql(Engine::MySql),
            Target::PostgreSql(_) => DatabaseKind::Sql(Engine::PostgreSql),
            Target::Sqlite(_) => DatabaseKind::Sql(Engine::Sqlite),
            Target::SqlServer(_) => DatabaseKind::Sql(Engine::SqlServer),
            Target::MongoDb(_) => DatabaseKind::Store(StoreKind::MongoDb),
            Target::Redis(_) => DatabaseKind::Store(StoreKind::Redis),
            Target::Neo4j(_) => DatabaseKind::Store(StoreKind::Neo4j),
            Target::Search(_) => DatabaseKind::Store(StoreKind::Search),
            Target::DynamoDb(_) => DatabaseKind::Store(StoreKind::DynamoDb),
            Target::Cassandra(_) => DatabaseKind::Store(StoreKind::Cassandra),
        }
    }

    /// Returns the server, or `None` for a file.
    pub fn server(&self) -> Option<&Server> {
        match &self.target {
            Target::MySql(server)
            | Target::PostgreSql(server)
            | Target::SqlServer(server)
            | Target::Redis(server)
            | Target::Neo4j(server)
            | Target::Search(server)
            | Target::DynamoDb(server)
            | Target::Cassandra(server) => Some(server),
            Target::MongoDb(cluster) => Some(&cluster.server),
            Target::Sqlite(_) => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_stored_profile_returns() {
        let mut profile = Profile::new(Target::MySql(Server {
            host: "db.example.com".to_owned(),
            port: 3306,
            user: "app".to_owned(),
            database: Some("shop".to_owned()),
            tls: Tls::Verified { ca_file: None },
            tunnel: Some(Tunnel {
                destination: "bastion".to_owned(),
                arguments: vec!["-p".to_owned(), "2222".to_owned()],
            }),
        }));
        profile.is_protected = true;
        let text = serde_json::to_string(&profile).unwrap();
        assert_eq!(serde_json::from_str::<Profile>(&text).unwrap(), profile);
    }

    #[test]
    fn a_cluster_needs_only_its_server() {
        let text = r#"{ "server": { "host": "db", "port": 27017, "user": "", "database": null,
            "tls": "Off", "tunnel": null } }"#;
        let cluster: Cluster = serde_json::from_str(text).unwrap();
        assert!(!cluster.is_seed_list);
        let profile = Profile::new(Target::MongoDb(cluster));
        assert_eq!(profile.kind(), DatabaseKind::Store(StoreKind::MongoDb));
        assert_eq!(profile.server().unwrap().host, "db");
        assert_eq!(profile.kind().default_port(), Some(27017));
    }
}
