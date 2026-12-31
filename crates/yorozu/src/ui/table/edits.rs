//! The changes of the rows that the database does not have yet.

use std::collections::HashSet;

use gpui_kit::{App, Context, SharedString, Window};
use yorozu_core::{ChangeSet, Comparison, Row, RowState, Summary, TableName, Test, Value};

use super::{TableTab, field::RowId};
use crate::{
    format,
    ui::{
        grid::{GridRow, RowMark},
        notices,
    },
};

/// Describes the changes, such as "3 changes in orders: 1 added, 2 deleted".
pub(super) fn describe(table: &TableName, summary: Summary) -> String {
    let parts = [
        (summary.inserted, "added"),
        (summary.updated, "updated"),
        (summary.deleted, "deleted"),
    ];
    let parts: Vec<String> = parts
        .into_iter()
        .filter(|(count, _)| *count > 0)
        .map(|(count, verb)| format!("{} {verb}", format::digits(count)))
        .collect();
    format!(
        "{} in {}: {}",
        format::count(total(summary), "change"),
        table.name,
        parts.join(", ")
    )
}

pub(super) fn total(summary: Summary) -> usize {
    summary.inserted + summary.updated + summary.deleted
}

/// Overlays the changes on a row of the database.
fn overlay(changes: &ChangeSet, row: &[Value]) -> GridRow {
    let row = row.to_vec();
    let mark = match changes.state(&row) {
        RowState::Unchanged => return GridRow::new(row),
        RowState::Updated => RowMark::Updated,
        RowState::Deleted => RowMark::Deleted,
    };
    let mut values = row.clone();
    let mut changed = Vec::new();
    for (column, value) in values.iter_mut().enumerate() {
        if let Some(new) = changes.value(&row, column) {
            *value = new.clone();
            changed.push(column);
        }
    }
    GridRow {
        mark,
        changed,
        ..GridRow::new(values)
    }
}

fn new_row(values: &[Option<Value>]) -> GridRow {
    let automatic = values
        .iter()
        .enumerate()
        .filter(|(_, value)| value.is_none())
        .map(|(column, _)| column)
        .collect();
    let values = values.iter();
    GridRow {
        mark: RowMark::Added,
        automatic,
        ..GridRow::new(
            values
                .map(|value| value.clone().unwrap_or(Value::Null))
                .collect(),
        )
    }
}

impl TableTab {
    /// Returns the changes of the current table.
    pub(super) fn changes(&self) -> Option<&ChangeSet> {
        self.changes.get(self.table())
    }

    /// Prepares the changes after the structure of the table is known.
    pub(super) fn prepare_changes(&mut self) {
        self.edit_problem = None;
        let Some(structure) = &self.structure else {
            return;
        };
        if self.changes().is_some_and(|changes| !changes.is_empty()) {
            return;
        }
        match ChangeSet::new(self.connection.engine(), structure) {
            Ok(changes) => {
                self.changes.insert(self.table().clone(), changes);
            }
            Err(problem) => self.edit_problem = Some(problem.to_string().into()),
        }
    }

    /// Returns the rows with the changes of the user.
    pub(super) fn grid_rows(&self) -> Vec<GridRow> {
        let rows = self.content.rows.iter();
        let Some(changes) = self.changes().filter(|changes| !changes.is_empty()) else {
            return rows.map(|row| GridRow::new(row.clone())).collect();
        };
        rows.map(|row| overlay(changes, row))
            .chain(changes.new_rows().map(|(_, values)| new_row(values)))
            .collect()
    }

    /// Returns whether the user can change the rows.
    pub(super) fn can_edit(&self) -> bool {
        self.structure.is_some() && self.edit_problem.is_none()
    }

    /// Returns the reason for read-only rows.
    pub(super) fn edit_problem(&self) -> Option<&SharedString> {
        self.edit_problem.as_ref()
    }

    /// Discards the changes that the tab describes.
    pub fn discard_pending(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(table) = self.pending().map(|changes| changes.table().name.clone()) {
            self.discard(&table, window, cx);
        }
    }

    /// Returns whether the last rows of the grid are new.
    pub(super) fn has_new_rows(&self) -> bool {
        self.changes()
            .is_some_and(|changes| changes.new_rows().next().is_some())
    }

    pub(super) fn row_id(&self, index: usize) -> Option<RowId> {
        if let Some(row) = self.content.rows.get(index) {
            return Some(RowId::Stored(row.clone()));
        }
        let index = index - self.content.rows.len();
        let (row, _) = self.changes()?.new_rows().nth(index)?;
        Some(RowId::New(row))
    }

    /// Returns the table with changes that the tab describes. The current table
    /// has priority over the other tables of the trail.
    pub(super) fn pending(&self) -> Option<&ChangeSet> {
        self.changes()
            .filter(|changes| !changes.is_empty())
            .or_else(|| self.changes.values().find(|changes| !changes.is_empty()))
    }

