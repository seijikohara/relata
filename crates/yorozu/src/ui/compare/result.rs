//! Turns the differences into texts and rows for the screen.

use yorozu_core::{
    Column, ColumnDefinition, Coverage, Difference, ForeignKey, Index, Kind, Property, Row,
    RowComparison, Side, TableComparison, Value,
};

use super::Loaded;
use crate::{
    format,
    ui::grid::{GridColumn, GridRow, Mark},
};

/// The first column of the grid and of a file.
const DIFFERENCE: &str = "difference";
/// The text for a part that a table does not have.
const NOTHING: &str = "none";

/// The part of the differences that the grid shows.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Shown {
    #[default]
    All,
    OnlyLeft,
    OnlyRight,
    Changed,
}

/// A row that is not equal on both sides.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Different<'a> {
    Only(Side, usize),
    Changed(&'a yorozu_core::ChangedRow),
}

fn different(comparison: &RowComparison, shown: Shown) -> Vec<Different<'_>> {
    let is_visible = |part| shown == Shown::All || shown == part;
    let mut rows = Vec::new();
    if is_visible(Shown::Changed) {
        rows.extend(
            comparison
                .changed
                .iter()
                .map(|row| (row.left, Different::Changed(row))),
        );
    }
    if is_visible(Shown::OnlyLeft) {
        let only = comparison.only_left.iter();
        rows.extend(only.map(|&row| (row, Different::Only(Side::Left, row))));
    }
    // The rows of the left side keep their order.
    rows.sort_by_key(|(position, _)| *position);
    let mut rows: Vec<Different<'_>> = rows.into_iter().map(|(_, row)| row).collect();
    if is_visible(Shown::OnlyRight) {
        let only = comparison.only_right.iter();
        rows.extend(only.map(|&row| Different::Only(Side::Right, row)));
    }
    rows
}

fn label(row: Different<'_>, names: &[String; 2]) -> Value {
    Value::Text(match row {
        Different::Only(Side::Left, _) => format!("Only in {}", names[0]),
        Different::Only(Side::Right, _) => format!("Only in {}", names[1]),
        Different::Changed(_) => "Changed".to_owned(),
    })
}

/// Returns the columns of the grid.
pub fn grid_columns(comparison: &RowComparison, left: &Loaded) -> Vec<GridColumn> {
    let first = GridColumn {
        name: DIFFERENCE.into(),
        type_name: Default::default(),
        kind: Kind::Text,
        mark: None,
        sort: None,
    };
    let others = comparison.columns.iter().map(|pair| GridColumn {
        mark: pair.is_key.then_some(Mark::Key),
        ..GridColumn::of_result(&left.columns[pair.left])
    });
    std::iter::once(first).chain(others).collect()
}

/// Returns the different rows. A changed cell has the values of both sides.
pub fn grid_rows(
    comparison: &RowComparison,
    sides: &[Loaded; 2],
    names: &[String; 2],
    shown: Shown,
) -> Vec<GridRow> {
    let [left, right] = sides;
    different(comparison, shown)
        .into_iter()
        .map(|row| {
            let pairs = comparison.columns.iter();
            let of_left = |index: usize| {
                pairs
                    .clone()
                    .map(move |pair| left.rows[index][pair.left].clone())
            };
            let values: Vec<Value> = match row {
                Different::Only(Side::Left, index) => of_left(index).collect(),
                Different::Changed(row) => of_left(row.left).collect(),
                Different::Only(Side::Right, index) => pairs
                    .clone()
                    .map(|pair| right.rows[index][pair.right].clone())
                    .collect(),
            };
            let second = match row {
                Different::Changed(row) => row
                    .columns
                    .iter()
                    .map(|&column| {
                        let pair = &comparison.columns[column];
                        (column + 1, right.rows[row.right][pair.right].clone())
                    })
                    .collect(),
                Different::Only(..) => Vec::new(),
            };
            GridRow {
                second,
                ..GridRow::new(std::iter::once(label(row, names)).chain(values).collect())
            }
        })
        .collect()
}

