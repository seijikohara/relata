//! The statements for the server.
//!
//! Cassandra has no mode that only reads. The protection of a connection depends on the types
//! of the module: only [`Write`] can change something, and it needs a [`Permit`].

use scylla::statement::Statement;

use super::{
    Permit, Place, PlaceKind,
    cql::{name, text},
    filter::Condition,
};
use crate::Direction;

/// The rows in one answer for a list of the structure, or for a count.
const PAGE_SIZE: usize = 5_000;

/// A statement that cannot change anything. Only the functions of the module create the
/// value, and each one writes a `SELECT` or a `DESCRIBE`.
#[derive(Clone, Debug)]
pub(super) struct Read {
    text: String,
    page_size: usize,
    /// Where the condition of the user starts, in bytes.
    condition: usize,
}

impl Read {
    fn new(text: String) -> Self {
        Self {
            condition: text.len(),
            text,
            page_size: PAGE_SIZE,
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
        let columns = columns.join(", ");
        let conditions: Vec<String> = conditions
            .iter()
            .map(|(column, value)| format!("{column} = {}", text(value)))
            .collect();
        let start = if conditions.is_empty() { "" } else { " WHERE " };
        let conditions = conditions.join(" AND ");
        Self::new(format!(
            "SELECT {columns} FROM {schema}.{table}{start}{conditions}"
        ))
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
            page_size,
            ..Self::select("*", place, condition, &sort)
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
            page_size,
            ..self.clone()
        }
    }

    pub fn text(&self) -> &str {
        &self.text
    }

    /// Returns where the condition of the user starts, in bytes.
    pub fn condition(&self) -> usize {
        self.condition
    }

    pub fn statement(&self) -> Statement {
        let page_size = i32::try_from(self.page_size).unwrap_or(i32::MAX);
        Statement::new(&self.text).with_page_size(page_size.max(1))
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