    /// Returns the statements for the changes that the tab describes.
    pub fn statements(&self) -> Vec<String> {
        let statements = self.pending().map(ChangeSet::statements);
        let statements = statements.into_iter().flatten();
        statements.map(|change| change.text).collect()
    }

    /// Remembers what a sheet writes to the database. `None` means that the sheet
    /// has the result.
    pub(in crate::ui) fn set_writing(&mut self, work: Option<String>, cx: &mut Context<Self>) {
        self.writing = work.map(SharedString::from);
        cx.notify();
    }

    /// Explains what the user loses if the tab closes now.
    pub fn unfinished_work(&self, cx: &App) -> Option<String> {
        if let Some(writing) = &self.writing {
            return Some(writing.to_string());
        }
        if let Some(changes) = self.pending() {
            let description = describe(&changes.table().name, changes.summary());
            return Some(format!(
                "{description}. The database does not have them yet."
            ));
        }
        let name = &self.table().name;
        self.has_new_text(cx)
            .then(|| format!("The text of a field in {name} is not a change yet."))
    }

    /// Changes the current table, and shows the result.
    fn change(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
        edit: impl FnOnce(&mut ChangeSet),
    ) {
        let table = self.table().clone();
        if let Some(changes) = self.changes.get_mut(&table) {
            changes.together(edit);
            self.show_changes(window, cx);
        }
    }

    pub(super) fn show_changes(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let rows = self.grid_rows();
        let has_more = self.content.next.is_some() && !self.has_new_rows();
        self.grid.update(cx, |grid, cx| {
            grid.set_rows(rows, has_more, cx);
        });
        self.place_field(window, cx);
        cx.notify();
    }

    /// Accepts the open field before another edit. The function returns `false`
    /// if the table does not accept a change, and explains the reason.
    pub(super) fn begin_edit(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if let Some(problem) = &self.edit_problem {
            notices::inform("The rows are read-only", problem.clone(), window, cx);
        }
        self.edit_problem.is_none() && self.changes().is_some() && self.settle_field(window, cx)
    }