/// Returns the different rows for a file. Every column except the key has one
/// column for each side.
pub fn file_rows(
    comparison: &RowComparison,
    sides: &[Loaded; 2],
    names: &[String; 2],
    shown: Shown,
) -> (Vec<Column>, Vec<Row>) {
    let [left, right] = sides;
    let mut columns = vec![Column {
        name: DIFFERENCE.to_owned(),
        type_name: String::new(),
        kind: Kind::Text,
    }];
    for pair in &comparison.columns {
        let (of_left, of_right) = (&left.columns[pair.left], &right.columns[pair.right]);
        if pair.is_key {
            columns.push(of_left.clone());
            continue;
        }
        for (column, name) in [of_left, of_right].into_iter().zip(names) {
            columns.push(Column {
                name: format!("{} ({name})", pair.name),
                ..column.clone()
            });
        }
    }
    let rows = different(comparison, shown).into_iter().map(|row| {
        let (of_left, of_right) = match row {
            Different::Only(Side::Left, index) => (Some(&left.rows[index]), None),
            Different::Only(Side::Right, index) => (None, Some(&right.rows[index])),
            Different::Changed(row) => (Some(&left.rows[row.left]), Some(&right.rows[row.right])),
        };
        let mut values = vec![label(row, names)];
        for pair in &comparison.columns {
            let first = of_left.map(|row| row[pair.left].clone());
            let second = of_right.map(|row| row[pair.right].clone());
            if pair.is_key {
                values.extend(first.or(second));
            } else {
                values.extend([first, second].map(|value| value.unwrap_or(Value::Null)));
            }
        }
        values
    });
    (columns, rows.collect())
}

/// Describes the result in one line.
pub fn summary(comparison: &RowComparison, names: &[String; 2]) -> String {
    let equal = match comparison.equal {
        1 => "1 row is equal.".to_owned(),
        count => format!("{} are equal.", format::count(count, "row")),
    };
    let parts = [
        (comparison.only_left.len(), format!("only in {}", names[0])),
        (comparison.only_right.len(), format!("only in {}", names[1])),
        (comparison.changed.len(), "changed".to_owned()),
    ];
    let total: usize = parts.iter().map(|(count, _)| count).sum();
    if total == 0 {
        return format!("No row differs. {equal}");
    }
    let parts: Vec<String> = parts
        .into_iter()
        .filter(|(count, _)| *count > 0)
        .map(|(count, text)| format!("{} {text}", format::digits(count)))
        .collect();
    let verb = if total == 1 { "differs" } else { "differ" };
    format!(
        "{} {verb}: {}. {equal}",
        format::count(total, "row"),
        parts.join(", ")
    )
}

/// Explains why a comparison did not see all rows.
pub fn coverage(comparison: &RowComparison, names: &[String; 2], limit: usize) -> Option<String> {
    let (cut, uncertain) = match comparison.coverage {
        Coverage::Complete => return None,
        Coverage::LeftIsCut => (names[0].clone(), format!("only in {}", names[1])),
        Coverage::RightIsCut => (names[1].clone(), format!("only in {}", names[0])),
        Coverage::BothAreCut => (
            format!("{} and of {}", names[0], names[1]),
            "only on one side".to_owned(),
        ),
    };
    Some(format!(
        "The comparison is not complete. Yorozu read only the first {} of {cut}, so a row that is \
         {uncertain} can exist on both sides.",
        format::count(limit, "row")
    ))
}

/// Lists the columns that the comparison of the rows ignores.
pub fn ignored_columns(
    comparison: &RowComparison,
    sides: &[Loaded; 2],
    names: &[String; 2],
) -> Option<String> {
    let texts: Vec<String> = [&comparison.left_columns, &comparison.right_columns]
        .into_iter()
        .zip(sides)
        .zip(names)
        .filter(|((positions, _), _)| !positions.is_empty())
        .map(|((positions, side), name)| {
            let columns: Vec<&str> = positions
                .iter()
                .map(|&position| side.columns[position].name.as_str())
                .collect();
            format!("{} (only in {name})", columns.join(", "))
        })
        .collect();
    (!texts.is_empty()).then(|| format!("Not compared: {}", texts.join("; ")))
}

