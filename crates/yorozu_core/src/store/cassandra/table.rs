//! The description of a table. A change needs the types and the roles of the columns.

use scylla::cluster::metadata::{ColumnType, NativeType};

use super::{
    Place, PlaceKind,
    request::Read,
    work::{Header, Work},
};
use crate::{Data, Error};

/// The keyspace with the descriptions of the stored tables.
pub(super) const STORED: &str = "system_schema";
/// The keyspace with the descriptions of the tables that the server calculates.
pub(super) const CALCULATED: &str = "system_virtual_schema";

/// What the server tells about the columns of a table, without their complete types.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Schema {
    pub kind: TableKind,
    /// The seconds after which the server deletes a new value, or 0.
    pub lifetime: i64,
    /// The columns of the primary key in their order, and then the other ones by name.
    pub columns: Vec<SchemaColumn>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum TableKind {
    Table,
    View,
    /// The server calculates the rows.
    Virtual,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct SchemaColumn {
    pub name: String,
    pub role: Role,
    /// The type in the language of the server, such as `frozen<list<int>>`.
    pub type_name: String,
}

/// The task of a column in its table. The order is the order of the columns.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum Role {
    /// The position in the partition key.
    Partition(i64),
    Clustering {
        position: i64,
        is_descending: bool,
    },
    /// All rows of a partition have the same value.
    Static,
    Regular,
}

/// A table that the user can change.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Table {
    pub kind: TableKind,
    /// The seconds after which the server deletes a new value, or 0.
    pub lifetime: i64,
    /// The columns in the order of `SELECT *`.
    pub columns: Vec<Column>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Column {
    pub name: String,
    pub kind: ColumnType<'static>,
    pub role: Role,
    /// Whether the server stores the parts of the value separately. It cannot distinguish an
    /// empty collection from a missing one.
    pub has_parts: bool,
}

impl Role {
    fn read(kind: &str, position: i64, order: &str) -> Self {
        match kind {
            "partition_key" => Self::Partition(position),
            "clustering" => Self::Clustering {
                position,
                is_descending: order == "desc",
            },
            "static" => Self::Static,
            _ => Self::Regular,
        }
    }

    pub fn is_partition(self) -> bool {
        matches!(self, Self::Partition(_))
    }

    pub fn is_key(self) -> bool {
        matches!(self, Self::Partition(_) | Self::Clustering { .. })
    }
}

impl Column {
    pub fn is_counter(&self) -> bool {
        self.kind == ColumnType::Native(NativeType::Counter)
    }
}

impl Schema {
    /// Reads the rows with the name, the kind, the position, the order, and the type.
    fn columns(rows: Vec<Vec<Data>>) -> Vec<SchemaColumn> {
        let text = |value: &Data| value.as_text().unwrap_or_default().to_owned();
        let columns = rows.iter().filter_map(|row| match row.as_slice() {
            [name, kind, position, order, type_name] => Some(SchemaColumn {
                name: text(name),
                role: Role::read(
                    kind.as_text().unwrap_or_default(),
                    position.as_integer().unwrap_or_default(),
                    order.as_text().unwrap_or_default(),
                ),
                type_name: text(type_name),
            }),
            _ => None,
        });
        let mut columns: Vec<_> = columns.collect();
        columns.sort_by(|a, b| {
            let role = |column: &SchemaColumn| match column.role {
                Role::Static => Role::Regular,
                role => role,
            };
            role(a).cmp(&role(b)).then_with(|| a.name.cmp(&b.name))
        });
        columns
    }
}

impl Table {
    /// Combines the description of the server with the types of an answer.
    pub fn new(schema: &Schema, header: &[Header]) -> Self {
        let columns = header.iter().map(|(name, kind)| {
            let known = schema.columns.iter().find(|column| column.name == *name);
            Column {
                name: name.clone(),
                kind: kind.clone(),
                role: known.map_or(Role::Regular, |column| column.role),
                has_parts: matches!(
                    kind,
                    ColumnType::Collection { .. } | ColumnType::UserDefinedType { .. }
                ) && known
                    .is_some_and(|column| !column.type_name.starts_with("frozen<")),
            }
        });
        Self {
            kind: schema.kind,
            lifetime: schema.lifetime,
            columns: columns.collect(),
        }
    }

    /// Returns whether an answer has the same columns.
    pub fn has(&self, header: &[Header]) -> bool {
        let known = self.columns.iter();
        known
            .map(|column| (&column.name, &column.kind))
            .eq(header.iter().map(|(name, kind)| (name, kind)))
    }

    /// Returns the columns of the primary key in their order.
    pub fn key(&self) -> impl Iterator<Item = &Column> {
        self.columns.iter().filter(|column| column.role.is_key())
    }

    pub fn column(&self, name: &str) -> Option<&Column> {
        self.columns.iter().find(|column| column.name == name)
    }
}

impl Work<'_> {
    /// Reads the description of a table.
    pub async fn schema(&self, place: &Place) -> Result<Schema, Error> {
        let owner = [
            ("keyspace_name", place.root()),
            ("table_name", place.name()),
        ];
        let columns = |schema| {
            let names = [
                "column_name",
                "kind",
                "position",
                "clustering_order",
                "type",
            ];
            Read::schema(schema, "columns", &names, &owner)
        };
        let (stored, calculated) = (columns(STORED), columns(CALCULATED));
        let settings = Read::schema(STORED, "tables", &["default_time_to_live"], &owner);
        let (stored, settings) = tokio::join!(self.rows(&stored), self.rows(&settings));
        let (stored, settings) = (stored?, settings?);
        let (rows, kind) = match stored.is_empty() {
            true => (self.rows(&calculated).await?, TableKind::Virtual),
            false if settings.is_empty() => (stored, TableKind::View),
            false => (stored, TableKind::Table),
        };
        if rows.is_empty() {
            let kind = match place.kind {
                PlaceKind::View => "view",
                _ => "table",
            };
            return Err(Error::NotPossible(format!(
                "The {kind} {} does not exist. Read the list of the tables again.",
                place.path.join(".")
            )));
        }
        let lifetime = settings.first().and_then(|row| row.first()?.as_integer());
        Ok(Schema {
            kind,
            lifetime: lifetime.unwrap_or_default(),
            columns: Schema::columns(rows),
        })
    }
}
