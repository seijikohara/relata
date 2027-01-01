//! Databases without SQL: document databases, key-value stores, and graphs.

pub mod cassandra;
mod console;
mod documents;
pub mod dynamodb;
mod executor;
mod keys;
mod mask;
pub mod mongo;
pub mod neo4j;
mod place;
pub mod redis;
pub mod search;

use std::{fmt, sync::Arc};

use crate::{Control, DatabaseKind, Error, Password, Profile, ServerInfo, connection::Connector};

pub use console::{Command, Console, Language, Reply};
pub use documents::{Document, DocumentChange, DocumentPage, DocumentQuery, Documents};
pub(crate) use executor::Executor;
pub use keys::{
    KeyChange, KeyContent, KeyEntry, KeyItems, KeyKind, KeyName, KeyPage, KeyQuery, Keys,
    StreamEntry, TypeName,
};
pub use place::{Listing, Opens, Place, PlaceEntry, PlaceKind, Structure};

/// The kind of a database without SQL.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum StoreKind {
    /// MongoDB, or a database with its protocol.
    MongoDb,
    /// Redis or Valkey.
    Redis,
    /// Neo4j.
    Neo4j,
    /// Elasticsearch or OpenSearch.
    Search,
    /// Amazon DynamoDB.
    DynamoDb,
    /// Apache Cassandra.
    Cassandra,
}

impl StoreKind {
    /// Returns the name for the screen.
    pub fn name(self) -> &'static str {
        match self {
            Self::MongoDb => "MongoDB",
            Self::Redis => "Redis",
            Self::Neo4j => "Neo4j",
            Self::Search => "Elasticsearch",
            Self::DynamoDb => "DynamoDB",
            Self::Cassandra => "Cassandra",
        }
    }

    /// Returns the port that a new installation or the service uses.
    pub fn default_port(self) -> u16 {
        match self {
            Self::MongoDb => 27017,
            Self::Redis => 6379,
            Self::Neo4j => 7474,
            Self::Search => 9200,
            Self::DynamoDb => 443,
            Self::Cassandra => 9042,
        }
    }
}

/// A database without SQL that the user connected to.
///
/// Every function with a [`Control`] blocks, so call it in a background thread that does
/// not belong to tokio. More than one thread can use the store at the same time.
///
/// - [`Self::places`] and [`Self::structure`] describe the content.
/// - [`Self::documents`] reads and changes documents, nodes, and relationships.
/// - [`Self::keys`] reads and changes the keys of a key-value store.
/// - [`Self::console`] runs commands in the language of the database.
///
/// The store ends its connections and the SSH tunnel when it is dropped.
#[derive(Debug)]
pub struct DataStore {
    kind: StoreKind,
    connector: Arc<Connector>,
    executor: Arc<Executor>,
    backend: Box<dyn Backend>,
}

/// The implementation of a kind of database.
///
/// The app uses the functions through [`DataStore`]. An app test can supply an
/// implementation without a server, see [`DataStore::with_backend`].
pub trait Backend: fmt::Debug + Send + Sync {
    /// Describes the server.
    fn info(&self) -> ServerInfo;

    /// Returns the places in another place, or the outermost places without `parent`.
    ///
    /// # Errors
    ///
    /// Returns an error if the server rejects the request.
    fn places(&self, parent: Option<&Place>, control: &Control) -> Result<Vec<PlaceEntry>, Error>;

    /// Describes a place: its fields, its indexes, and its settings.
    ///
    /// # Errors
    ///
    /// Returns an error if the server rejects the request.
    fn structure(&self, place: &Place, control: &Control) -> Result<Structure, Error>;

    /// Returns the access to the documents, or `None` for a key-value store.
    fn documents(&self) -> Option<&dyn Documents> {
        None
    }

    /// Returns the access to the keys, or `None` for another kind of database.
    fn keys(&self) -> Option<&dyn Keys> {
        None
    }

