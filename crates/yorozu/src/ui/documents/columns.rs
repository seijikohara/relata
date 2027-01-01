//! The columns of the table, which come from the fields of the documents.

use std::{borrow::Cow, collections::HashSet};

use yorozu_core::{Data, PlaceKind, StoreKind};

/// The field with the identifier of a document in MongoDB and in a search engine.
pub const ID: &str = "_id";
/// The field with the index of a document in a search engine.
pub const INDEX: &str = "_index";
/// The field with the value that selects the shard of a document in a search engine.
pub const ROUTING: &str = "_routing";
/// The fields with the address of a document in a search engine, in the order of the connection.
pub const ADDRESS: [&str; 3] = [INDEX, ID, ROUTING];
/// The number of fields with a column of their own. A row with more cells is slow, and nobody
/// can read it.
pub const COLUMN_LIMIT: usize = 200;

/// A column of the table.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum Column {
    /// The identifier that Neo4j assigned.
    Id,
    /// The labels of a node.
    Labels,
    /// The first node of a relationship.
    From,
    /// The second node of a relationship.
    To,
    /// A field that identifies a document.
    Key(String),
    /// Another outer field of a document, or a property.
    Field(String),
}

/// Returns whether fields of the database identify a document. The other databases have a field
/// with a fixed name, or an identifier outside of the fields.
///
/// The fields of such a document have no order.
pub fn has_key_fields(kind: StoreKind) -> bool {
    matches!(kind, StoreKind::DynamoDb | StoreKind::Cassandra)
}

impl Column {
    /// Returns the title.
    pub fn title(&self) -> &str {
        match self {
            Self::Id => "elementId",
            Self::Labels => "Labels",
            Self::From => "From",
            Self::To => "To",
            Self::Key(name) | Self::Field(name) => name,
        }
    }

    /// Returns the name for the order of the documents. Only a field has one.
    pub fn sort_name(&self) -> Option<&str> {
        match self {
            Self::Key(name) | Self::Field(name) => Some(name),
            _ => None,
        }
    }

    /// Returns whether two columns show the same part of a document. A field can become a key,
    /// because a new document does not tell which of its fields are the key.
    pub fn is_same(&self, other: &Self) -> bool {
        match (self.sort_name(), other.sort_name()) {
            (Some(name), Some(other)) => name == other,
            _ => self == other,
        }
    }

    /// Returns whether the column identifies the document.
    pub fn is_key(&self) -> bool {
        matches!(self, Self::Id | Self::Key(_))
    }

    /// Returns the value of a document, or `None` if the document does not have the field.
    pub fn value<'a>(&self, document: &'a Data) -> Option<Cow<'a, Data>> {
        // A new part of a graph has no identifier yet.
        let text = |text: &str| (!text.is_empty()).then(|| Cow::Owned(Data::text(text)));
        match (self, document) {
            (Self::Key(name) | Self::Field(name), document) => {
                yorozu_core::field(document.fields()?, name).map(Cow::Borrowed)
            }
            (Self::Id, Data::Node(node)) => text(&node.id),
            (Self::Id, Data::Relationship(relationship)) => text(&relationship.id),
            (Self::Labels, Data::Node(node)) => {
                let labels = node.labels.iter().map(Data::text).collect();
                Some(Cow::Owned(Data::Array(labels)))
            }
            (Self::From, Data::Relationship(relationship)) => text(&relationship.start),
            (Self::To, Data::Relationship(relationship)) => text(&relationship.end),
            _ => None,
        }
    }
}

/// The columns in the order of their first document.
#[derive(Clone, Debug)]
pub struct Columns {
    list: Vec<Column>,
    names: HashSet<String>,
    /// The name of the field that identifies each document, if all documents have the same one.
    identifier: Option<&'static str>,
    /// The number of fields without a column.
    hidden: usize,
}

impl Columns {
    /// Creates the columns that all documents of a place have.
    pub fn new(store: StoreKind, kind: PlaceKind) -> Self {
        let list = match kind {
            PlaceKind::Label => vec![Column::Id, Column::Labels],
            PlaceKind::RelationshipType => vec![Column::Id, Column::From, Column::To],
            _ => Vec::new(),
        };
        Self {
            list,
            names: HashSet::new(),
            identifier: matches!(store, StoreKind::MongoDb | StoreKind::Search).then_some(ID),
            hidden: 0,
        }
    }

    pub fn list(&self) -> &[Column] {
        &self.list
    }

    /// Returns the number of fields without a column.
    pub fn hidden(&self) -> usize {
        self.hidden
    }

