//! The columns of the table, which come from the fields of the documents.

use std::{borrow::Cow, collections::HashSet};

use yorozu_core::{Data, PlaceKind};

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
    /// An outer field of a document, or a property.
    Field(String),
}

impl Column {
    /// Returns the title.
    pub fn title(&self) -> &str {
        match self {
            Self::Id => "elementId",
            Self::Labels => "Labels",
            Self::From => "From",
            Self::To => "To",
            Self::Field(name) => name,
        }
    }

    /// Returns the name for the order of the documents. Only a field has one.
    pub fn sort_name(&self) -> Option<&str> {
        match self {
            Self::Field(name) => Some(name),
            _ => None,
        }
    }

    /// Returns whether the column identifies the document.
    pub fn is_key(&self) -> bool {
        match self {
            Self::Id => true,
            Self::Field(name) => name == ID,
            _ => false,
        }
    }

    /// Returns the value of a document, or `None` if the document does not have the field.
    pub fn value<'a>(&self, document: &'a Data) -> Option<Cow<'a, Data>> {
        // A new part of a graph has no identifier yet.
        let text = |text: &str| (!text.is_empty()).then(|| Cow::Owned(Data::text(text)));
        match (self, document) {
            (Self::Field(name), document) => {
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
    /// The number of fields without a column.
    hidden: usize,
}

impl Columns {
    /// Creates the columns that all documents of a place have.
    pub fn new(kind: PlaceKind) -> Self {
        let list = match kind {
            PlaceKind::Label => vec![Column::Id, Column::Labels],
            PlaceKind::RelationshipType => vec![Column::Id, Column::From, Column::To],
            _ => Vec::new(),
        };
        Self {
            list,
            names: HashSet::new(),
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

    /// Adds the new fields of a document.
    pub fn add(&mut self, document: &Data) {
        for (name, _) in document.fields().into_iter().flatten() {
            if self.names.contains(name) {
                continue;
            }
            self.names.insert(name.clone());
            let column = Column::Field(name.clone());
            if column.is_key() && matches!(document, Data::Object(_)) {
                self.list.insert(0, column);
            } else if self.list.len() < COLUMN_LIMIT {
                self.list.push(column);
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
    /// The label of the view with the table.
    pub title: &'static str,
    /// The label of the button that adds one.
    pub new: &'static str,
}

impl Words {
    pub fn of(kind: PlaceKind) -> Self {
        let (one, title, new) = match kind {
            PlaceKind::Label => ("node", "Nodes", "New node"),
            PlaceKind::RelationshipType => ("relationship", "Relationships", "New relationship"),
            _ => ("document", "Documents", "New document"),
        };
        Self { one, title, new }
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
        let mut columns = Columns::new(PlaceKind::Collection);
        columns.add(&document(&["b", "_id", "a"]));
        columns.add(&document(&["_id", "c", "a"]));
        assert_eq!(titles(&columns), ["_id", "b", "a", "c"]);
        assert_eq!(columns.hidden(), 0);
    }

    #[test]
    fn the_number_of_columns_has_a_limit() {
        let names: Vec<String> = (0..COLUMN_LIMIT + 5).map(|name| name.to_string()).collect();
        let names: Vec<&str> = names.iter().map(String::as_str).collect();
        let mut columns = Columns::new(PlaceKind::Collection);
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
        let mut columns = Columns::new(PlaceKind::Label);
        columns.add(&node("4:a:1"));
        assert_eq!(titles(&columns), ["elementId", "Labels", "_id"]);
        let id = Column::Id.value(&node("4:a:1")).unwrap().into_owned();
        assert_eq!(id, Data::text("4:a:1"));
        assert_eq!(Column::Id.value(&node("")), None);
        assert_eq!(Column::From.value(&node("4:a:1")), None);
    }
}
