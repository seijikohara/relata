//! The selected rows of the list.

use std::collections::HashSet;

use yorozu_core::KeyName;

/// Identifies a row while the list changes.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum RowId {
    Key(KeyName),
    /// The start of the names of a group.
    Group(Vec<u8>),
}

/// What a click or a key does with the other selected rows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Extent {
    /// Only the row is selected.
    One,
    /// The rows from the last single row to the row are selected.
    Range,
    /// The row changes, and the others stay.
    Toggle,
}

/// The selected rows.
#[derive(Clone, Debug, Default)]
pub struct Selection {
    rows: HashSet<RowId>,
    /// The row with the keyboard focus.
    cursor: Option<RowId>,
    /// The start of a range.
    anchor: Option<RowId>,
}

impl Selection {
    pub fn contains(&self, row: &RowId) -> bool {
        self.rows.contains(row)
    }

    pub fn cursor(&self) -> Option<&RowId> {
        self.cursor.as_ref()
    }

    pub fn is_empty(&self) -> bool {
        self.rows.is_empty()
    }

    pub fn len(&self) -> usize {
        self.rows.len()
    }

    pub fn iter(&self) -> impl Iterator<Item = &RowId> {
        self.rows.iter()
    }

    /// Selects a row. `rows` returns all rows for a range.
    pub fn select(&mut self, row: RowId, extent: Extent, rows: impl FnOnce() -> Vec<RowId>) {
        match extent {
            Extent::One => {
                self.rows = HashSet::from([row.clone()]);
                self.anchor = Some(row.clone());
            }
            Extent::Toggle => {
                if !self.rows.remove(&row) {
                    self.rows.insert(row.clone());
                }
                self.anchor = Some(row.clone());
            }
            Extent::Range => {
                let rows = rows();
                let position = |id: &RowId| rows.iter().position(|row| row == id);
                let end = position(&row);
                let start = self.anchor.as_ref().and_then(position).or(end);
                if let (Some(start), Some(end)) = (start, end) {
                    let range = start.min(end)..=start.max(end);
                    self.rows = rows[range].iter().cloned().collect();
                }
            }
        }
        self.cursor = Some(row);
    }

    pub fn select_all(&mut self, rows: Vec<RowId>) {
        self.anchor = rows.first().cloned();
        self.cursor = self.cursor.take().or_else(|| rows.last().cloned());
        self.rows = rows.into_iter().collect();
    }

    /// Removes the rows that the list does not have any more.
    pub fn retain(&mut self, exists: impl Fn(&RowId) -> bool) {
        self.rows.retain(&exists);
        self.cursor = self.cursor.take().filter(&exists);
        self.anchor = self.anchor.take().filter(&exists);
    }

    pub fn clear(&mut self) {
        *self = Self::default();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(name: &str) -> RowId {
        RowId::Key(KeyName::new(name))
    }

    fn rows() -> Vec<RowId> {
        ["a", "b", "c", "d", "e"].map(row).into()
    }

    fn selected(selection: &Selection) -> Vec<RowId> {
        let rows = rows().into_iter();
        rows.filter(|row| selection.contains(row)).collect()
    }

    #[test]
    fn a_range_starts_at_the_last_single_row() {
        let mut selection = Selection::default();
        selection.select(row("c"), Extent::One, rows);
        selection.select(row("e"), Extent::Range, rows);
        assert_eq!(selected(&selection), [row("c"), row("d"), row("e")]);
        selection.select(row("b"), Extent::Range, rows);
        assert_eq!(selected(&selection), [row("b"), row("c")]);
        assert_eq!(selection.cursor(), Some(&row("b")));
        selection.select(row("e"), Extent::Toggle, rows);
        selection.select(row("b"), Extent::Toggle, rows);
        assert_eq!(selected(&selection), [row("c"), row("e")]);
        selection.select(row("a"), Extent::One, rows);
        assert_eq!(selection.len(), 1);
    }

    #[test]
    fn a_row_that_disappears_is_not_selected() {
        let mut selection = Selection::default();
        selection.select_all(rows());
        assert_eq!(selection.len(), 5);
        selection.retain(|id| *id == row("b"));
        assert_eq!(selected(&selection), [row("b")]);
        assert_eq!(selection.cursor(), None);
        // A range without a start contains only its end.
        selection.select(row("d"), Extent::Range, rows);
        assert_eq!(selected(&selection), [row("d")]);
    }
}
