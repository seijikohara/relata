//! The contents of DynamoDB and of Cassandra. Their fields and their sets have no order, so an
//! order that differs is not a change.

use std::collections::HashMap;

use yorozu_core::{Data, StoreKind, Typed};

use crate::ui::documents::columns::has_key_fields;

/// The types whose elements have no order. The elements of `Map` are pairs.
const SETS: [&str; 5] = ["StringSet", "NumberSet", "BinarySet", "Set", "Map"];

fn is_set(typed: &Typed) -> bool {
    SETS.contains(&typed.name.as_str())
}

/// Gives a content the order of another one, which the user saw. The contents of the other
/// databases stay as they are.
///
/// Every row of Cassandra has all columns, so a missing column becomes null.
pub fn align(kind: StoreKind, mut content: Data, model: &Data) -> Data {
    if !has_key_fields(kind) {
        return content;
    }
    if kind == StoreKind::Cassandra
        && let (Data::Object(fields), Data::Object(columns)) = (&mut content, model)
    {
        let missing = columns
            .iter()
            .filter(|(name, _)| yorozu_core::field(fields, name).is_none());
        let missing: Vec<_> = missing
            .map(|(name, _)| (name.clone(), Data::Null))
            .collect();
        fields.extend(missing);
    }
    arrange(&mut content, model);
    content
}

fn arrange(content: &mut Data, model: &Data) {
    match (content, model) {
        (Data::Object(fields), Data::Object(model)) => {
            let known = model.iter().enumerate();
            let known: HashMap<&str, (usize, &Data)> = known
                .map(|(position, (name, value))| (name.as_str(), (position, value)))
                .collect();
            // The new fields stay at the end, also a second field with the same name. The store
            // explains it.
            let position = |name: &str| known.get(name).map_or(usize::MAX, |known| known.0);
            fields.sort_by_key(|(name, _)| position(name));
            for (name, value) in fields {
                if let Some((_, model)) = known.get(name.as_str()) {
                    arrange(value, model);
                }
            }
        }
        (Data::Array(parts), Data::Array(model)) => {
            for (part, model) in parts.iter_mut().zip(model) {
                arrange(part, model);
            }
        }
        (Data::Typed(content), Data::Typed(model))
            if is_set(content) && sorted_type(content) == sorted_type(model) =>
        {
            *content = model.clone();
        }
        _ => {}
    }
}

/// Returns a content in one order, for a comparison. Numbers keep their digits.
pub fn sorted(value: &Data) -> Data {
    match value {
        Data::Object(fields) => {
            let fields = fields
                .iter()
                .map(|(name, value)| (name.clone(), sorted(value)));
            let mut fields: Vec<_> = fields.collect();
            fields.sort_by(|(one, _), (other, _)| one.cmp(other));
            Data::Object(fields)
        }
        Data::Array(parts) => Data::Array(parts.iter().map(sorted).collect()),
        Data::Typed(typed) => Data::Typed(sorted_type(typed)),
        value => value.clone(),
    }
}

fn sorted_type(typed: &Typed) -> Typed {
    let mut arguments: Vec<Data> = typed.arguments.iter().map(sorted).collect();
    if is_set(typed)
        && let [Data::Array(parts)] = arguments.as_mut_slice()
    {
        parts.sort_by_cached_key(Data::to_text);
        // A set contains an element only once.
        parts.dedup();
    }
    Typed {
        name: typed.name.clone(),
        arguments,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn data(text: &str) -> Data {
        Data::parse(text).unwrap()
    }

    #[test]
    fn a_content_gets_the_order_of_the_earlier_one() {
        let before =
            data(r#"{id: 1, a: {x: 1, y: 2}, b: [{p: 1, q: 2}], s: StringSet(["u", "v"])}"#);
        let after = data(
            r#"{new: 0, s: StringSet(["v", "u"]), b: [{q: 2, p: 1}], a: {y: 2, x: 1}, id: 1}"#,
        );
        let aligned = align(StoreKind::DynamoDb, after.clone(), &before);
        assert_eq!(
            aligned,
            data(
                r#"{id: 1, a: {x: 1, y: 2}, b: [{p: 1, q: 2}], s: StringSet(["u", "v"]), new: 0}"#
            )
        );
        // The order has a meaning in MongoDB.
        assert_eq!(align(StoreKind::MongoDb, after.clone(), &before), after);
        // A list has an order, and a set with another element is another value.
        for text in [
            r#"{id: 1, b: [2, 1]}"#,
            r#"{id: 1, s: StringSet(["v"])}"#,
            r#"{id: 1, id: 2}"#,
        ] {
            let after = data(text);
            assert_eq!(align(StoreKind::DynamoDb, after.clone(), &before), after);
        }
    }

    #[test]
    fn a_missing_column_is_null() {
        let before = data("{id: 1, a: 5, b: null}");
        let after = data("{b: 2, id: 1}");
        assert_eq!(
            align(StoreKind::Cassandra, after.clone(), &before),
            data("{id: 1, a: null, b: 2}")
        );
        // An item without an attribute differs from an item with the value NULL.
        assert_eq!(
            align(StoreKind::DynamoDb, after, &before),
            data("{id: 1, b: 2}")
        );
    }

    #[test]
    fn a_comparison_ignores_the_order() {
        let one = data(r#"{b: Set([2, 1, 1]), a: {d: Map([[2, "x"], [1, "y"]]), c: [2, 1]}}"#);
        let other = data(r#"{a: {c: [2, 1], d: Map([[1, "y"], [2, "x"]])}, b: Set([1, 2])}"#);
        assert_eq!(sorted(&one), sorted(&other));
        for (one, other) in [("[1, 2]", "[2, 1]"), ("1", "1.0"), ("{a: null}", "{}")] {
            assert_ne!(sorted(&data(one)), sorted(&data(other)));
        }
    }
}