/// A difference between the definitions of two tables.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StructureLine {
    /// The kind of the part, such as "Column".
    pub part: &'static str,
    pub name: String,
    /// The side that has the part. `None` stands for both sides.
    pub side: Option<Side>,
    /// The name of a property with both values.
    pub values: Vec<(&'static str, String, String)>,
}

impl StructureLine {
    /// Returns the kind and the name of the part. A primary key has no name.
    pub fn title(&self) -> String {
        format!("{} {}", self.part, self.name).trim_end().to_owned()
    }
}

/// Lists the differences between two definitions.
pub fn structure_lines(comparison: &TableComparison) -> Vec<StructureLine> {
    let mut lines = Vec::new();
    lines.extend(comparison.columns.iter().map(|difference| {
        line(
            "Column",
            difference,
            |column| column.name.clone(),
            column_value,
        )
    }));
    if let Some((left, right)) = &comparison.primary_key {
        lines.push(StructureLine {
            part: "Primary key",
            name: String::new(),
            side: None,
            values: vec![("columns", list(left), list(right))],
        });
    }
    lines.extend(
        comparison
            .indexes
            .iter()
            .map(|difference| line("Index", difference, |index| index.name.clone(), index_value)),
    );
    lines.extend(comparison.foreign_keys.iter().map(|difference| {
        line(
            "Foreign key",
            difference,
            |key| format!("{} → {}", list(&key.columns), key.target.name),
            key_value,
        )
    }));
    lines
}

fn line<T>(
    part: &'static str,
    difference: &Difference<T>,
    name: impl Fn(&T) -> String,
    value: impl Fn(&T, Property) -> String,
) -> StructureLine {
    let (item, side, values) = match difference {
        Difference::OnlyLeft(item) => (item, Some(Side::Left), Vec::new()),
        Difference::OnlyRight(item) => (item, Some(Side::Right), Vec::new()),
        Difference::Changed {
            left,
            right,
            properties,
        } => {
            let values = properties.iter().map(|&property| {
                let texts = (value(left, property), value(right, property));
                (property_name(property), texts.0, texts.1)
            });
            (left, None, values.collect())
        }
    };
    StructureLine {
        part,
        name: name(item),
        side,
        values,
    }
}

fn property_name(property: Property) -> &'static str {
    match property {
        Property::Name => "name",
        Property::Position => "position",
        Property::Type => "type",
        Property::Nullable => "accepts NULL",
        Property::Default => "default value",
        Property::Generated => "expression",
        Property::AutoIncrement => "automatic number",
        Property::Columns => "columns",
        Property::Unique => "unique",
        Property::Method => "method",
        Property::Condition => "condition",
        Property::Target => "target",
        Property::OnUpdate => "ON UPDATE",
        Property::OnDelete => "ON DELETE",
    }
}

fn list(names: &[String]) -> String {
    if names.is_empty() {
        NOTHING.to_owned()
    } else {
        names.join(", ")
    }
}

fn answer(is_true: bool) -> String {
    if is_true { "yes" } else { "no" }.to_owned()
}

fn optional(text: Option<&String>) -> String {
    text.cloned().unwrap_or_else(|| NOTHING.to_owned())
}

fn column_value(column: &ColumnDefinition, property: Property) -> String {
    match property {
        Property::Name => column.name.clone(),
        Property::Type => column.type_name.to_lowercase(),
        Property::Nullable => answer(column.is_nullable),
        Property::Default => optional(column.default.as_ref()),
        Property::Generated => optional(column.generated.as_ref()),
        Property::AutoIncrement => answer(column.is_auto_increment),
        // The order has no value of its own.
        _ => "other order".to_owned(),
    }
}

fn index_value(index: &Index, property: Property) -> String {
    match property {
        Property::Name => index.name.clone(),
        Property::Unique => answer(index.is_unique),
        Property::Method => index.method.clone(),
        Property::Condition => optional(index.condition.as_ref()),
        _ => list(&index.columns),
    }
}

fn key_value(key: &ForeignKey, property: Property) -> String {
    match property {
        Property::Name => key.name.clone(),
        Property::OnUpdate => key.on_update.clone(),
        Property::OnDelete => key.on_delete.clone(),
        _ => format!("{} ({})", key.target, list(&key.target_columns)),
    }
}

#[cfg(test)]
mod tests;
