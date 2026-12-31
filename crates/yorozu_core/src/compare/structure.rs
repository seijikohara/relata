//! Compares the definitions of two tables, and two lists of tables.

use super::{match_items, match_names, unmatched};
use crate::{ColumnDefinition, ForeignKey, Index, Relation, TableName, TableStructure};

/// The differences between the definitions of two tables.
///
/// The names and the texts of the server matter, so two kinds of databases
/// usually have other types and other default values. Compare the field
/// [`ColumnDefinition::kind`] to find out whether two types are similar. The
/// names of the tables, the comments, and the triggers do not matter.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct TableComparison {
    /// The columns.
    pub columns: Vec<Difference<ColumnDefinition>>,
    /// The columns of both primary keys, if they are different.
    pub primary_key: Option<(Vec<String>, Vec<String>)>,
    /// The indexes except the indexes of the primary keys.
    pub indexes: Vec<Difference<Index>>,
    /// The references to other tables.
    pub foreign_keys: Vec<Difference<ForeignKey>>,
}

impl TableComparison {
    /// Returns whether the definitions are equal.
    pub fn is_empty(&self) -> bool {
        *self == Self::default()
    }
}

/// A difference between two parts of a table.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Difference<T> {
    /// Only the left table has the part.
    OnlyLeft(T),
    /// Only the right table has the part.
    OnlyRight(T),
    /// Both tables have the part, but it is not the same.
    Changed {
        /// The part of the left table.
        left: T,
        /// The part of the right table.
        right: T,
        /// What is different. The list is never empty.
        properties: Vec<Property>,
    },
}

/// A property of a column, of an index, or of a foreign key.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Property {
    /// The name. The case of a name matters only here.
    Name,
    /// The place of a column between the columns that both tables have.
    Position,
    /// The type of a column.
    Type,
    /// Whether a column accepts NULL.
    Nullable,
    /// The default value of a column.
    Default,
    /// The expression of a generated column.
    Generated,
    /// Whether the server creates a number for a column.
    AutoIncrement,
    /// The columns of an index, or both lists of columns of a foreign key.
    Columns,
    /// Whether an index is unique.
    Unique,
    /// The method of an index.
    Method,
    /// The condition of an index.
    Condition,
    /// The table that a foreign key points to. Two tables in the schemas of their
    /// references are the same if they have the same name.
    Target,
    /// What happens after an update of the target.
    OnUpdate,
    /// What happens after the target is deleted.
    OnDelete,
}

/// The differences between two lists of tables. A table is a position in its
/// list.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TableListComparison {
    /// The tables that only the left list has.
    pub only_left: Vec<usize>,
    /// The tables that only the right list has.
    pub only_right: Vec<usize>,
    /// The left and the right position of the tables that both lists have.
    pub both: Vec<(usize, usize)>,
}

/// Compares the tables and the views of two schemas by their names. The names of
/// the schemas do not matter.
pub fn compare_table_lists(left: &[Relation], right: &[Relation]) -> TableListComparison {
    let names = |list: &[Relation]| -> Vec<String> {
        list.iter().map(|item| item.name.name.clone()).collect()
    };
    let matches = match_names(&names(left), &names(right));
    let found = matches.iter().enumerate();
    TableListComparison {
        only_left: found
            .clone()
            .filter(|(_, right)| right.is_none())
            .map(|(left, _)| left)
            .collect(),
        only_right: unmatched(&matches, right.len()),
        both: found
            .filter_map(|(left, right)| Some((left, (*right)?)))
            .collect(),
    }
}