    /// Returns the access to the commands.
    fn console(&self) -> &dyn Console;

    /// Says goodbye to the server. No other function runs at the same time.
    fn close(&self) {}
}

/// Proves that the connection accepts changes. [`DataStore::permit`] creates the value.
#[derive(Clone, Copy, Debug)]
pub struct Permit(());

/// The plan for changes, for the review of the user.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ChangePlan {
    /// One text for each command that the server receives, in the language of
    /// [`Console`].
    pub commands: Vec<String>,
    /// Sentences about commands that depend on the present data, so `commands` does not have
    /// them. No sentence occurs twice.
    pub notes: Vec<String>,
    /// Whether the server performs all changes or none.
    pub is_atomic: bool,
}

/// The result of changes that reached the server.
#[derive(Clone, Debug)]
pub struct ChangeReport<C> {
    /// The number of changes that the server performed, from the first one.
    pub applied: usize,
    /// Why the next change failed. The later changes did not start. If `applied` is the
    /// number of all changes, the server performed them, but it could not confirm them.
    pub failure: Option<Error>,
    /// The position of the change that caused the failure, among all changes. The value is
    /// `None` if the server does not tell it.
    pub refused: Option<usize>,
    /// The changes that restore the previous content, in the order to apply them. The
    /// list is empty if the previous content is unknown. After [`Error::Incomplete`], the list
    /// also reverses the performed part of the change after the last complete one.
    pub undo: Vec<C>,
}

/// Where the next page starts. Only the implementation that created the value
/// understands it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Mark(pub String);

/// The parts of a connection that every implementation needs.
#[derive(Clone, Debug)]
pub(crate) struct Context {
    pub connector: Arc<Connector>,
    pub executor: Arc<Executor>,
}

impl DataStore {
    /// Connects to a database without SQL. The function blocks until the sign-in ends.
    ///
    /// # Errors
    ///
    /// Returns an error if the profile describes a database with SQL, or if the password
    /// command, the SSH tunnel, or the sign-in fails.
    pub fn open(profile: Profile, password: Password, control: &Control) -> Result<Self, Error> {
        crate::tls::prepare();
        Self::with(profile, password, |context, kind| match kind {
            StoreKind::MongoDb => mongo::open(context, control),
            StoreKind::Redis => redis::open(context, control),
            StoreKind::Neo4j => neo4j::open(context, control),
            StoreKind::Search => search::open(context, control),
            StoreKind::DynamoDb => dynamodb::open(context, control),
            StoreKind::Cassandra => cassandra::open(context, control),
        })
    }

    /// Creates a store without a server, for the tests of the app.
    ///
    /// # Errors
    ///
    /// Returns an error if the profile describes a database with SQL.
    pub fn with_backend(profile: Profile, backend: Box<dyn Backend>) -> Result<Self, Error> {
        Self::with(profile, Password::none(), |_, _| Ok(backend))
    }

    fn with(
        profile: Profile,
        password: Password,
        open: impl FnOnce(Context, StoreKind) -> Result<Box<dyn Backend>, Error>,
    ) -> Result<Self, Error> {
        let kind = match profile.kind() {
            DatabaseKind::Store(kind) => kind,
            DatabaseKind::Sql(engine) => {
                let name = engine.name();
                let text = format!("{name} needs a connection with SQL.");
                return Err(Error::NotPossible(text));
            }
        };
        let (connector, _) = Connector::new(profile, password);
        let executor = Arc::new(Executor::start(connector.shutdown.clone())?);
        let context = Context {
            connector: connector.clone(),
            executor: executor.clone(),
        };
        Ok(Self {
            kind,
            backend: open(context, kind)?,
            connector,
            executor,
        })
    }

    /// Returns the kind of the database.
    pub fn kind(&self) -> StoreKind {
        self.kind
    }

    /// Returns the settings.
    pub fn profile(&self) -> &Profile {
        &self.connector.profile
    }

    /// Describes the server.
    pub fn info(&self) -> ServerInfo {
        self.backend.info()
    }

