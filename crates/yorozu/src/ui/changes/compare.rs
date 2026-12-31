//! The differences between two values, part by part.

use std::collections::HashMap;

use yorozu_core::{Data, Fields};

use super::FieldChange;
use crate::ui::data_tree::{
    path::{self, Step},
    preview::{labels, preview, shorten_pair},
};

/// The name of a difference that concerns the complete value.
const VALUE: &str = "Value";
const LABELS: &str = "Labels";
const ORDER: &str = "Order of the fields";

/// Returns the parts of a value that differ in another value. A part that only one of the
/// values has appears once, without its own parts.
pub fn differences(before: &Data, after: &Data) -> Vec<FieldChange> {
    let mut list = Vec::new();
    compare(&mut Vec::new(), before, after, &mut list);
    list
}

/// Returns short texts for two different values.
fn texts(before: &Data, after: &Data) -> (String, String) {
    let (old, new) = (preview(before), preview(after));
    if old == new {
        shorten_pair(&before.to_text(), &after.to_text())
    } else {
        (old, new)
    }
}

fn name(path: &[Step]) -> String {
    if path.is_empty() {
        VALUE.to_owned()
    } else {
        path::text(path)
    }
}

/// Names a property of a part that is not a part itself.
fn aspect(path: &[Step], aspect: &str) -> String {
    if path.is_empty() {
        aspect.to_owned()
    } else {
        format!("{aspect} of {}", path::text(path))
    }
}

fn compare(path: &mut Vec<Step>, before: &Data, after: &Data, list: &mut Vec<FieldChange>) {
    if before == after {
        return;
    }
    match (before, after) {
        (Data::Array(old), Data::Array(new)) => compare_lists(path, old, new, list),
        (Data::Node(old), Data::Node(new)) => {
            if old.labels != new.labels {
                let (old, new) = (labels(&old.labels), labels(&new.labels));
                list.push(FieldChange::new(aspect(path, LABELS), old, new));
            }
            compare_fields(path, &old.properties, &new.properties, list);
        }
        (Data::Object(old), Data::Object(new)) => compare_fields(path, old, new, list),
        (Data::Relationship(old), Data::Relationship(new)) => {
            compare_fields(path, &old.properties, &new.properties, list);
        }
        _ => {
            let (old, new) = texts(before, after);
            list.push(FieldChange::new(name(path), old, new));
        }
    }
}

/// Returns the values by their names, because a document can have thousands of fields.
fn by_name(fields: &Fields) -> HashMap<&str, &Data> {
    let fields = fields.iter();
    fields.map(|(name, value)| (name.as_str(), value)).collect()
}

fn compare_fields(
    path: &mut Vec<Step>,
    before: &Fields,
    after: &Fields,
    list: &mut Vec<FieldChange>,
) {
    if before == after {
        return;
    }
    let (old, new) = (by_name(before), by_name(after));
    for (field, value) in before {
        path.push(Step::Field(field.clone()));
        match new.get(field.as_str()) {
            Some(new) => compare(path, value, new, list),
            None => list.push(FieldChange::removed(name(path), preview(value))),
        }
        path.pop();
    }
    for (field, value) in after {
        if !old.contains_key(field.as_str()) {
            path.push(Step::Field(field.clone()));
            list.push(FieldChange::added(name(path), preview(value)));
            path.pop();
        }
    }
    // Only the fields of both documents have an order that can change.
    let order = |fields: &Fields, other: &HashMap<&str, &Data>| {
        let names = fields.iter().map(|(name, _)| name.as_str());
        let names: Vec<&str> = names.filter(|name| other.contains_key(name)).collect();
        names.join(", ")
    };
    let (old, new) = (order(before, &new), order(after, &old));
    if old != new {
        list.push(text_change(aspect(path, ORDER), &old, &new));
    }
}