    /// Returns the names of the fields that identify a document.
    pub fn keys(&self) -> impl Iterator<Item = &str> {
        self.list.iter().filter_map(|column| match column {
            Column::Key(name) => Some(name.as_str()),
            _ => None,
        })
    }

    /// Adds the fields that identify a document, before its other fields. A new document can
    /// have added a field of the key as another field.
    pub fn add_keys(&mut self, id: &Data) {
        for (name, _) in id.fields().into_iter().flatten() {
            if self.keys().any(|key| key == name) {
                continue;
            }
            if !self.names.insert(name.clone()) {
                let is_field = |column: &Column| column.sort_name() == Some(name);
                match self.list.iter().position(is_field) {
                    Some(position) => drop(self.list.remove(position)),
                    None => self.hidden -= 1,
                }
            }
            let end = self.keys().count();
            self.list.insert(end, Column::Key(name.clone()));
        }
    }

    /// Adds the new fields of a document.
    pub fn add(&mut self, document: &Data) {
        for (name, _) in document.fields().into_iter().flatten() {
            if self.names.contains(name) {
                continue;
            }
            self.names.insert(name.clone());
            if self.identifier == Some(name.as_str()) {
                self.list.insert(0, Column::Key(name.clone()));
            } else if self.list.len() < COLUMN_LIMIT {
                self.list.push(Column::Field(name.clone()));
            } else {
                self.hidden += 1;
            }
        }
    }
}

/// The words for the content of a place.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Words {
    /// One of them, such as "document".
    pub one: &'static str,
    /// The word with its article, such as "a document".
    pub an: &'static str,
    /// The label of the view with the table.
    pub title: &'static str,
    /// The label of the button that adds one.
    pub new: &'static str,
    /// Explains a place without content.
    pub empty: &'static str,
}

impl Words {
    pub fn of(store: StoreKind, kind: PlaceKind) -> Self {
        let (one, an, title, new) = match (store, kind) {
            (_, PlaceKind::Label) => ("node", "a node", "Nodes", "New node"),
            (_, PlaceKind::RelationshipType) => (
                "relationship",
                "a relationship",
                "Relationships",
                "New relationship",
            ),
            (StoreKind::DynamoDb, _) => ("item", "an item", "Items", "New item"),
            (StoreKind::Cassandra, _) => ("row", "a row", "Rows", "New row"),
            _ => ("document", "a document", "Documents", "New document"),
        };
        let empty = match (store, kind) {
            (_, PlaceKind::Label) => "No node has this label.",
            (_, PlaceKind::RelationshipType) => "No relationship has this type.",
            (StoreKind::DynamoDb, PlaceKind::SecondaryIndex) => "This index has no items.",
            (StoreKind::DynamoDb, _) => "This table has no items.",
            (StoreKind::Cassandra, PlaceKind::View) => "This view has no rows.",
            (StoreKind::Cassandra, _) => "This table has no rows.",
            (_, PlaceKind::View) => "This view has no documents.",
            (_, PlaceKind::TimeSeries) => "This time series has no documents.",
            (_, PlaceKind::Index) => "This index has no documents.",
            (_, PlaceKind::Alias) => "This alias has no documents.",
            (_, PlaceKind::DataStream) => "This data stream has no documents.",
            _ => "This collection has no documents.",
        };
        Self {
            one,
            an,
            title,
            new,
            empty,
        }
    }
}

/// Returns whether a place belongs to a graph.
pub fn is_graph(kind: PlaceKind) -> bool {
    matches!(kind, PlaceKind::Label | PlaceKind::RelationshipType)
}

#[cfg(test)]
mod tests {
    use yorozu_core::Node;

    use super::*;

    fn document(names: &[&str]) -> Data {
        let fields = names
            .iter()
            .map(|name| ((*name).to_owned(), Data::integer(1)));
        Data::Object(fields.collect())
    }

    fn titles(columns: &Columns) -> Vec<&str> {
        columns.list().iter().map(Column::title).collect()
    }

    #[test]
    fn the_columns_keep_the_order_of_the_first_document() {
        let mut columns = Columns::new(StoreKind::MongoDb, PlaceKind::Collection);
        columns.add(&document(&["b", "_id", "a"]));
        columns.add(&document(&["_id", "c", "a"]));
        assert_eq!(titles(&columns), ["_id", "b", "a", "c"]);
        assert_eq!(columns.hidden(), 0);
    }

