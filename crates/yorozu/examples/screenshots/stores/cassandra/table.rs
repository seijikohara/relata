//! A table or a materialized view with its columns.

use std::cmp::Ordering;

use yorozu_core::{Data, Document};

use super::super::{condition, shop};

/// The type of a column.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Text,
    Uuid,
    Timestamp,
    Int,
    Decimal,
    Boolean,
    /// A set of texts.
    Set,
    /// A map from texts to numbers.
    Map,
}

impl Kind {
    pub fn name(self) -> &'static str {
        match self {
            Self::Text => "text",
            Self::Uuid => "uuid",
            Self::Timestamp => "timestamp",
            Self::Int => "int",
            Self::Decimal => "decimal",
            Self::Boolean => "boolean",
            Self::Set => "set<text>",
            Self::Map => "map<text, int>",
        }
    }

    /// Returns whether the server stores the parts of a value separately.
    pub fn has_parts(self) -> bool {
        matches!(self, Self::Set | Self::Map)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Role {
    Partition,
    Clustering {
        is_descending: bool,
    },
    /// All rows of a partition have the same value.
    Static,
    Regular,
}

#[derive(Clone, Copy, Debug)]
pub struct Column {
    pub name: &'static str,
    pub kind: Kind,
    pub role: Role,
}

impl Column {
    pub fn new(name: &'static str, kind: Kind, role: Role) -> Self {
        Self { name, kind, role }
    }

    pub fn is_key(&self) -> bool {
        matches!(self.role, Role::Partition | Role::Clustering { .. })
    }

    /// Returns the value of a row.
    pub fn value<'a>(&self, row: &'a Data) -> &'a Data {
        row.get(self.name).unwrap_or(&Data::Null)
    }
}

#[derive(Clone)]
pub struct Table {
    pub comment: &'static str,
    /// The partition key, the clustering key, and the other columns in the order of their names.
    pub columns: Vec<Column>,
    /// The rows of a table. A view has none, because the server calculates them.
    pub rows: Vec<Data>,
    /// The table with the rows of a view.
    pub source: Option<&'static str>,
}

impl Table {
    pub fn column(&self, name: &str) -> Option<&Column> {
        self.columns.iter().find(|column| column.name == name)
    }

    pub fn key(&self) -> impl Iterator<Item = &Column> {
        self.columns.iter().filter(|column| column.is_key())
    }

    pub fn clustering(&self) -> impl Iterator<Item = (&Column, bool)> {
        self.columns.iter().filter_map(|column| match column.role {
            Role::Clustering { is_descending } => Some((column, is_descending)),
            _ => None,
        })
    }

    /// Creates the document for a row.
    pub fn document(&self, row: Data) -> Document {
        let key = self.key();
        let key = key.map(|column| (column.name.to_owned(), column.value(&row).clone()));
        Document {
            id: Data::Object(key.collect()),
            value: row,
            version: None,
        }
    }

    /// Returns a row with all columns in their order.
    pub fn row(&self, value: &Data) -> Data {
        let columns = self.columns.iter();
        let fields = columns.map(|column| (column.name.to_owned(), column.value(value).clone()));
        Data::Object(fields.collect())
    }

    /// Returns whether two rows have the same primary key.
    pub fn is_same(&self, left: &Data, right: &Data) -> bool {
        let mut key = self.key();
        key.all(|column| condition::compare(column.value(left), column.value(right)).is_eq())
    }

    /// Compares the positions of two rows. The partitions have the order of a hash function.
    pub fn compare(&self, left: &Data, right: &Data, is_reversed: bool) -> Ordering {
        let partition = self.key().filter(|column| column.role == Role::Partition);
        let partition = partition.map(|column| {
            let (left, right) = (column.value(left), column.value(right));
            let order = hash(left).cmp(&hash(right));
            order.then_with(|| condition::compare(left, right))
        });
        let clustering = self.clustering().map(|(column, is_descending)| {
            let order = condition::compare(column.value(left), column.value(right));
            match is_descending == is_reversed {
                true => order,
                false => order.reverse(),
            }
        });
        partition
            .chain(clustering)
            .fold(Ordering::Equal, Ordering::then)
    }
}

fn hash(value: &Data) -> u64 {
    let text = value.to_text();
    let bytes = text.bytes();
    bytes.fold(0, |hash, byte| shop::mix(hash as usize ^ usize::from(byte)))
}
