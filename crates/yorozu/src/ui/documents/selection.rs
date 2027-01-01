//! The selection by the names of its documents and its columns. The numbers of the rows and of
//! the columns change when the table gets other documents.

use gpui_kit::{App, Context};

use super::{columns::Column, grid::Grid, pending::Key};

/// The selected part of the table.
#[derive(PartialEq, Eq)]
pub(super) struct Selected {
    /// The document and the column with the keyboard focus.
    cell: (Key, Column),
    rows: Vec<Key>,
    /// `None` for complete rows, because they also get the new columns.
    columns: Option<Vec<Column>>,
}

impl Selected {
    pub fn of(grid: &Grid, cx: &App) -> Option<Self> {
        let (row, column) = grid.selected_cell(cx)?;
        let cell = (
            grid.rows(cx).get(row)?.key.clone(),
            grid.column(column, cx)?,
        );
        let (rows, columns) = grid.selection(cx)?;
        let rows = rows.into_iter().filter_map(|row| grid.rows(cx).get(row));
        let columns = columns.filter_map(|column| grid.column(column, cx));
        Some(Self {
            cell,
            rows: rows.map(|row| row.key.clone()).collect(),
            columns: (!grid.has_selected_rows(cx)).then(|| columns.collect()),
        })
    }

    /// Selects the same part again. If the parts of a larger selection moved, only the cell with
    /// the keyboard focus stays in the selection. Without the document, the selection ends,
    /// because the next command would concern another document.
    pub fn restore(&self, grid: &mut Grid, cx: &mut Context<Grid>) {
        if Self::of(grid, cx).as_ref() == Some(self) {
            return;
        }
        let (key, column) = &self.cell;
        let Some(row) = grid.rows(cx).iter().position(|row| row.key == *key) else {
            grid.clear_selection(cx);
            return;
        };
        // The first column identifies the document, so no command changes its value.
        let mut columns = (0..).map_while(|index| grid.column(index, cx));
        let column = columns.position(|other| other.is_same(column)).unwrap_or(0);
        grid.select(row, column, cx);
    }
}