    #[test]
    fn the_number_of_columns_has_a_limit() {
        let names: Vec<String> = (0..COLUMN_LIMIT + 5).map(|name| name.to_string()).collect();
        let names: Vec<&str> = names.iter().map(String::as_str).collect();
        let mut columns = Columns::new(StoreKind::MongoDb, PlaceKind::Collection);
        columns.add(&document(&names));
        columns.add(&document(&names));
        assert_eq!(columns.list().len(), COLUMN_LIMIT);
        assert_eq!(columns.hidden(), 5);
    }

    #[test]
    fn a_node_has_an_identifier_and_labels() {
        let node = |id: &str| {
            Data::Node(Box::new(Node {
                id: id.to_owned(),
                labels: vec!["Customer".to_owned()],
                properties: vec![("_id".to_owned(), Data::integer(1))],
            }))
        };
        let mut columns = Columns::new(StoreKind::Neo4j, PlaceKind::Label);
        columns.add(&node("4:a:1"));
        assert_eq!(titles(&columns), ["elementId", "Labels", "_id"]);
        let id = Column::Id.value(&node("4:a:1")).unwrap().into_owned();
        assert_eq!(id, Data::text("4:a:1"));
        assert_eq!(Column::Id.value(&node("")), None);
        assert_eq!(Column::From.value(&node("4:a:1")), None);
    }

    #[test]
    fn the_fields_of_the_key_are_first() {
        let mut columns = Columns::new(StoreKind::DynamoDb, PlaceKind::Table);
        let item = document(&["customer", "placed_at", "_id", "total"]);
        columns.add_keys(&document(&["customer", "placed_at"]));
        columns.add(&item);
        columns.add_keys(&document(&["customer", "placed_at"]));
        columns.add(&document(&["customer", "placed_at", "note"]));
        assert_eq!(
            titles(&columns),
            ["customer", "placed_at", "_id", "total", "note"]
        );
        assert!(columns.keys().eq(["customer", "placed_at"]));
        // The name `_id` has no meaning in DynamoDB.
        let keys = columns.list().iter().filter(|column| column.is_key());
        assert_eq!(keys.count(), 2);

        let mut columns = Columns::new(StoreKind::MongoDb, PlaceKind::Collection);
        columns.add(&document(&["a", "_id"]));
        assert_eq!(columns.list()[0], Column::Key("_id".to_owned()));
    }

    #[test]
    fn a_later_key_moves_before_the_other_fields() {
        let mut columns = Columns::new(StoreKind::DynamoDb, PlaceKind::Table);
        // A new item in an empty table does not tell which fields are the key.
        columns.add(&document(&["total", "placed_at", "note", "customer"]));
        columns.add_keys(&document(&["customer", "placed_at"]));
        let expected = ["customer", "placed_at", "total", "note"];
        assert_eq!(titles(&columns), expected);
        assert!(columns.keys().eq(["customer", "placed_at"]));
        columns.add_keys(&document(&["customer", "placed_at"]));
        assert_eq!(titles(&columns), expected);
    }

    #[test]
    fn a_later_key_without_a_column_gets_one() {
        let mut names: Vec<String> = (0..COLUMN_LIMIT).map(|name| name.to_string()).collect();
        names.push("customer".to_owned());
        let names: Vec<&str> = names.iter().map(String::as_str).collect();
        let mut columns = Columns::new(StoreKind::DynamoDb, PlaceKind::Table);
        columns.add(&document(&names));
        assert_eq!(columns.hidden(), 1);
        columns.add_keys(&document(&["customer"]));
        assert_eq!(titles(&columns)[..2], ["customer", "0"]);
        assert_eq!(columns.hidden(), 0);
    }

    #[test]
    fn a_table_has_the_words_of_its_product() {
        let text = |store, kind| {
            let words = Words::of(store, kind);
            [words.one, words.an, words.title, words.new, words.empty].join("|")
        };
        use {PlaceKind as Place, StoreKind as Store};
        for (store, kind, expected) in [
            (
                Store::DynamoDb,
                Place::Table,
                "item|an item|Items|New item|This table has no items.",
            ),
            (
                Store::DynamoDb,
                Place::SecondaryIndex,
                "item|an item|Items|New item|This index has no items.",
            ),
            (
                Store::Cassandra,
                Place::Table,
                "row|a row|Rows|New row|This table has no rows.",
            ),
            (
                Store::Cassandra,
                Place::View,
                "row|a row|Rows|New row|This view has no rows.",
            ),
            (
                Store::MongoDb,
                Place::View,
                "document|a document|Documents|New document|This view has no documents.",
            ),
        ] {
            assert_eq!(text(store, kind), expected);
        }
    }
}
