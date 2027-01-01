//! Writes documents as strict JSON, which every other program reads.

use jiff::Timestamp;
use yorozu_core::{Data, Fields, StoreKind, Typed};

use super::columns::has_key_fields;
use crate::format;

/// Writes a value in one line.
///
/// The special types of MongoDB have the names of its Extended JSON, such as
/// `{"$oid": "…"}`, so the tools of MongoDB read them again. JSON has no form for the special
/// types of Neo4j, so they become texts. The sets of DynamoDB and the sets, the maps, and the
/// tuples of Cassandra become lists, and their other types become texts.
pub fn write(value: &Data, kind: StoreKind) -> String {
    let mut text = String::new();
    write_value(&mut text, value, kind);
    text
}

/// Returns a content of MongoDB for [`write`] that has the canonical form of Extended JSON. Each
/// number then has the name of its type.
pub fn canonical(value: &Data) -> Data {
    let named = |name: &str, value: Data| Data::Object(vec![(name.to_owned(), value)]);
    let list = |parts: &[Data]| parts.iter().map(canonical).collect::<Vec<_>>();
    match value {
        Data::Number(number) => named(number_type(number), Data::text(number)),
        Data::Array(parts) => Data::Array(list(parts)),
        Data::Object(fields) => {
            let fields = fields.iter();
            Data::Object(
                fields
                    .map(|(name, value)| (name.clone(), canonical(value)))
                    .collect(),
            )
        }
        Data::Typed(typed) => match (typed.name.as_str(), typed.arguments.as_slice()) {
            ("NumberLong", [number]) => named("$numberLong", number.clone()),
            ("ISODate", [Data::Text(date)]) => match date.parse::<Timestamp>() {
                Ok(date) => {
                    let milliseconds = Data::text(date.as_millisecond().to_string());
                    named("$date", named("$numberLong", milliseconds))
                }
                // The library knows only the years with four digits.
                Err(_) => value.clone(),
            },
            // The other types have no number, or their form is the same.
            ("Code" | "DBRef" | "DBPointer", parts) => Data::typed(&typed.name, list(parts)),
            _ => value.clone(),
        },
        value => value.clone(),
    }
}

/// Returns the name of the type that MongoDB stores for a number of the console.
fn number_type(number: &str) -> &'static str {
    // An integer has no negative zero. NaN and Infinity have letters.
    let is_integer = number != "-0" && number.parse::<i128>().is_ok();
    if !is_integer {
        "$numberDouble"
    } else if number.parse::<i32>().is_ok() {
        "$numberInt"
    } else {
        "$numberLong"
    }
}

/// Returns the fields of a document for a file. A node and a relationship get fields for the
/// parts that are not properties.
pub fn exported(value: &Data) -> Data {
    let text = |name: &str, text: &str| (name.to_owned(), Data::text(text));
    let properties = |fields: &Fields| ("properties".to_owned(), Data::Object(fields.clone()));
    match value {
        Data::Node(node) => {
            let labels = node.labels.iter().map(Data::text).collect();
            Data::Object(vec![
                text("elementId", &node.id),
                ("labels".to_owned(), Data::Array(labels)),
                properties(&node.properties),
            ])
        }
        Data::Relationship(relationship) => Data::Object(vec![
            text("elementId", &relationship.id),
            text("type", &relationship.kind),
            text("from", &relationship.start),
            text("to", &relationship.end),
            properties(&relationship.properties),
        ]),
        value => value.clone(),
    }
}

fn write_text(text: &mut String, value: &str) {
    text.push_str(&serde_json::Value::from(value).to_string());
}

fn write_value(text: &mut String, value: &Data, kind: StoreKind) {
    match value {
        Data::Null | Data::Bool(_) => text.push_str(&value.to_text()),
        Data::Number(number) => write_number(text, number, kind),
        Data::Text(value) => write_text(text, value),
        Data::Array(parts) | Data::Path(parts) => write_list(text, parts, kind),
        Data::Object(fields) => write_fields(text, fields, kind),
        Data::Typed(typed) => match extended(typed) {
            Some(value) if kind == StoreKind::MongoDb => write_value(text, &value, kind),
            _ => match typed.arguments.as_slice() {
                [Data::Text(content)] => write_text(text, content),
                [Data::Array(parts)] if has_key_fields(kind) => write_list(text, parts, kind),
                _ => write_text(text, &value.to_text()),
            },
        },
        Data::Node(_) | Data::Relationship(_) => write_value(text, &exported(value), kind),
    }
}

