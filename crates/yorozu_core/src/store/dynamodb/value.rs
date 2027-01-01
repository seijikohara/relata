//! Translates between the values of the API and [`Data`].
//!
//! The API describes each value with its type, for example `{"N": "42"}`.

use std::collections::BTreeSet;

use base64::{Engine as _, engine::general_purpose::STANDARD as BASE64};
use serde_json::{Map, Value, json};

use crate::{Data, Error, Fields, data::Typed};

pub(super) const BINARY: &str = "Binary";
pub(super) const STRING_SET: &str = "StringSet";
pub(super) const NUMBER_SET: &str = "NumberSet";
pub(super) const BINARY_SET: &str = "BinarySet";

/// The largest number of significant digits.
const MAX_DIGITS: usize = 38;
/// The exponents of the numbers that the server stores, for a number in the form `d.ddd`.
const EXPONENTS: std::ops::RangeInclusive<i64> = -130..=125;
/// The largest size of an item, in bytes.
const MAX_ITEM: usize = 400 * 1024;
/// The deepest level of a value in an item.
const MAX_DEPTH: usize = 32;
/// The bytes that a list or a map needs without its elements.
const PARTS_SIZE: usize = 3;
/// The bytes that a list or a map needs for each element, in addition to the element.
const PART_SIZE: usize = 1;

/// Reads an item of an answer. The names of the keys select the first attributes. The order of
/// the other ones in the answer has no meaning, so they get the order of their names.
pub(super) fn read_item(item: &Value, keys: &[String]) -> Result<Data, Error> {
    let item = item.as_object().ok_or_else(unknown)?;
    let mut fields = read_fields(item)?;
    let position = |name: &String| keys.iter().position(|key| key == name);
    fields.sort_by_key(|(name, _)| position(name).unwrap_or(keys.len()));
    Ok(Data::Object(fields))
}

/// Reads the attributes in the order of their names.
fn read_fields(map: &Map<String, Value>) -> Result<Fields, Error> {
    let mut fields = map
        .iter()
        .map(|(name, value)| Ok((name.clone(), read(value)?)))
        .collect::<Result<Fields, Error>>()?;
    fields.sort_by(|(first, _), (second, _)| first.cmp(second));
    Ok(fields)
}

/// Reads a value of the API.
fn read(value: &Value) -> Result<Data, Error> {
    let mut parts = value.as_object().ok_or_else(unknown)?.iter();
    let (Some((kind, content)), None) = (parts.next(), parts.next()) else {
        return Err(unknown());
    };
    let text = |content: &Value| content.as_str().map(str::to_owned).ok_or_else(unknown);
    let list = || content.as_array().ok_or_else(unknown);
    let set = |name: &str, create: fn(String) -> Data| {
        let parts = list()?.iter().map(|part| text(part).map(create));
        let parts = parts.collect::<Result<Vec<_>, _>>()?;
        Ok(Data::typed(name, [Data::Array(parts)]))
    };
    match kind.as_str() {
        "S" => text(content).map(Data::Text),
        "N" => text(content).map(Data::Number),
        "B" => Ok(Data::typed(BINARY, [Data::Text(text(content)?)])),
        "BOOL" => content.as_bool().map(Data::Bool).ok_or_else(unknown),
        "NULL" => Ok(Data::Null),
        "M" => read_fields(content.as_object().ok_or_else(unknown)?).map(Data::Object),
        "L" => list()?
            .iter()
            .map(read)
            .collect::<Result<_, _>>()
            .map(Data::Array),
        "SS" => set(STRING_SET, Data::Text),
        "NS" => set(NUMBER_SET, Data::Number),
        "BS" => set(BINARY_SET, Data::Text),
        _ => Err(unknown()),
    }
}

fn unknown() -> Error {
    Error::NotPossible("The answer of the server contains a value of an unknown type.".to_owned())
}

/// Checks that the server can store an item.
pub(super) fn check(item: &Data) -> Result<(), Error> {
    write_item(item)?;
    let size = item.fields().map_or(0, fields_size);
    if size > MAX_ITEM {
        return Err(Error::NotPossible(format!(
            "The item has more than {} KB, with the names of its attributes. DynamoDB cannot \
             store it. Store a large value in another place, and keep its address in the item.",
            MAX_ITEM / 1024
        )));
    }
    Ok(())
}