    /// Returns the places in another place, or the outermost places without `parent`.
    ///
    /// # Errors
    ///
    /// Returns an error if the server rejects the request.
    pub fn places(
        &self,
        parent: Option<&Place>,
        control: &Control,
    ) -> Result<Vec<PlaceEntry>, Error> {
        self.backend.places(parent, control)
    }

    /// Describes a place: its fields, its indexes, and its settings.
    ///
    /// # Errors
    ///
    /// Returns an error if the server rejects the request.
    pub fn structure(&self, place: &Place, control: &Control) -> Result<Structure, Error> {
        self.backend.structure(place, control)
    }

    /// Returns the access to the documents, or `None` for a key-value store.
    pub fn documents(&self) -> Option<&dyn Documents> {
        self.backend.documents()
    }

    /// Returns the access to the keys, or `None` for another kind of database.
    pub fn keys(&self) -> Option<&dyn Keys> {
        self.backend.keys()
    }

    /// Returns the access to the commands.
    pub fn console(&self) -> &dyn Console {
        self.backend.console()
    }

    /// Returns whether the store accepts changes.
    pub fn allows_changes(&self) -> bool {
        self.connector.allows_changes()
    }

    /// Allows changes in a protected connection, or protects it again.
    pub fn set_allows_changes(&self, allows_changes: bool) {
        self.connector.set_allows_changes(allows_changes);
    }

    /// Returns the proof that the store accepts changes now.
    ///
    /// # Errors
    ///
    /// Returns [`Error::Protected`] if the connection is protected.
    pub fn permit(&self) -> Result<Permit, Error> {
        if self.allows_changes() {
            Ok(Permit(()))
        } else {
            Err(Error::Protected)
        }
    }

    /// Ends the running operations, the connections, and the SSH tunnel. Call the
    /// function before the app ends.
    pub fn close(&self) {
        self.connector.shutdown.cancel();
        // The running operations end first.
        self.executor.stop(|| self.backend.close());
        self.connector.end_tunnel();
    }
}

impl Drop for DataStore {
    fn drop(&mut self) {
        self.connector.shutdown.cancel();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Server, Target, Tls};

    #[derive(Debug)]
    struct Empty;

    impl Backend for Empty {
        fn info(&self) -> ServerInfo {
            ServerInfo {
                product: "Empty".to_owned(),
                version: "1".to_owned(),
                database: None,
            }
        }

        fn places(&self, _: Option<&Place>, _: &Control) -> Result<Vec<PlaceEntry>, Error> {
            Ok(Vec::new())
        }

        fn structure(&self, _: &Place, _: &Control) -> Result<Structure, Error> {
            Ok(Structure::default())
        }

        fn console(&self) -> &dyn Console {
            unimplemented!("The tests of the store run no command")
        }
    }

    fn profile(is_protected: bool) -> Profile {
        let mut profile = Profile::new(Target::Redis(Server {
            host: "127.0.0.1".to_owned(),
            port: 6379,
            user: String::new(),
            database: None,
            tls: Tls::Off,
            tunnel: None,
        }));
        profile.is_protected = is_protected;
        profile
    }

    #[test]
    fn a_protected_store_gives_no_permit() {
        let store = DataStore::with_backend(profile(true), Box::new(Empty)).unwrap();
        assert_eq!(store.permit().unwrap_err(), Error::Protected);
        store.set_allows_changes(true);
        assert!(store.permit().is_ok());
        store.set_allows_changes(false);
        assert_eq!(store.permit().unwrap_err(), Error::Protected);
        store.close();
        store.close();
    }

    #[test]
    fn a_database_with_sql_is_not_a_store() {
        let profile = Profile::new(Target::Sqlite("/shop.db".into()));
        let error = DataStore::with_backend(profile, Box::new(Empty)).unwrap_err();
        assert!(error.to_string().contains("SQLite"), "{error}");
    }
}