fn write_number(text: &mut String, number: &str, kind: StoreKind) {
    match kind {
        _ if format::is_json_number(number) => text.push_str(number),
        StoreKind::MongoDb => {
            let number = ("$numberDouble".to_owned(), Data::text(number));
            write_fields(text, &vec![number], kind);
        }
        _ => write_text(text, number),
    }
}

fn write_list(text: &mut String, parts: &[Data], kind: StoreKind) {
    text.push('[');
    for (index, part) in parts.iter().enumerate() {
        if index > 0 {
            text.push_str(", ");
        }
        write_value(text, part, kind);
    }
    text.push(']');
}

fn write_fields(text: &mut String, fields: &Fields, kind: StoreKind) {
    text.push('{');
    for (index, (name, value)) in fields.iter().enumerate() {
        if index > 0 {
            text.push_str(", ");
        }
        write_text(text, name);
        text.push_str(": ");
        write_value(text, value, kind);
    }
    text.push('}');
}

/// Returns the Extended JSON of a type of MongoDB, in its relaxed form.
fn extended(typed: &Typed) -> Option<Data> {
    let object = |fields: Vec<(&str, Data)>| {
        let fields = fields.into_iter();
        Data::Object(
            fields
                .map(|(name, value)| (name.to_owned(), value))
                .collect(),
        )
    };
    Some(match (typed.name.as_str(), typed.arguments.as_slice()) {
        ("NumberLong", [Data::Text(number)]) => Data::Number(number.clone()),
        ("ObjectId", [id]) => object(vec![("$oid", id.clone())]),
        ("ISODate", [date]) => object(vec![("$date", date.clone())]),
        ("NumberDecimal", [number]) => object(vec![("$numberDecimal", number.clone())]),
        ("UUID", [id]) => object(vec![("$uuid", id.clone())]),
        ("Symbol", [symbol]) => object(vec![("$symbol", symbol.clone())]),
        ("Code", [code]) => object(vec![("$code", code.clone())]),
        ("Code", [code, scope]) => object(vec![("$code", code.clone()), ("$scope", scope.clone())]),
        ("RegExp", [pattern, options]) => {
            let parts = object(vec![
                ("pattern", pattern.clone()),
                ("options", options.clone()),
            ]);
            object(vec![("$regularExpression", parts)])
        }
        ("Timestamp", [time, increment]) => {
            let parts = object(vec![("t", time.clone()), ("i", increment.clone())]);
            object(vec![("$timestamp", parts)])
        }
        ("BinData", [subtype, content]) => {
            let subtype = format!("{:02x}", subtype.as_integer()?);
            let parts = object(vec![
                ("base64", content.clone()),
                ("subType", Data::text(subtype)),
            ]);
            object(vec![("$binary", parts)])
        }
        ("Undefined", []) => object(vec![("$undefined", Data::Bool(true))]),
        ("MinKey", []) => object(vec![("$minKey", Data::integer(1))]),
        ("MaxKey", []) => object(vec![("$maxKey", Data::integer(1))]),
        ("DBRef", [collection, id]) => {
            object(vec![("$ref", collection.clone()), ("$id", id.clone())])
        }
        ("DBRef", [collection, id, database]) => object(vec![
            ("$ref", collection.clone()),
            ("$id", id.clone()),
            ("$db", database.clone()),
        ]),
        ("DBPointer", [collection, id]) => {
            let parts = object(vec![("$ref", collection.clone()), ("$id", id.clone())]);
            object(vec![("$dbPointer", parts)])
        }
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use yorozu_core::Node;

    use super::*;

    #[test]
    fn mongodb_types_have_their_extended_json() {
        let cases = [
            (r#"ObjectId("67")"#, r#"{"$oid": "67"}"#),
            (r#"NumberLong("9007199254740993")"#, "9007199254740993"),
            (
                r#"BinData(128, "AA==")"#,
                r#"{"$binary": {"base64": "AA==", "subType": "80"}}"#,
            ),
            ("NaN", r#"{"$numberDouble": "NaN"}"#),
            ("[1.50, null, true]", "[1.50, null, true]"),
            ("MinKey()", r#"{"$minKey": 1}"#),
            (r#"Unknown(1, "a")"#, r#""Unknown(1, \"a\")""#),
        ];
        for (text, json) in cases {
            let written = write(&Data::parse(text).unwrap(), StoreKind::MongoDb);
            assert_eq!(written, json);
            serde_json::from_str::<serde_json::Value>(&written).unwrap();
        }
    }

    #[test]
    fn the_canonical_form_keeps_the_types() {
        let cases = [
            ("5", r#"{"$numberInt": "5"}"#),
            ("2147483648", r#"{"$numberLong": "2147483648"}"#),
            (r#"NumberLong("5")"#, r#"{"$numberLong": "5"}"#),
            ("5.0", r#"{"$numberDouble": "5.0"}"#),
            ("-0", r#"{"$numberDouble": "-0"}"#),
            ("1e21", r#"{"$numberDouble": "1e21"}"#),
            ("NaN", r#"{"$numberDouble": "NaN"}"#),
            (r#"NumberDecimal("1.50")"#, r#"{"$numberDecimal": "1.50"}"#),
            (
                r#"ISODate("2026-12-31T09:30:00.123Z")"#,
                r#"{"$date": {"$numberLong": "1798709400123"}}"#,
            ),
            (
                r#"ISODate("1969-12-31T23:59:59.999Z")"#,
                r#"{"$date": {"$numberLong": "-1"}}"#,
            ),
            ("Timestamp(7, 1)", r#"{"$timestamp": {"t": 7, "i": 1}}"#),
            ("MinKey()", r#"{"$minKey": 1}"#),
            (
                r#"DBRef("a", 1)"#,
                r#"{"$ref": "a", "$id": {"$numberInt": "1"}}"#,
            ),
            (
                r#"{a: [1, {b: null}]}"#,
                r#"{"a": [{"$numberInt": "1"}, {"b": null}]}"#,
            ),
        ];
        for (text, json) in cases {
            let value = canonical(&Data::parse(text).unwrap());
            assert_eq!(write(&value, StoreKind::MongoDb), json);
        }
    }

    #[test]
    fn a_set_is_a_list() {
        let cases = [
            (
                StoreKind::DynamoDb,
                r#"{a: StringSet(["x"]), b: [NumberSet([1, 2.50])], c: Binary("AA=="), d: null}"#,
                r#"{"a": ["x"], "b": [[1, 2.50]], "c": "AA==", "d": null}"#,
            ),
            (
                StoreKind::Cassandra,
                r#"{a: Set([UUID("67")]), b: Map([[1, Date("2027-01-01")]]), c: Tuple([1, null])}"#,
                r#"{"a": ["67"], "b": [[1, "2027-01-01"]], "c": [1, null]}"#,
            ),
            (StoreKind::Cassandra, "{a: NaN}", r#"{"a": "NaN"}"#),
        ];
        for (kind, text, json) in cases {
            assert_eq!(write(&Data::parse(text).unwrap(), kind), json);
        }
    }

    #[test]
    fn neo4j_types_are_texts() {
        let node = Data::Node(Box::new(Node {
            id: "4:a:1".to_owned(),
            labels: vec!["Customer".to_owned()],
            properties: vec![
                (
                    "since".to_owned(),
                    Data::typed("date", [Data::text("2026-01-02")]),
                ),
                ("score".to_owned(), Data::Number("NaN".to_owned())),
            ],
        }));
        assert_eq!(
            write(&node, StoreKind::Neo4j),
            r#"{"elementId": "4:a:1", "labels": ["Customer"], "properties": {"since": "2026-01-02", "score": "NaN"}}"#
        );
    }
}
