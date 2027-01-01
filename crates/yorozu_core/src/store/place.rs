//! The parts of a database without SQL, such as its collections.

use serde::{Deserialize, Serialize};

/// A part of a database that the user can open, such as a collection.
#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct Place {
    /// The kind.
    pub kind: PlaceKind,
    /// The names from the outermost place to the place itself, such as `shop` and `orders`.
    pub path: Vec<String>,
}

/// The kind of a [`Place`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum PlaceKind {
    /// A database of MongoDB or of Neo4j.
    Database,
    /// A collection of documents.
    Collection,
    /// A collection of measurements with a time.
    TimeSeries,
    /// The stored result of a query on a collection or a table.
    View,
    /// A numbered database of Redis.
    KeySpace,
    /// All nodes with a label.
    Label,
    /// All relationships of a type.
    RelationshipType,
    /// An index of Elasticsearch or OpenSearch.
    Index,
    /// Another name for one or more indexes.
    Alias,
    /// A name for a series of indexes that receive documents with a time.
    DataStream,
    /// A keyspace of Cassandra, which contains tables.
    Namespace,
    /// A table of DynamoDB or of Cassandra.
    Table,
    /// An index of a DynamoDB table with a key of its own.
    SecondaryIndex,
}

/// What the app shows after the user opened a place.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Opens {
    /// The places in the place.
    Places,
    /// The documents, the nodes, or the relationships.
    Documents,
    /// The keys.
    Keys,
}

/// A place in a list.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PlaceEntry {
    /// The place.
    pub place: Place,
    /// The number of documents or keys. The number can be an estimate. For a database that
    /// contains places, the number is `None`, or 0 if the server has not created it.
    pub count: Option<u64>,
    /// Whether the place belongs to the database product.
    pub is_system: bool,
}

/// The description of a place.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Structure {
    /// The parts of the description, such as the fields and the indexes.
    pub listings: Vec<Listing>,
    /// The commands that create the place with its indexes, in the language of the
    /// console.
    pub definition: Option<String>,
}

/// A table with text in the description of a place.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Listing {
    /// The title, such as `Indexes`.
    pub title: String,
    /// The names of the columns.
    pub columns: Vec<String>,
    /// The rows. Every row has a text for each column.
    pub rows: Vec<Vec<String>>,
    /// How to read the table, for example that a list of fields comes from a sample.
    pub note: Option<String>,
}

impl Place {
    /// Creates a place from the names of the outer places and its own name.
    pub fn new(kind: PlaceKind, path: impl IntoIterator<Item = impl Into<String>>) -> Self {
        Self {
            kind,
            path: path.into_iter().map(Into::into).collect(),
        }
    }

    /// Returns the last name.
    pub fn name(&self) -> &str {
        self.path.last().map_or("", String::as_str)
    }

    /// Returns the outermost name, for example the database of a collection.
    pub fn root(&self) -> &str {
        self.path.first().map_or("", String::as_str)
    }
}

impl PlaceEntry {
    /// Returns whether the server has not created the database yet. A MongoDB server
    /// creates a database with its first document. The list contains such a database
    /// because the connection uses it.
    pub fn is_missing(&self) -> bool {
        self.place.kind == PlaceKind::Database && self.count == Some(0)
    }
}

impl PlaceKind {
    /// Returns the name for the screen.
    pub fn name(self) -> &'static str {
        match self {
            Self::Database | Self::KeySpace => "Database",
            Self::Collection => "Collection",
            Self::TimeSeries => "Time series",
            Self::View => "View",
            Self::Label => "Label",
            Self::RelationshipType => "Relationship",
            Self::Index | Self::SecondaryIndex => "Index",
            Self::Alias => "Alias",
            Self::DataStream => "Data stream",
            Self::Namespace => "Keyspace",
            Self::Table => "Table",
        }
    }

    /// Returns what the app shows for the place.
    pub fn opens(self) -> Opens {
        match self {
            Self::Database | Self::Namespace => Opens::Places,
            Self::KeySpace => Opens::Keys,
            Self::Collection
            | Self::TimeSeries
            | Self::View
            | Self::Label
            | Self::RelationshipType
            | Self::Index
            | Self::Alias
            | Self::DataStream
            | Self::Table
            | Self::SecondaryIndex => Opens::Documents,
        }
    }
}
