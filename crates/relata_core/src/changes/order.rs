//! Orders the deletions of a table that refers to itself.

use std::collections::{HashMap, VecDeque};

use crate::{Row, TableStructure};

/// Moves each row before the row that it refers to. A tree of folders is an
/// example of such a table. The order of the other rows stays.
pub(super) fn children_first<'a>(table: &TableStructure, rows: Vec<&'a Row>) -> Vec<&'a Row> {
    let mut parents = vec![Vec::new(); rows.len()];
    let mut children = vec![0_usize; rows.len()];
    for key in &table.foreign_keys {
        if key.target != table.name {
            continue;
        }
        let targets: HashMap<String, usize> = rows
            .iter()
            .enumerate()
            .filter_map(|(index, row)| Some((values(table, row, &key.target_columns)?, index)))
            .collect();
        for (index, row) in rows.iter().enumerate() {
            let parent = values(table, row, &key.columns)
                .and_then(|values| targets.get(&values))
                .filter(|parent| **parent != index);
            if let Some(parent) = parent {
                parents[index].push(*parent);
                children[*parent] += 1;
            }
        }
    }
    let mut free: VecDeque<usize> = (0..rows.len())
        .filter(|index| children[*index] == 0)
        .collect();
    let mut order = Vec::with_capacity(rows.len());
    while let Some(index) = free.pop_front() {
        order.push(rows[index]);
        for parent in &parents[index] {
            children[*parent] -= 1;
            if children[*parent] == 0 {
                free.push_back(*parent);
            }
        }
    }
    // The rows of a circle have no correct order.
    let circle = (0..rows.len()).filter(|index| children[*index] > 0);
    order.extend(circle.map(|index| rows[index]));
    order
}

/// Returns a text that is equal for equal values. A reference with NULL has no
/// target.
fn values(table: &TableStructure, row: &Row, names: &[String]) -> Option<String> {
    let texts = names.iter().map(|name| {
        let index = table.columns.iter().position(|item| item.name == *name)?;
        let value = row.get(index).filter(|value| !value.is_null())?;
        Some(value.to_string())
    });
    let texts = texts.collect::<Option<Vec<_>>>()?;
    Some(format!("{texts:?}"))
}
