//! The settings of a connection. They contain no password.

use std::{path::PathBuf, time::Duration};

use serde::{Deserialize, Serialize};

use crate::Engine;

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
}

/// The address and the sign-in of a server.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Server {
    /// The name or the IP address. With a tunnel, the SSH server resolves the
    /// name.
    pub host: String,
    /// The TCP port.
    pub port: u16,
    /// The user name.
    pub user: String,
    /// The first database. The server selects one if this field is `None`.
    pub database: Option<String>,
    /// The encryption.
    pub tls: Tls,
    /// The SSH server between this Mac and the database.
    pub tunnel: Option<Tunnel>,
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
    pub fn engine(&self) -> Engine {
        match self.target {
            Target::MySql(_) => Engine::MySql,
            Target::PostgreSql(_) => Engine::PostgreSql,
            Target::Sqlite(_) => Engine::Sqlite,
            Target::SqlServer(_) => Engine::SqlServer,
        }
    }

    /// Returns the server, or `None` for a file.
    pub fn server(&self) -> Option<&Server> {
        match &self.target {
            Target::MySql(server) | Target::PostgreSql(server) | Target::SqlServer(server) => {
                Some(server)
            }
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
}
