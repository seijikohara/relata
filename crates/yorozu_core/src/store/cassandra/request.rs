//! The statements for the server.
//!
//! Cassandra has no mode that only reads. The protection of a connection depends on the types
//! of the module: only [`Write`] can change something, and it needs a [`Permit`].

use scylla::statement::{Consistency, Statement};

use super::{
    Permit, Place, PlaceKind,
    console::reads,
    cql::{name, text},
    filter::Condition,
};
use crate::{Direction, Error};

/// The rows in one answer for a list of the structure, or for a count.
pub(super) const PAGE_SIZE: usize = 5_000;

/// A statement that cannot change anything. Only the functions of the module create the
/// value. Each one writes a `SELECT` or a `DESCRIBE`, except [`Read::command`], which examines
/// the statement of the user.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Read {
    text: String,
    /// The number of rows in one answer. `None` asks for all rows at once.
    page_size: Option<usize>,
    /// Where the condition of the user starts, in bytes.
    condition: usize,
    /// The list that the answer contains, if it is complete.
    list: Option<List>,
    /// Whether the server first completes or discards the unfinished changes of the rows.
    is_serial: bool,
}

/// A list of names, for the suggestions of the console.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(super) struct List {
    /// The keyspace and the name of the table with the names.
    source: (&'static str, &'static str),
    /// The keyspace with the tables. `None` stands for the list of the keyspaces.
    pub keyspace: Option<String>,
}

impl List {
    /// Recognizes the requests for all keyspaces, and for all tables or views of a keyspace.
    fn of(
        source: (&'static str, &'static str),
        columns: &[&'static str],
        conditions: &[(&'static str, &str)],
    ) -> Option<Self> {
        let keyspace = match (source.1, columns, conditions) {
            ("keyspaces", ["keyspace_name"], []) => None,
            ("tables" | "views", ["table_name" | "view_name"], [("keyspace_name", keyspace)]) => {
                Some((*keyspace).to_owned())
            }
            _ => return None,
        };
        Some(Self { source, keyspace })
    }
}

impl Read {
    fn new(text: String) -> Self {
        Self {
            list: None,
            is_serial: false,
            condition: text.len(),
            text,
            page_size: Some(PAGE_SIZE),
        }
    }

    /// Accepts a statement of the user that only reads.
    ///
    /// # Errors
    ///
    /// Returns [`Error::Protected`] for every other statement.
    pub fn command(text: &str) -> Result<Self, Error> {
        match reads(text) {
            true => Ok(Self::new(text.to_owned())),
            false => Err(Error::Protected),
        }
    }

    /// Reads the version of the server.
    pub fn version() -> Self {
        let text = "SELECT release_version FROM system.local WHERE key = 'local'";
        Self::new(text.to_owned())
    }

    /// Reads the columns of a table of the structure.
    ///
    /// - The keyspace `system_schema` describes the stored tables. `system_virtual_schema`
    ///   describes the tables that the server calculates.
    /// - `conditions` limits the rows with equal texts.
    pub fn schema(
        schema: &'static str,
        table: &'static str,
        columns: &[&'static str],
        conditions: &[(&'static str, &str)],
    ) -> Self {
        let list = List::of((schema, table), columns, conditions);
        let columns = columns.join(", ");
        let conditions: Vec<String> = conditions
            .iter()
            .map(|(column, value)| format!("{column} = {}", text(value)))
            .collect();
        let start = if conditions.is_empty() { "" } else { " WHERE " };
        let conditions = conditions.join(" AND ");
        Self {
            list,
            ..Self::new(format!(
                "SELECT {columns} FROM {schema}.{table}{start}{conditions}"
            ))
        }
    }

    /// Asks for the statements that create a table or a view.
    pub fn definition(place: &Place) -> Self {
        let kind = match place.kind {
            PlaceKind::View => "MATERIALIZED VIEW",
            _ => "TABLE",
        };
        Self::new(format!("DESCRIBE {kind} {}", target(place)))
    }

    /// Reads rows of a table.
    pub fn rows(
        place: &Place,
        condition: &Condition<'_>,
        sort: &[(String, Direction)],
        page_size: usize,
    ) -> Self {
        let sort: Vec<String> = sort
            .iter()
            .map(|(column, direction)| match direction {
                Direction::Ascending => format!("{} ASC", name(column)),
                Direction::Descending => format!("{} DESC", name(column)),
            })
            .collect();
        let sort = match sort.is_empty() {
            true => String::new(),
            false => format!(" ORDER BY {}", sort.join(", ")),
        };
        Self {
            page_size: Some(page_size),
            ..Self::select("*", place, condition, &sort)
        }
    }

    /// Reads one row after a change with an unknown result. `key` is the condition of the
    /// change, and `column` belongs to the primary key.
    pub fn settled(place: &Place, column: &str, key: &str) -> Self {
        Self {
            is_serial: true,
            ..Self::new(format!(
                "SELECT {} FROM {} WHERE {key} LIMIT 1",
                name(column),
                target(place)
            ))
        }
    }

    /// Counts rows of a table.
    pub fn count(place: &Place, condition: &Condition<'_>) -> Self {
        Self::select("COUNT(*)", place, condition, "")
    }

    fn select(columns: &str, place: &Place, condition: &Condition<'_>, sort: &str) -> Self {
        let mut text = format!("SELECT {columns} FROM {}", target(place));
        if !condition.restriction().is_empty() {
            text.push_str(" WHERE ");
        }
        let start = text.len();
        text.push_str(condition.restriction());
        text.push_str(sort);
        if condition.allows_filtering() {
            text.push_str(" ALLOW FILTERING");
        }
        Self {
            condition: start,
            ..Self::new(text)
        }
    }

    /// Returns the statement with another number of rows in one answer.
    pub fn with_page_size(&self, page_size: usize) -> Self {
        Self {
            page_size: Some(page_size),
            ..self.clone()
        }
    }

    /// Returns the statement for one answer with all rows. The statement has to limit them.
    pub fn without_pages(&self) -> Self {
        Self {
            page_size: None,
            ..self.clone()
        }
    }

    pub fn has_pages(&self) -> bool {
        self.page_size.is_some()
    }

    pub fn text(&self) -> &str {
        &self.text
    }

    /// Returns the list that the answer contains.
    pub fn list(&self) -> Option<&List> {
        self.list.as_ref()
    }

    /// Returns where the condition of the user starts, in bytes.
    pub fn condition(&self) -> usize {
        self.condition
    }

    pub fn statement(&self) -> Statement {
        let mut statement = Statement::new(&self.text);
        if let Some(page_size) = self.page_size {
            statement.set_page_size(i32::try_from(page_size).unwrap_or(i32::MAX).max(1));
        }
        if self.is_serial {
            statement.set_consistency(Consistency::LocalSerial);
        }
        statement
    }
}

/// A statement that changes something.
#[derive(Clone, Debug)]
pub(super) struct Write {
    text: String,
}

impl Write {
    pub fn new(text: impl Into<String>, _: Permit) -> Self {
        Self { text: text.into() }
    }

    pub fn statement(&self) -> Statement {
        Statement::new(&self.text)
    }
}

/// Writes the keyspace and the name of a table.
pub(super) fn target(place: &Place) -> String {
    format!("{}.{}", name(place.root()), name(place.name()))
}