/// Writes the attributes of an item for the API.
pub(super) fn write_item(item: &Data) -> Result<Map<String, Value>, Error> {
    let Data::Object(fields) = item else {
        return Err(Error::NotPossible(
            "An item consists of attributes. Write it as { name: value }.".to_owned(),
        ));
    };
    write_fields(fields, 0).map_err(Error::NotPossible)
}

fn write_fields(fields: &Fields, depth: usize) -> Result<Map<String, Value>, String> {
    let mut map = Map::new();
    for (name, value) in fields {
        if name.is_empty() {
            return Err("The name of an attribute is empty.".to_owned());
        }
        if map.insert(name.clone(), write(value, depth)?).is_some() {
            return Err(format!("The attribute {name} occurs twice."));
        }
    }
    Ok(map)
}

/// Writes a value for the API, or explains why the server cannot store it.
fn write(data: &Data, depth: usize) -> Result<Value, String> {
    if depth > MAX_DEPTH {
        return Err(format!("An item can have only {MAX_DEPTH} levels."));
    }
    Ok(match data {
        Data::Null => json!({"NULL": true}),
        Data::Bool(value) => json!({ "BOOL": value }),
        Data::Number(number) => {
            significant(number)?;
            json!({ "N": number })
        }
        Data::Text(text) => json!({ "S": text }),
        Data::Array(parts) => {
            let parts = parts.iter().map(|part| write(part, depth + 1));
            json!({"L": parts.collect::<Result<Vec<_>, _>>()?})
        }
        Data::Object(fields) => json!({"M": write_fields(fields, depth + 1)?}),
        Data::Typed(typed) => write_typed(typed)?,
        Data::Node(_) | Data::Relationship(_) | Data::Path(_) => {
            return Err("DynamoDB has no parts of a graph.".to_owned());
        }
    })
}

fn write_typed(typed: &Typed) -> Result<Value, String> {
    let name = typed.name.as_str();
    let (kind, parts) = match (name, typed.arguments.as_slice()) {
        (BINARY, [Data::Text(text)]) => {
            bytes(text)?;
            return Ok(json!({ "B": text }));
        }
        (BINARY, _) => {
            return Err(format!(
                "Write {BINARY} with Base64, as {BINARY}(\"AAEC\")."
            ));
        }
        (STRING_SET, [Data::Array(parts)]) => ("SS", parts),
        (NUMBER_SET, [Data::Array(parts)]) => ("NS", parts),
        (BINARY_SET, [Data::Array(parts)]) => ("BS", parts),
        (STRING_SET | BINARY_SET, _) => {
            return Err(format!(
                "Write {name} with a list of texts, as {name}([\"a\"])."
            ));
        }
        (NUMBER_SET, _) => {
            return Err(format!(
                "Write {name} with a list of numbers, as {name}([1, 2])."
            ));
        }
        _ => {
            return Err(format!(
                "DynamoDB has no type {name}. Write the value as a text or as a number."
            ));
        }
    };
    if parts.is_empty() {
        return Err("DynamoDB has no empty set. Remove the attribute instead.".to_owned());
    }
    let mut known = BTreeSet::new();
    let mut texts = Vec::new();
    for part in parts {
        // Two forms of the same number are one element.
        let (text, meaning) = match (kind, part) {
            ("SS", Data::Text(text)) => (text, text.clone().into_bytes()),
            ("NS", Data::Number(number)) => (number, significant(number)?.into_bytes()),
            ("BS", Data::Text(text)) => (text, bytes(text)?),
            _ => {
                return Err(format!(
                    "{name} cannot contain {}, because all elements of a set have the same type.",
                    part.to_text()
                ));
            }
        };
        if !known.insert(meaning) {
            return Err(format!("The set contains {} twice.", part.to_text()));
        }
        texts.push(text);
    }
    Ok(json!({ kind: texts }))
}

fn bytes(text: &str) -> Result<Vec<u8>, String> {
    BASE64
        .decode(text)
        .map_err(|error| format!("The binary value is not valid Base64: {error}."))
}

