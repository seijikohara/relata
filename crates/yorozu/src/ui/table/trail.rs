//! The tables that the user visited along the references.

use gpui_kit::{
    AnyElement, Context, InteractiveElement as _, IntoElement, ParentElement as _, Role,
    SharedString, StatefulInteractiveElement as _, Styled as _,
    component::{ActiveTheme as _, StyledExt as _, h_flex},
    div,
    prelude::FluentBuilder as _,
    px,
};
use yorozu_core::{Comparison, Condition, Filter, Row, TableName, TableStructure, Test, Value};

use super::TableTab;
use crate::{
    format,
    theme::{BODY, CAPTION},
    ui::grid::cell_text,
};

/// The height of the band above the rows.
const HEIGHT: f32 = 34.;
const DOT_SIZE: f32 = 9.;
/// The length of the line between two stations.
const LINE_WIDTH: f32 = 26.;

/// A table on the trail.
#[derive(Clone, Debug)]
pub struct Station {
    pub table: TableName,
    pub filter: Filter,
    /// The values that select the rows, such as `customer_id 42`.
    pub arrival: Option<SharedString>,
    /// The key of the row from which the user left.
    pub departure: Vec<(String, Value)>,
    /// The number of rows, and whether the table has more of them.
    pub rows: Option<(usize, bool)>,
}

/// A way from a row to other rows.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Link {
    pub target: TableName,
    /// The columns of the target and their values.
    pub values: Vec<(String, Value)>,
}

impl Station {
    /// Creates the first station of a trail.
    pub fn first(table: TableName) -> Self {
        Self {
            table,
            filter: Filter::default(),
            arrival: None,
            departure: Vec::new(),
            rows: None,
        }
    }

    /// Creates the station at the end of a link.
    pub fn at(link: &Link) -> Self {
        let conditions = link
            .values
            .iter()
            .map(|(column, value)| Condition {
                column: column.clone(),
                test: Test::Compare(Comparison::Equal, value.clone()),
            })
            .collect();
        Self {
            filter: Filter {
                conditions,
                sql: None,
            },
            arrival: Some(describe(&link.values)),
            ..Self::first(link.target.clone())
        }
    }

    /// Returns the text next to the name of the table.
    fn detail(&self) -> SharedString {
        let mut parts = Vec::new();
        match &self.arrival {
            Some(arrival) => {
                parts.push(arrival.to_string());
                if let Some((count, has_more)) = self.rows {
                    let suffix = if has_more { " or more" } else { "" };
                    parts.push(format!("{}{suffix}", format::count(count, "row")));
                }
            }
            None if !self.departure.is_empty() => {
                parts.push(describe(&self.departure).to_string());
            }
            None => {}
        }
        parts.join(", ").into()
    }
}

/// Writes values such as `order_id 1007, line 2`.
fn describe(values: &[(String, Value)]) -> SharedString {
    values
        .iter()
        .map(|(column, value)| format!("{column} {}", cell_text(value)))
        .collect::<Vec<_>>()
        .join(", ")
        .into()
}

/// Returns the way from a cell to the row that it refers to.
pub fn reference(structure: &TableStructure, row: &Row, column: usize) -> Option<Link> {
    let name = &structure.columns.get(column)?.name;
    // A column can belong to several keys. The shortest key is the most exact
    // one for the column.
    let key = structure
        .foreign_keys
        .iter()
        .filter(|key| key.columns.contains(name))
        .min_by_key(|key| key.columns.len())?;
    let values = key
        .columns
        .iter()
        .zip(&key.target_columns)
        .map(|(column, target)| Some((target.clone(), value(structure, row, column)?)))
        .collect::<Option<_>>()?;
    Some(Link {
        target: key.target.clone(),
        values,
    })
}

/// Returns the ways from a row to the rows that refer to it.
pub fn referrers(structure: &TableStructure, row: &Row) -> Vec<Link> {
    structure
        .referenced_by
        .iter()
        .filter_map(|key| {
            let values = key
                .columns
                .iter()
                .zip(&key.target_columns)
                .map(|(column, target)| Some((column.clone(), value(structure, row, target)?)))
                .collect::<Option<_>>()?;
            Some(Link {
                target: key.table.clone(),
                values,
            })
        })
        .collect()
}

/// Returns the values that identify a row.
pub fn key_of(structure: &TableStructure, row: &Row) -> Vec<(String, Value)> {
    structure
        .primary_key
        .iter()
        .filter_map(|column| Some((column.clone(), value(structure, row, column)?)))
        .collect()
}

/// Returns the value of a column. NULL refers to nothing.
fn value(structure: &TableStructure, row: &Row, column: &str) -> Option<Value> {
    let position = structure
        .columns
        .iter()
        .position(|definition| definition.name == column)?;
    row.get(position).filter(|value| !value.is_null()).cloned()
}

impl TableTab {
    /// Shows the trail. A table without a trail has no band.
    ///
    /// The `Breadcrumb` of GPUI Kit ends at the current page. The trail also shows the
    /// stations ahead, and the conditions of every station.
    pub(super) fn render_trail(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        if self.trail.len() < 2 {
            return None;
        }
        let (accent, border) = (cx.theme().primary, cx.theme().border);
        let line = accent.opacity(0.35);
        let stations: Vec<AnyElement> = (0..self.trail.len())
            .flat_map(|index| {
                let is_past = index <= self.current;
                let connector = (index > 0).then(|| {
                    div()
                        .flex_none()
                        .w(px(LINE_WIDTH))
                        .h(px(2.))
                        .bg(if is_past { accent } else { line })
                        .into_any_element()
                });
                [connector, Some(self.render_station(index, cx))]
            })
            .flatten()
            .collect();
        Some(
            h_flex()
                .id("trail")
                .flex_none()
                .h(px(HEIGHT))
                .w_full()
                .px_4()
                .overflow_x_scroll()
                .bg(accent.opacity(0.06))
                .border_b_1()
                .border_color(border)
                .role(Role::Navigation)
                .aria_label("Trail of references")
                .children(stations)
                .into_any_element(),
        )
    }

