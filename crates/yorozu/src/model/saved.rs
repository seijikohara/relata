//! The connections in the settings file. They contain no password.

use std::path::Path;

use gpui_kit::SharedString;
use jiff::Timestamp;
use serde::{Deserialize, Serialize};
use yorozu_core::{DatabaseKind, Engine, Profile, Target};

/// Identifies a connection in the files and in the Keychain. The name can
/// change, but the identifier does not.
pub type ConnectionId = SharedString;

/// A connection that the user added.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SavedConnection {
    pub id: ConnectionId,
    pub name: SharedString,
    /// The number of the color in the theme.
    pub color: u8,
    pub profile: Profile,
    pub password: PasswordSource,
}

/// Where the password comes from.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum PasswordSource {
    /// The server needs no password.
    #[default]
    None,
    /// The Keychain contains the password.
    Keychain,
    /// The user enters the password for each connection.
    Ask,
    /// A command prints the password, for example a token that expires.
    Command(String),
}

impl SavedConnection {
    /// Creates a connection with a new identifier.
    pub fn new(name: impl Into<SharedString>, color: u8, profile: Profile) -> Self {
        Self {
            id: new_id(),
            name: name.into(),
            color,
            profile,
            password: PasswordSource::None,
        }
    }

    /// Creates a connection for a SQLite file.
    pub fn for_file(file: &Path, color: u8) -> Self {
        let name = file.file_stem().unwrap_or_default().to_string_lossy();
        Self::new(
            name.into_owned(),
            color,
            Profile::new(Target::Sqlite(file.to_owned())),
        )
    }

    /// Returns the kind of the database.
    pub fn kind(&self) -> DatabaseKind {
        self.profile.kind()
    }

    /// Returns the kind of a database with SQL, or `None` for another database.
    pub fn engine(&self) -> Option<Engine> {
        match self.kind() {
            DatabaseKind::Sql(engine) => Some(engine),
            DatabaseKind::Store(_) => None,
        }
    }

    /// Returns the address for the screen.
    pub fn address(&self) -> String {
        if let Target::Sqlite(file) = &self.profile.target {
            return crate::format::path(file);
        }
        let Some(server) = self.profile.server() else {
            return String::new();
        };
        let host = match &self.profile.target {
            // The DNS supplies the ports.
            Target::MongoDb(cluster) if cluster.is_seed_list => server.host.clone(),
            _ => format!("{}:{}", server.host, server.port),
        };
        match server.user.as_str() {
            "" => host,
            user => format!("{user}@{host}"),
        }
    }
}

/// Returns an identifier from the current time.
fn new_id() -> ConnectionId {
    format!("{:x}", Timestamp::now().as_nanosecond()).into()
}