/// Returns one form for all texts of the same number, such as `-15e-1` for `-1.50`. Returns the
/// reason if the server cannot store the number without a loss.
pub(super) fn significant(number: &str) -> Result<String, String> {
    let (sign, rest) = match number.strip_prefix('-') {
        Some(rest) => ("-", rest),
        None => ("", number),
    };
    let (mantissa, exponent) = rest.split_once(['e', 'E']).unwrap_or((rest, "0"));
    let (whole, fraction) = mantissa.split_once('.').unwrap_or((mantissa, ""));
    let digits = format!("{whole}{fraction}");
    let is_number = !whole.is_empty() && digits.bytes().all(|digit| digit.is_ascii_digit());
    if !is_number {
        return Err(format!("DynamoDB has no number {number}."));
    }
    let digits = digits.trim_start_matches('0');
    let significant = digits.trim_end_matches('0');
    if significant.is_empty() {
        return Ok("0".to_owned());
    }
    if significant.len() > MAX_DIGITS {
        return Err(format!(
            "The number {number} has more than {MAX_DIGITS} digits, so DynamoDB cannot store it. \
             Write it as a text."
        ));
    }
    let length = |text: &str| i64::try_from(text.len()).unwrap_or(i64::MAX);
    let first = exponent
        .parse::<i64>()
        .ok()
        .and_then(|exponent| exponent.checked_add(length(digits) - length(fraction) - 1))
        .filter(|first| EXPONENTS.contains(first))
        .ok_or_else(|| {
            format!("The number {number} is outside of the range that DynamoDB can store.")
        })?;
    let last = first + 1 - length(significant);
    Ok(format!("{sign}{significant}e{last}"))
}

/// Returns the size of a value in bytes, as the server counts it. The result is never too large:
/// the server does not document the exact size of a number, so the number counts as one byte.
pub(super) fn size(data: &Data) -> usize {
    match data {
        Data::Null | Data::Bool(_) | Data::Number(_) => 1,
        Data::Text(text) => text.len(),
        Data::Array(parts) => PARTS_SIZE + list_size(parts) + parts.len() * PART_SIZE,
        Data::Object(fields) => PARTS_SIZE + fields_size(fields) + fields.len() * PART_SIZE,
        Data::Typed(typed) => match (typed.name.as_str(), typed.arguments.as_slice()) {
            (BINARY, [Data::Text(text)]) => binary_size(text),
            (BINARY_SET, [Data::Array(parts)]) => {
                let sizes = parts.iter().filter_map(Data::as_text).map(binary_size);
                sizes.sum()
            }
            (_, [Data::Array(parts)]) => list_size(parts),
            (_, parts) => list_size(parts),
        },
        Data::Node(_) | Data::Relationship(_) | Data::Path(_) => 0,
    }
}

fn list_size(parts: &[Data]) -> usize {
    parts.iter().map(size).sum()
}

fn fields_size(fields: &Fields) -> usize {
    let sizes = fields.iter().map(|(name, value)| name.len() + size(value));
    sizes.sum()
}

/// Returns the number of the bytes that Base64 describes.
fn binary_size(text: &str) -> usize {
    text.trim_end_matches('=').len() * 3 / 4
}

#[cfg(test)]
mod tests {
    use super::*;

    fn written(text: &str) -> Result<Value, String> {
        let item = Data::parse(text).unwrap();
        let item = check(&item).and_then(|()| write_item(&item));
        item.map(Value::Object).map_err(|error| error.to_string())
    }