    fn render_station(&self, index: usize, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme();
        let station = &self.trail[index];
        let is_current = index == self.current;
        let is_ahead = index > self.current;
        let detail = station.detail();
        let color = if is_ahead {
            theme.primary.opacity(0.35)
        } else {
            theme.primary
        };
        h_flex()
            .id(("station", index))
            .flex_none()
            .h(px(26.))
            .gap_2()
            .px_1p5()
            .rounded(theme.radius)
            .role(Role::Link)
            .aria_label(SharedString::from(format!(
                "{}, {detail}",
                station.table.name
            )))
            .aria_selected(is_current)
            .child(
                div()
                    .flex_none()
                    .size(px(DOT_SIZE))
                    .rounded_full()
                    .border_2()
                    .border_color(color)
                    .when(is_current, |this| this.bg(color)),
            )
            .child(
                div()
                    .text_size(BODY)
                    .when(is_current, |this| this.font_semibold())
                    .when(is_ahead, |this| this.text_color(theme.muted_foreground))
                    .child(SharedString::from(station.table.name.clone())),
            )
            .when(!detail.is_empty(), |this| {
                this.child(
                    div()
                        .text_size(CAPTION)
                        .text_color(theme.muted_foreground)
                        .child(detail),
                )
            })
            .when(!is_current, |this| {
                this.cursor_pointer()
                    .hover(|style| style.bg(theme.primary.opacity(0.12)))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.go_to(index, window, cx);
                    }))
            })
            .into_any_element()
    }
}

/// Returns whether a column refers to another table.
pub fn is_reference(structure: &TableStructure, column: &str) -> bool {
    structure
        .foreign_keys
        .iter()
        .any(|key| key.columns.iter().any(|name| name == column))
}

#[cfg(test)]
mod tests {
    use yorozu_core::{ForeignKey, RelationKind};

    use super::*;

    fn name(name: &str) -> TableName {
        TableName {
            schema: "main".to_owned(),
            name: name.to_owned(),
        }
    }

    fn structure() -> TableStructure {
        let column = |name: &str| yorozu_core::ColumnDefinition {
            name: name.to_owned(),
            type_name: "integer".to_owned(),
            kind: yorozu_core::Kind::Integer,
            is_nullable: true,
            default: None,
            generated: None,
            is_auto_increment: false,
            comment: None,
        };
        let key =
            |table: &str, columns: &[&str], target: &str, target_columns: &[&str]| ForeignKey {
                name: String::new(),
                table: name(table),
                columns: columns.iter().map(|name| (*name).to_owned()).collect(),
                target: name(target),
                target_columns: target_columns
                    .iter()
                    .map(|name| (*name).to_owned())
                    .collect(),
                on_update: String::new(),
                on_delete: String::new(),
            };
        TableStructure {
            name: name("orders"),
            kind: RelationKind::Table,
            comment: None,
            columns: ["id", "shop", "customer_id"].map(column).to_vec(),
            primary_key: vec!["id".to_owned()],
            indexes: Vec::new(),
            foreign_keys: vec![
                key(
                    "orders",
                    &["shop", "customer_id"],
                    "members",
                    &["shop", "id"],
                ),
                key("orders", &["customer_id"], "customers", &["id"]),
            ],
            referenced_by: vec![key("items", &["order_id"], "orders", &["id"])],
            distant_references: Vec::new(),
            triggers: Vec::new(),
            has_conflict_rules: false,
        }
    }

    fn row(values: [Option<i128>; 3]) -> Row {
        values
            .map(|value| value.map_or(Value::Null, Value::Integer))
            .to_vec()
    }

    #[test]
    fn a_cell_leads_to_the_row_that_it_refers_to() {
        let row = row([Some(1007), Some(3), Some(42)]);
        let link = reference(&structure(), &row, 2).unwrap();
        assert_eq!(link.target, name("customers"));
        assert_eq!(link.values, [("id".to_owned(), Value::Integer(42))]);
        let link = reference(&structure(), &row, 1).unwrap();
        assert_eq!(link.target, name("members"));
        assert_eq!(link.values.len(), 2);
        assert_eq!(reference(&structure(), &row, 0), None);
    }

    #[test]
    fn null_leads_nowhere() {
        assert_eq!(
            reference(&structure(), &row([Some(1), Some(3), None]), 2),
            None
        );
        assert!(referrers(&structure(), &row([None, None, None])).is_empty());
    }

    #[test]
    fn a_station_describes_its_rows() {
        let row = row([Some(1007), Some(3), Some(42)]);
        let links = referrers(&structure(), &row);
        let mut station = Station::at(&links[0]);
        assert_eq!(station.detail(), "order_id 1007");
        station.rows = Some((5, false));
        assert_eq!(station.detail(), "order_id 1007, 5 rows");
        let mut first = Station::first(name("orders"));
        assert_eq!(first.detail(), "");
        first.departure = key_of(&structure(), &row);
        assert_eq!(first.detail(), "id 1007");
    }
}
