//! Writes the rows of the table to a file, and reads rows from a file.

use std::path::PathBuf;

use gpui_kit::{Context, Window};
use relata_core::{Error, Filter, ImportedRows, InsertTarget, TableName};

use super::TableTab;
use crate::ui::exchange::{
    export::{self, Insert, Request, Source},
    import::{self, Target},
};

impl TableTab {
    /// Returns the table for INSERT statements.
    pub(super) fn insert_target(&self) -> Option<InsertTarget> {
        let table = self.structure.as_ref()?;
        Some(InsertTarget::of_table(self.connection.engine(), table))
    }

    /// Asks for a file for all rows that meet the conditions.
    pub fn export(&self, window: &mut Window, cx: &mut Context<Self>) {
        let (Some(table), Some(insert)) = (self.structure.clone(), self.insert_target()) else {
            return;
        };
        let query = self.query(cx);
        let name = table.name.name.clone();
        let rows = if query.filter == Filter::default() {
            format!("All rows of {name}")
        } else {
            format!("All rows of {name} that meet the conditions")
        };
        let explanation = if self.pending().is_some() {
            format!("{rows}. The file does not contain the changes that you did not apply.")
        } else {
            format!("{rows}, including those that the grid did not load yet.")
        };
        let request = Request {
            name,
            explanation: explanation.into(),
            insert: Insert::Table(insert),
            source: Source::Table {
                connection: self.connection.clone(),
                table,
                query,
            },
        };
        export::open(request, window, cx);
    }

    /// Returns whether the table accepts rows from a file.
    pub fn can_import(&self) -> bool {
        self.can_edit() && self.changes().is_some()
    }

    /// Asks for a file with new rows.
    pub fn import(&self, window: &mut Window, cx: &mut Context<Self>) {
        if self.can_import() {
            import::select_file(window, cx);
        }
    }

    /// Shows how the table receives the rows of a file.
    pub fn import_file(&self, path: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(target) = self.target(cx) {
            import::read_file(target, path, window, cx);
        }
    }

    fn target(&self, cx: &Context<Self>) -> Option<Target> {
        self.changes()?;
        Some(Target {
            tab: cx.weak_entity(),
            connections: self.connections.clone(),
            id: self.id.clone(),
            connection: self.connection.clone(),
            table: self.structure.clone()?,
        })
    }

    /// Adds the rows of a file to the changes of a table, and returns their number.
    ///
    /// # Errors
    ///
    /// Returns [`Error::NotPossible`] if the tab does not show the table any more, or if
    /// its structure changed.
    pub fn add_rows(
        &mut self,
        table: &TableName,
        rows: ImportedRows,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<usize, Error> {
        let changes = self.changes.get_mut(table).ok_or_else(|| {
            Error::NotPossible(format!("The table {} is not open any more.", table.name))
        })?;
        let count = rows.add_to(changes)?;
        self.show_changes(window, cx);
        Ok(count)
    }
}