    #[test]
    fn every_type_returns_unchanged() {
        let text = r#"{"id": "注文 1", "bin": Binary("AAEC/w=="), "bins": BinarySet(["AA==", ""]),
            "empty": "", "flag": true, "list": [1, "a", [], {}],
            "map": {"a": {"b": null}, "z": false}, "n": 12345678901234567890123456789.123456789,
            "none": null, "ns": NumberSet([1, 2.5]), "small": 1E-130,
            "ss": StringSet(["a", "b"])}"#;
        let item = Data::parse(text).unwrap();
        let wire = Value::Object(write_item(&item).unwrap());
        assert_eq!(wire["n"]["N"], "12345678901234567890123456789.123456789");
        assert_eq!(wire["bin"], json!({"B": "AAEC/w=="}));
        assert_eq!(wire["ns"], json!({"NS": ["1", "2.5"]}));
        assert_eq!(wire["map"]["M"]["a"], json!({"M": {"b": {"NULL": true}}}));
        assert_eq!(read_item(&wire, &["id".to_owned()]).unwrap(), item);
    }

    #[test]
    fn the_keys_are_first() {
        let item = json!({"b": {"S": "1"}, "a": {"M": {"d": {"N": "1"}, "c": {"N": "2"}}},
            "z": {"S": "2"}, "y": {"S": "3"}});
        let item = read_item(&item, &["z".to_owned(), "b".to_owned()]).unwrap();
        assert_eq!(
            item.to_text(),
            r#"{"z": "2", "b": "1", "a": {"c": 2, "d": 1}, "y": "3"}"#
        );
    }

    #[test]
    fn an_unknown_value_is_an_error() {
        for value in [
            json!({"a": {"X": "1"}}),
            json!({"a": "1"}),
            json!({"a": {}}),
            json!({"a": {"S": "1", "N": "1"}}),
            json!({"a": {"N": 1}}),
            json!([]),
        ] {
            assert!(read_item(&value, &[]).is_err(), "{value}");
        }
    }

    #[test]
    fn a_value_that_the_server_cannot_store_has_a_reason() {
        for (text, part) in [
            ("{a: StringSet([])}", "no empty set"),
            ("{a: StringSet(['x', 'x'])}", "\"x\" twice"),
            ("{a: NumberSet([1.0, 10e-1])}", "10e-1 twice"),
            ("{a: BinarySet(['AA==', 'AA=='])}", "twice"),
            ("{a: NumberSet([1, '2'])}", "the same type"),
            ("{a: NumberSet(1)}", "list of numbers"),
            ("{a: StringSet('x')}", "list of texts"),
            ("{a: Binary('*')}", "Base64"),
            ("{a: Binary(1)}", "Base64"),
            ("{a: [NaN]}", "no number NaN"),
            ("{a: -Infinity}", "no number -Infinity"),
            ("{a: 1E126}", "range"),
            ("{a: 1E-131}", "range"),
            ("{a: 1E99999999999999999999}", "range"),
            ("{a: 123456789012345678901234567890123456789}", "38 digits"),
            (
                "{a: ObjectId('6774a1c0e5b2f3a4d5c6b7a8')}",
                "no type ObjectId",
            ),
            ("{a: 1, a: 2}", "a occurs twice"),
            ("{a: {b: 1, b: 2}}", "b occurs twice"),
            ("{'': 1}", "empty"),
            ("[1]", "attributes"),
        ] {
            let error = written(text).unwrap_err();
            assert!(error.contains(part), "{text}: {error}");
        }
    }

    #[test]
    fn the_limits_include_their_last_value() {
        for number in [
            "12345678901234567890123456789012345678",
            "0.00012345678901234567890123456789012345678",
            "100000000000000000000000000000000000000000000",
            "9.9999999999999999999999999999999999999E+125",
            "-1E-130",
            "0E999",
        ] {
            written(&format!("{{a: {number}}}")).unwrap();
        }
        // The name has one byte.
        let text = |size: usize| format!("{{a: '{}'}}", "x".repeat(size));
        written(&text(MAX_ITEM - 1)).unwrap();
        let error = written(&text(MAX_ITEM)).unwrap_err();
        assert!(error.contains("400 KB"), "{error}");
        let nested = |depth: usize| format!("{{a: {}{}}}", "[".repeat(depth), "]".repeat(depth));
        written(&nested(MAX_DEPTH)).unwrap();
        let error = written(&nested(MAX_DEPTH + 2)).unwrap_err();
        assert!(error.contains("32 levels"), "{error}");
    }

    #[test]
    fn a_number_has_one_form() {
        for (number, expected) in [
            ("1.50", "15e-1"),
            ("-0.0150", "-15e-3"),
            ("1500", "15e2"),
            ("1.5E3", "15e2"),
            ("-0.0", "0"),
            ("007", "7e0"),
        ] {
            assert_eq!(significant(number).as_deref(), Ok(expected), "{number}");
        }
    }
}