/// Compares two lists. The equal elements at the start and at the end do not count, so an
/// element in the middle that is new does not change the following ones.
fn compare_lists(path: &mut Vec<Step>, old: &[Data], new: &[Data], list: &mut Vec<FieldChange>) {
    let start = old.iter().zip(new).take_while(|(a, b)| a == b).count();
    let (old, new) = (&old[start..], &new[start..]);
    let pairs = old.iter().rev().zip(new.iter().rev());
    let end = pairs.take_while(|(a, b)| a == b).count();
    let (old, new) = (&old[..old.len() - end], &new[..new.len() - end]);
    for index in 0..old.len().max(new.len()) {
        path.push(Step::Element(start + index));
        match (old.get(index), new.get(index)) {
            (Some(old), Some(new)) => compare(path, old, new, list),
            (Some(old), None) => list.push(FieldChange::removed(name(path), preview(old))),
            (None, Some(new)) => list.push(FieldChange::added(name(path), preview(new))),
            (None, None) => {}
        }
        path.pop();
    }
}

/// Returns the difference between two texts.
pub fn text_change(name: impl Into<String>, before: &str, after: &str) -> FieldChange {
    let (before, after) = shorten_pair(before, after);
    FieldChange::new(name, before, after)
}

#[cfg(test)]
mod tests {
    use yorozu_core::Node;

    use super::*;

    /// Writes the differences, such as `a: 1 > 2`.
    fn write(before: &Data, after: &Data) -> Vec<String> {
        differences(before, after)
            .into_iter()
            .map(|change| {
                let text = |value: Option<String>| value.unwrap_or_else(|| "-".to_owned());
                format!(
                    "{}: {} > {}",
                    change.name,
                    text(change.before),
                    text(change.after)
                )
            })
            .collect()
    }

    fn parse(before: &str, after: &str) -> Vec<String> {
        write(&Data::parse(before).unwrap(), &Data::parse(after).unwrap())
    }

    #[test]
    fn only_the_different_parts_appear() {
        let before = "{a: 1, b: {c: [1, {d: 2}], e: 'x'}, f: 3}";
        let after = "{a: 1, b: {c: [1, {d: 5}], e: 'x', g: null}, h: {i: 1}}";
        assert_eq!(
            parse(before, after),
            [
                "b.c[1].d: 2 > 5",
                "b.g: - > null",
                "f: 3 > -",
                r#"h: - > {"i": 1}"#
            ]
        );
        assert!(parse(before, before).is_empty());
        // The type of a number counts.
        assert_eq!(parse("{a: 1}", "{a: 1.0}"), ["a: 1 > 1.0"]);
        assert_eq!(parse("1", "[]"), ["Value: 1 > []"]);
    }

    #[test]
    fn an_element_in_the_middle_does_not_change_the_others() {
        assert_eq!(parse("{a: [1, 2, 3]}", "{a: [1, 3]}"), ["a[1]: 2 > -"]);
        assert_eq!(parse("[1, 2]", "[0, 1, 2]"), ["[0]: - > 0"]);
        assert_eq!(parse("[1, 1]", "[1, 1, 1]"), ["[2]: - > 1"]);
        assert_eq!(parse("[1, 2, 9]", "[3, 9]"), ["[0]: 1 > 3", "[1]: 2 > -"]);
    }

    #[test]
    fn the_order_and_the_labels_are_differences() {
        assert_eq!(
            parse("{a: {b: 1, c: 2}}", "{a: {c: 2, b: 1}}"),
            ["Order of the fields of a: b, c > c, b"]
        );
        // A field that is only in one of the documents has no order.
        assert_eq!(
            parse("{a: 1, b: 2, c: 3}", "{d: 4, b: 2, a: 1}"),
            ["c: 3 > -", "d: - > 4", "Order of the fields: a, b > b, a"]
        );
        let node = |labels: &[&str], stock: i64| {
            Data::Node(Box::new(Node {
                id: "4:a:1".to_owned(),
                labels: labels.iter().map(|label| (*label).to_owned()).collect(),
                properties: vec![("stock".to_owned(), Data::integer(stock))],
            }))
        };
        assert_eq!(
            write(&node(&["A"], 1), &node(&["A", "B"], 2)),
            ["Labels: :A > :A:B", "stock: 1 > 2"]
        );
    }

    #[test]
    fn long_values_show_their_difference() {
        let start = "x".repeat(500);
        let lines = write(
            &Data::text(format!("{start}1")),
            &Data::text(format!("{start}2")),
        );
        assert!(lines[0].ends_with("2\""), "{}", lines[0]);
        assert!(lines[0].contains("1\" > "), "{}", lines[0]);
    }
}
