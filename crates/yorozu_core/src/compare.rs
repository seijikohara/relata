//! Compares two results, and the definitions of two tables.
//!
//! # Values with the same meaning
//!
//! The two databases can be of different kinds, so these values are equal:
//!
//! - Numbers with the same value, such as `1.0`, `1.00`, and `1`. A
//!   floating-point number has the value of its shortest decimal form.
//! - `1` and true, and also `0` and false. MySQL has no type for truth values.
//! - Times that differ only in zeros at the end, such as `08:15:00` and
//!   `08:15:00.000`. A date is equal to its first moment.
//! - Times with an offset that are the same moment. A time without an offset is
//!   never equal to a time with an offset.
//! - JSON documents that differ only in white space, in the order of the keys, or
//!   in the form of a number.
//! - A text and a date, a document, or a UUID with the same meaning, if one of
//!   the two columns has such a type.
//!
//! NULL is equal only to NULL. All other texts must be exactly the same,
//! including the case and the spaces at the end.

mod meaning;
mod structure;

use std::{
    collections::{HashMap, VecDeque},
    hash::Hash,
};

use crate::{Column, Error, Row};

use meaning::Meaning;
pub use structure::{
    Difference, Property, TableComparison, TableListComparison, compare_table_lists, compare_tables,
};

/// The number of characters of a key that an error shows.
const SHOWN_KEY_LENGTH: usize = 80;

/// One of the two sides of a comparison.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Side {
    /// The first argument.
    Left,
    /// The second argument.
    Right,
}

impl std::fmt::Display for Side {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(match self {
            Self::Left => "left",
            Self::Right => "right",
        })
    }
}

/// A result for a comparison.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ResultSet<'a> {
    /// The columns.
    pub columns: &'a [Column],
    /// The rows.
    pub rows: &'a [Row],
    /// Whether the rows are the complete result. The value is false if the
    /// result stopped at a limit.
    pub is_complete: bool,
}

/// The differences between two results. A row is a position in
/// [`ResultSet::rows`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RowComparison {
    /// The columns of both results in the order of the left result. The
    /// comparison ignores all other columns.
    pub columns: Vec<ColumnPair>,
    /// The positions of the columns that only the left result has.
    pub left_columns: Vec<usize>,
    /// The positions of the columns that only the right result has.
    pub right_columns: Vec<usize>,
    /// The rows whose key only the left result has. See [`Self::coverage`].
    pub only_left: Vec<usize>,
    /// The rows whose key only the right result has. See [`Self::coverage`].
    pub only_right: Vec<usize>,
    /// The rows with the same key and with other values.
    pub changed: Vec<ChangedRow>,
    /// The number of rows that are equal.
    pub equal: usize,
    /// Whether the comparison saw all rows.
    pub coverage: Coverage,
}

/// A column that both results have.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ColumnPair {
    /// The name in the left result.
    pub name: String,
    /// The position in the left result.
    pub left: usize,
    /// The position in the right result.
    pub right: usize,
    /// Whether the column identifies the rows.
    pub is_key: bool,
}

/// Two rows with the same key and with other values.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ChangedRow {
    /// The row in the left result.
    pub left: usize,
    /// The row in the right result.
    pub right: usize,
    /// The positions in [`RowComparison::columns`] of the different values.
    pub columns: Vec<usize>,
}

/// Whether a comparison saw all rows.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Coverage {
    /// Both results are complete.
    Complete,
    /// The left result has more rows. A row in [`RowComparison::only_right`] can
    /// therefore also exist on the left side.
    LeftIsCut,
    /// The right result has more rows. A row in [`RowComparison::only_left`] can
    /// therefore also exist on the right side.
    RightIsCut,
    /// Both results have more rows, so both lists are uncertain.
    BothAreCut,
}

impl Coverage {
    /// Returns whether the other side certainly lacks the rows that only this
    /// side has.
    pub fn is_certain(self, side: Side) -> bool {
        match side {
            Side::Left => matches!(self, Self::Complete | Self::LeftIsCut),
            Side::Right => matches!(self, Self::Complete | Self::RightIsCut),
        }
    }
}