/// Compares the definitions of two tables.
pub fn compare_tables(left: &TableStructure, right: &TableStructure) -> TableComparison {
    let names = |table: &TableStructure| -> Vec<String> {
        table.columns.iter().map(|item| item.name.clone()).collect()
    };
    let matches = match_names(&names(left), &names(right));
    let moved = moved(&matches);
    let columns = differences(&left.columns, &right.columns, &matches, |index, a, b| {
        [
            (Property::Name, a.name != b.name),
            (Property::Position, moved.contains(&index)),
            (Property::Type, !is_same_word(&a.type_name, &b.type_name)),
            (Property::Nullable, a.is_nullable != b.is_nullable),
            (Property::Default, a.default != b.default),
            (Property::Generated, a.generated != b.generated),
            (
                Property::AutoIncrement,
                a.is_auto_increment != b.is_auto_increment,
            ),
        ]
        .to_vec()
    });

    let indexes = |table: &TableStructure| -> Vec<Index> {
        let indexes = table.indexes.iter().filter(|index| !index.is_primary);
        indexes.cloned().collect()
    };
    let (left_indexes, right_indexes) = (indexes(left), indexes(right));
    let mut matches = vec![None; left_indexes.len()];
    match_items(&mut matches, &left_indexes, &right_indexes, |index| {
        Some(index.name.clone())
    });
    // An index without a name gets one from the server, which can be another.
    match_items(&mut matches, &left_indexes, &right_indexes, |index| {
        Some(index.columns.clone())
    });
    let indexes = differences(&left_indexes, &right_indexes, &matches, |_, a, b| {
        [
            (Property::Name, a.name != b.name),
            (Property::Columns, a.columns != b.columns),
            (Property::Unique, a.is_unique != b.is_unique),
            (Property::Method, !is_same_word(&a.method, &b.method)),
            (Property::Condition, a.condition != b.condition),
        ]
        .to_vec()
    });

    let (left_keys, right_keys) = (&left.foreign_keys, &right.foreign_keys);
    let mut matches = vec![None; left_keys.len()];
    match_items(&mut matches, left_keys, right_keys, |key| {
        (!key.name.is_empty()).then(|| key.name.clone())
    });
    match_items(&mut matches, left_keys, right_keys, |key| {
        Some((key.columns.clone(), key.target.name.clone()))
    });
    let foreign_keys = differences(left_keys, right_keys, &matches, |_, a, b| {
        let has_names = !a.name.is_empty() && !b.name.is_empty();
        [
            (Property::Name, has_names && a.name != b.name),
            (
                Property::Columns,
                a.columns != b.columns || a.target_columns != b.target_columns,
            ),
            (Property::Target, target(a) != target(b)),
            (
                Property::OnUpdate,
                !is_same_word(&a.on_update, &b.on_update),
            ),
            (
                Property::OnDelete,
                !is_same_word(&a.on_delete, &b.on_delete),
            ),
        ]
        .to_vec()
    });

    TableComparison {
        columns,
        primary_key: (left.primary_key != right.primary_key)
            .then(|| (left.primary_key.clone(), right.primary_key.clone())),
        indexes,
        foreign_keys,
    }
}

/// Lists the differences in the order of the left table. The parts that only the
/// right table has follow.
fn differences<T: Clone>(
    left: &[T],
    right: &[T],
    matches: &[Option<usize>],
    compare: impl Fn(usize, &T, &T) -> Vec<(Property, bool)>,
) -> Vec<Difference<T>> {
    let pairs = left.iter().zip(matches).enumerate();
    let of_left = pairs.filter_map(|(index, (item, found))| {
        let Some(found) = *found else {
            return Some(Difference::OnlyLeft(item.clone()));
        };
        let properties: Vec<Property> = compare(index, item, &right[found])
            .into_iter()
            .filter_map(|(property, is_different)| is_different.then_some(property))
            .collect();
        (!properties.is_empty()).then(|| Difference::Changed {
            left: item.clone(),
            right: right[found].clone(),
            properties,
        })
    });
    let of_right = unmatched(matches, right.len())
        .into_iter()
        .map(|index| Difference::OnlyRight(right[index].clone()));
    of_left.chain(of_right).collect()
}

/// Returns the left positions of the columns that moved. The result is the
/// smallest set of columns whose move explains the order of the right table.
fn moved(matches: &[Option<usize>]) -> Vec<usize> {
    let pairs: Vec<(usize, usize)> = matches
        .iter()
        .enumerate()
        .filter_map(|(left, right)| Some((left, (*right)?)))
        .collect();
    // For each pair, the length of the longest list in the right order that ends
    // here, and the previous pair of this list.
    let mut lists: Vec<(usize, Option<usize>)> = Vec::with_capacity(pairs.len());
    for (index, (_, right)) in pairs.iter().enumerate() {
        let before = (0..index).filter(|&before| pairs[before].1 < *right);
        let best = before.max_by_key(|&before| (lists[before].0, std::cmp::Reverse(before)));
        lists.push((best.map_or(1, |best| lists[best].0 + 1), best));
    }
    let mut kept = vec![false; pairs.len()];
    let mut next = (0..pairs.len()).max_by_key(|&index| (lists[index].0, std::cmp::Reverse(index)));
    while let Some(index) = next {
        kept[index] = true;
        next = lists[index].1;
    }
    let moved = pairs.iter().zip(kept).filter(|(_, is_kept)| !is_kept);
    moved.map(|((left, _), _)| *left).collect()
}

/// Returns the table of a reference. The schema is `None` if it is the schema of
/// the table with the reference.
fn target(key: &ForeignKey) -> (Option<&str>, &str) {
    let TableName { schema, name } = &key.target;
    let has_other_schema = *schema != key.table.schema;
    (has_other_schema.then_some(schema), name)
}

fn is_same_word(left: &str, right: &str) -> bool {
    left.eq_ignore_ascii_case(right)
}