    /// Sets cells of some rows to the same value.
    pub(super) fn set_value(
        &mut self,
        rows: Vec<RowId>,
        columns: std::ops::Range<usize>,
        value: &Value,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<(), SharedString> {
        let mut result = Ok(());
        self.change(window, cx, |changes| {
            for row in &rows {
                for column in columns.clone() {
                    let set = match row {
                        RowId::Stored(row) if changes.state(row) == RowState::Deleted => Ok(()),
                        RowId::Stored(row) => changes.set(row, column, value.clone()),
                        RowId::New(row) => {
                            changes.set_new(*row, column, value.clone());
                            Ok(())
                        }
                    };
                    if let Err(problem) = set {
                        result = Err(problem.to_string().into());
                    }
                }
            }
        });
        result
    }

    /// Returns the identities of the rows at some positions of the grid.
    fn row_ids(&self, rows: &[usize]) -> Vec<RowId> {
        rows.iter().filter_map(|row| self.row_id(*row)).collect()
    }

    /// Sets the selected cells to NULL.
    pub(super) fn set_null(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.begin_edit(window, cx) {
            return;
        }
        let Some((rows, columns)) = self.grid.read(cx).selection(cx) else {
            return;
        };
        let required = self.structure.as_ref().and_then(|structure| {
            let mut columns = structure.columns.get(columns.clone())?.iter();
            columns.find(|column| !column.is_nullable)
        });
        if let Some(column) = required {
            let problem = format!("The column {} does not accept NULL.", column.name);
            notices::inform("The value does not change", problem, window, cx);
            return;
        }
        if let Err(problem) = self.set_value(self.row_ids(&rows), columns, &Value::Null, window, cx)
        {
            notices::inform("The value does not change", problem, window, cx);
        }
    }

    /// Adds a row, and edits its first cell without a value.
    pub(super) fn insert_row(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.begin_edit(window, cx) {
            return;
        }
        let values = self.values_of_filter();
        self.change(window, cx, |changes| {
            changes.insert(values);
        });
        let rows = self.grid.read(cx).rows(cx);
        let row = rows.len() - 1;
        // The next step of the user is the first value that the database does
        // not choose.
        let first = self.structure.as_ref().and_then(|structure| {
            let mut columns = structure.columns.iter().enumerate();
            columns.find_map(|(index, column)| {
                let is_open = rows[row].automatic.contains(&index) && !column.is_auto_increment;
                is_open.then_some(index)
            })
        });
        self.edit_cell(row, first.unwrap_or_default(), window, cx);
    }

    /// Returns the values that the conditions of the rows require. The database
    /// chooses the key.
    fn values_of_filter(&self) -> Vec<(usize, Value)> {
        let Some(structure) = &self.structure else {
            return Vec::new();
        };
        let conditions = self.station().filter.conditions.iter();
        conditions
            .filter(|condition| !structure.primary_key.contains(&condition.column))
            .filter_map(|condition| {
                let Test::Compare(Comparison::Equal, value) = &condition.test else {
                    return None;
                };
                let mut columns = structure.columns.iter();
                let column = columns.position(|column| column.name == condition.column)?;
                Some((column, value.clone()))
            })
            .collect()
    }

    /// Adds a copy of each selected row.
    pub(super) fn duplicate_rows(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.begin_edit(window, cx) {
            return;
        }
        let Some((rows, _)) = self.grid.read(cx).selection(cx) else {
            return;
        };
        let all = self.grid.read(cx).rows(cx);
        let rows: Vec<GridRow> = rows.iter().map(|row| all[*row].clone()).collect();
        let count = rows.len();
        self.change(window, cx, |changes| {
            for row in rows {
                if row.mark == RowMark::Added {
                    let values = row.values.into_iter().enumerate();
                    changes.insert(values.filter(|(column, _)| !row.automatic.contains(column)));
                } else {
                    changes.duplicate(&row.values);
                }
            }
        });
        // The change can also remove rows from the grid: the new rows that the database
        // accepted, until the grid has the answer with them.
        let first = self.grid.read(cx).rows(cx).len() - count;
        self.grid.update(cx, |grid, cx| grid.select(first, 0, cx));
    }

    /// Marks the selected rows for the deletion. If all of them have the mark,
    /// the function removes it.
    pub(super) fn delete_rows(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.begin_edit(window, cx) {
            return;
        }
        let Some((rows, _)) = self.grid.read(cx).selection(cx) else {
            return;
        };
        let are_deleted = {
            let all = self.grid.read(cx).rows(cx);
            rows.iter().all(|row| all[*row].mark == RowMark::Deleted)
        };
        let ids = self.row_ids(&rows);
        let mut problems = HashSet::new();
        self.change(window, cx, |changes| {
            for id in ids {
                match id {
                    RowId::Stored(row) if are_deleted => changes.restore(&row),
                    RowId::Stored(row) => {
                        if let Err(problem) = changes.delete(&row) {
                            problems.insert(problem.to_string());
                        }
                    }
                    RowId::New(row) => changes.remove_new(row),
                }
            }
        });
        if let Some(problem) = problems.into_iter().next() {
            notices::inform("The row does not change", problem, window, cx);
        }
    }

    /// Reverts the last edit, or repeats it.
    pub(super) fn step(&mut self, is_undo: bool, window: &mut Window, cx: &mut Context<Self>) {
        // The text of the field is the last edit.
        if !self.settle_field(window, cx) {
            return;
        }
        let table = self.table().clone();
        let has_changed = self.changes.get_mut(&table).is_some_and(|changes| {
            if is_undo {
                changes.undo()
            } else {
                changes.redo()
            }
        });
        if has_changed {
            self.show_changes(window, cx);
        }
    }

    /// Forgets the changes. The user can undo this step too.
    pub(super) fn discard(
        &mut self,
        table: &TableName,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if table == self.table() && !self.settle_field(window, cx) {
            self.cancel_field(window, cx);
        }
        if let Some(changes) = self.changes.get_mut(table) {
            changes.clear();
            self.show_changes(window, cx);
        }
    }

    /// Continues after the database accepted the changes of a table.
    pub(super) fn finish_changes(
        &mut self,
        table: &TableName,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let is_visible = table == self.table();
        if let Some(changes) = self.changes.get_mut(table) {
            if is_visible {
                accept_values(&mut self.content.rows, changes);
            }
            changes.finish();
        }
        self.reload(window, cx);
    }
}

/// Writes the accepted values to the rows. The rows stay in the grid until the answer with the
/// new rows, and the app identifies them by their keys. A key can be one of the changed values.
fn accept_values(rows: &mut [Row], changes: &ChangeSet) {
    for row in rows {
        if changes.state(row) != RowState::Updated {
            continue;
        }
        let values = (0..row.len()).map(|column| changes.value(row, column).cloned());
        let values: Vec<_> = values.collect();
        for (value, accepted) in row.iter_mut().zip(values) {
            if let Some(accepted) = accepted {
                *value = accepted;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_description_leaves_out_what_did_not_happen() {
        let table = TableName {
            schema: "main".to_owned(),
            name: "orders".to_owned(),
        };
        let summary = |inserted, updated, deleted| Summary {
            inserted,
            updated,
            deleted,
        };
        assert_eq!(
            describe(&table, summary(1, 1, 1)),
            "3 changes in orders: 1 added, 1 updated, 1 deleted"
        );
        assert_eq!(
            describe(&table, summary(0, 1, 0)),
            "1 change in orders: 1 updated"
        );
    }
}