/// Compares two results. The columns in `key` identify a row.
///
/// The columns match by their names. The case of the names matters only if two
/// names of one result differ in nothing else.
///
/// # Errors
///
/// Returns [`Error::DuplicateKey`] if two rows of one result have the same key.
/// Returns [`Error::NotPossible`] if the key is empty, or if a result lacks a
/// column of the key.
pub fn compare_rows(
    left: ResultSet<'_>,
    right: ResultSet<'_>,
    key: &[String],
) -> Result<RowComparison, Error> {
    if key.is_empty() {
        return Err(Error::NotPossible(
            "Choose at least one column that identifies a row.".to_owned(),
        ));
    }
    let mut columns = pairs(left.columns, right.columns);
    for name in key {
        let lower = name.to_lowercase();
        let exact = columns.iter().position(|pair| pair.name == *name);
        let similar = || {
            let mut pairs = columns.iter();
            pairs.position(|pair| pair.name.to_lowercase() == lower)
        };
        let Some(pair) = exact.or_else(similar) else {
            return Err(Error::NotPossible(format!(
                "The two results do not both have the column {name}. Choose another key."
            )));
        };
        columns[pair].is_key = true;
    }
    let meanings: Vec<Meaning> = columns
        .iter()
        .map(|pair| Meaning::of(&left.columns[pair.left], &right.columns[pair.right]))
        .collect();
    let keys = |side: Side, rows: &[Row]| -> Result<HashMap<Vec<String>, usize>, Error> {
        let mut keys = HashMap::with_capacity(rows.len());
        for (index, row) in rows.iter().enumerate() {
            let cells = columns
                .iter()
                .zip(&meanings)
                .filter(|(pair, _)| pair.is_key);
            let cells: Vec<_> = cells
                .map(|(pair, meaning)| match side {
                    Side::Left => (&row[pair.left], meaning),
                    Side::Right => (&row[pair.right], meaning),
                })
                .collect();
            let key = cells.iter().map(|(value, meaning)| meaning.write(value));
            if keys.insert(key.collect(), index).is_some() {
                let texts: Vec<String> = cells.iter().map(|(value, _)| value.to_string()).collect();
                let key = texts.join(", ").chars().take(SHOWN_KEY_LENGTH).collect();
                return Err(Error::DuplicateKey { side, key });
            }
        }
        Ok(keys)
    };
    let left_keys = keys(Side::Left, left.rows)?;
    let mut right_keys = keys(Side::Right, right.rows)?;

    let matches = |side: fn(&ColumnPair) -> usize| -> Vec<Option<usize>> {
        columns.iter().map(|pair| Some(side(pair))).collect()
    };
    let mut comparison = RowComparison {
        left_columns: unmatched(&matches(|pair| pair.left), left.columns.len()),
        right_columns: unmatched(&matches(|pair| pair.right), right.columns.len()),
        only_left: Vec::new(),
        only_right: Vec::new(),
        changed: Vec::new(),
        equal: 0,
        coverage: match (left.is_complete, right.is_complete) {
            (true, true) => Coverage::Complete,
            (false, true) => Coverage::LeftIsCut,
            (true, false) => Coverage::RightIsCut,
            (false, false) => Coverage::BothAreCut,
        },
        columns,
    };
    let mut left_keys: Vec<(Vec<String>, usize)> = left_keys.into_iter().collect();
    left_keys.sort_unstable_by_key(|(_, index)| *index);
    for (key, left_index) in left_keys {
        let Some(right_index) = right_keys.remove(&key) else {
            comparison.only_left.push(left_index);
            continue;
        };
        let (left_row, right_row) = (&left.rows[left_index], &right.rows[right_index]);
        let pairs = comparison.columns.iter().zip(&meanings).enumerate();
        let different: Vec<usize> = pairs
            .filter(|(_, (pair, meaning))| {
                !pair.is_key && !meaning.is_same(&left_row[pair.left], &right_row[pair.right])
            })
            .map(|(index, _)| index)
            .collect();
        if different.is_empty() {
            comparison.equal += 1;
        } else {
            comparison.changed.push(ChangedRow {
                left: left_index,
                right: right_index,
                columns: different,
            });
        }
    }
    comparison.only_right = right_keys.into_values().collect();
    comparison.only_right.sort_unstable();
    Ok(comparison)
}

/// Finds the columns with the same name.
fn pairs(left: &[Column], right: &[Column]) -> Vec<ColumnPair> {
    let names = |columns: &[Column]| -> Vec<String> {
        columns.iter().map(|column| column.name.clone()).collect()
    };
    let matches = match_names(&names(left), &names(right));
    let found = left.iter().zip(matches).enumerate();
    found
        .filter_map(|(index, (column, right))| {
            Some(ColumnPair {
                name: column.name.clone(),
                left: index,
                right: right?,
                is_key: false,
            })
        })
        .collect()
}

/// Returns the position in the right list for each name of the left list. An
/// exact name has priority over a name with another case.
fn match_names(left: &[String], right: &[String]) -> Vec<Option<usize>> {
    let mut matches = vec![None; left.len()];
    match_items(&mut matches, left, right, |name| Some(name.clone()));
    match_items(&mut matches, left, right, |name| Some(name.to_lowercase()));
    matches
}

/// Finds a right item with the same key for each left item without a match. A
/// right item belongs to only one left item. An item without a key never matches.
pub(crate) fn match_items<T, K: Eq + Hash>(
    matches: &mut [Option<usize>],
    left: &[T],
    right: &[T],
    key: impl Fn(&T) -> Option<K>,
) {
    let mut free: HashMap<K, VecDeque<usize>> = HashMap::new();
    for index in unmatched(matches, right.len()) {
        if let Some(key) = key(&right[index]) {
            free.entry(key).or_default().push_back(index);
        }
    }
    for (item, found) in left.iter().zip(matches) {
        if found.is_none() {
            *found = key(item).and_then(|key| free.get_mut(&key)?.pop_front());
        }
    }
}

/// Returns the right positions without a match.
fn unmatched(matches: &[Option<usize>], count: usize) -> Vec<usize> {
    let mut is_free = vec![true; count];
    for index in matches.iter().flatten() {
        is_free[*index] = false;
    }
    (0..count).filter(|&index| is_free[index]).collect()
}

#[cfg(test)]
mod tests;
