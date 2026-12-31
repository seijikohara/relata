//! The selection by the identity of its rows. The numbers of the rows change when the grid
//! gets other rows.

use gpui_kit::Context;

use super::{TableTab, field::RowId};

/// The selected rows of the grid. A row is `None` if the app cannot identify it. The grid
/// shows such a row after the database accepted a new row, until the answer with its key.
pub(super) struct Selected {
    /// The row with the keyboard focus, and its column.
    cell: (Option<RowId>, usize),
    /// The numbers and the rows of the complete selection.
    rows: Vec<(usize, Option<RowId>)>,
}

impl TableTab {
    /// Returns the selection before the rows change, or `None` without a selection.
    pub(super) fn selected(&self, cx: &Context<Self>) -> Option<Selected> {
        let grid = self.grid.read(cx);
        let (row, column) = grid.selected_cell(cx)?;
        let (rows, _) = grid.selection(cx)?;
        let rows = rows.into_iter();
        Some(Selected {
            cell: (self.row_id(row), column),
            rows: rows.map(|row| (row, self.row_id(row))).collect(),
        })
    }

    /// Selects the same rows again. If a row of a larger selection moved or has no identity,
    /// only the cell with the keyboard focus stays in the selection. If the row of that cell
    /// is gone or has no identity, the selection ends, because the next command would concern
    /// another row.
    pub(super) fn follow_selection(&self, selected: &Selected, cx: &mut Context<Self>) {
        let mut rows = selected.rows.iter();
        let has_selection = self.grid.read(cx).selected_cell(cx).is_some();
        let is_at =
            |(row, id): &(usize, Option<RowId>)| id.as_ref().is_some_and(|id| self.is_at(*row, id));
        if has_selection && rows.all(is_at) {
            return;
        }
        let (id, column) = &selected.cell;
        let row = id.as_ref().and_then(|id| self.position_of(id));
        self.grid.update(cx, |grid, cx| match row {
            Some(row) => grid.select(row, *column, cx),
            None => grid.clear_selection(cx),
        });
    }

    /// Returns whether a row has its number again. The function compares only two rows,
    /// because a selection can contain all rows.
    fn is_at(&self, number: usize, id: &RowId) -> bool {
        match (id, self.row_id(number)) {
            (RowId::Stored(row), Some(RowId::Stored(other))) => self.is_same_row(row, &other),
            (RowId::New(row), Some(RowId::New(other))) => *row == other,
            _ => false,
        }
    }
}
