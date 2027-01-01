//! Writes the values of the user for statements. The type of the column decides the form.
//!
//! The functions check every value that stands without quotation marks, so no value can
//! change the meaning of a statement.

use std::net::IpAddr;

use scylla::cluster::metadata::{CollectionType, ColumnType, NativeType, UserDefinedType};

use super::{
    cql::{name, text},
    time,
    value::{BLOB, DATE, DURATION, EMPTY, INET, MAP, SET, TIME, TIMESTAMP, TUPLE, UUID, is_text},
};
use crate::{
    Data,
    data::field,
    value::{is_uuid, parse_hex, write_hex},
};

const WHOLE_NUMBER: &str = "a whole number that fits the type";

/// Writes a value for a column.
///
/// # Errors
///
/// Returns a sentence that explains the correct form if the value does not fit the type.
pub(super) fn write(data: &Data, kind: &ColumnType<'_>) -> Result<String, String> {
    if *data == Data::Null {
        return Ok("null".to_owned());
    }
    if let Some([]) = arguments(data, EMPTY)
        && let ColumnType::Native(kind) = kind
        && !matches!(
            kind,
            NativeType::Ascii | NativeType::Text | NativeType::Blob
        )
    {
        return Ok(format!("blobAs{kind}(0x)"));
    }
    match kind {
        ColumnType::Native(kind) => native(data, kind),
        ColumnType::Collection { typ, .. } => collection(data, typ),
        ColumnType::Vector { typ, dimensions } => {
            let Data::Array(parts) = data else {
                return Err("Write the numbers as [1.0, 2.0].".to_owned());
            };
            if parts.len() != usize::from(*dimensions) {
                return Err(format!("The list needs {dimensions} elements."));
            }
            Ok(format!("[{}]", list(parts, typ)?))
        }
        ColumnType::Tuple(kinds) => {
            let form = "Write the value as Tuple([1, \"a\"]).";
            let Some([Data::Array(parts)]) = arguments(data, TUPLE) else {
                return Err(form.to_owned());
            };
            if parts.len() != kinds.len() {
                return Err(format!("The tuple needs {} elements.", kinds.len()));
            }
            let parts = parts.iter().zip(kinds);
            let parts: Result<Vec<_>, _> = parts.map(|(part, kind)| write(part, kind)).collect();
            Ok(format!("({})", parts?.join(", ")))
        }
        ColumnType::UserDefinedType { definition, .. } => object(data, definition),
        kind => Err(format!("Yorozu cannot write the type {kind}.")),
    }
}

fn native(data: &Data, kind: &NativeType) -> Result<String, String> {
    use NativeType as Kind;
    let (result, form) = match kind {
        Kind::Ascii | Kind::Text => match data {
            Data::Text(value) if *kind == Kind::Ascii && !value.is_ascii() => {
                return Err("The type accepts only ASCII characters.".to_owned());
            }
            data => (data.as_text().map(text), "\"text\""),
        },
        Kind::Boolean => {
            let value = match data {
                Data::Bool(value) => Some(value.to_string()),
                _ => None,
            };
            (value, "true or false")
        }
        Kind::TinyInt => integer(data, i8::MIN, i8::MAX),
        Kind::SmallInt => integer(data, i16::MIN, i16::MAX),
        Kind::Int => integer(data, i32::MIN, i32::MAX),
        Kind::BigInt | Kind::Counter => integer(data, i64::MIN, i64::MAX),
        Kind::Varint => {
            let number = number(data).filter(|number| !number.contains(['.', 'e', 'E']));
            (number, WHOLE_NUMBER)
        }
        Kind::Decimal => (number(data), "a number, such as 1.50"),
        Kind::Float => floating(data, |text| text.parse().is_ok_and(f32::is_finite)),
        Kind::Double => floating(data, |text| text.parse().is_ok_and(f64::is_finite)),
        Kind::Uuid | Kind::Timeuuid => {
            let id = argument(data, UUID).filter(|id| is_uuid(id));
            // The character after the second sign is the version.
            let is_time = id.is_some_and(|id| id.as_bytes()[14] == b'1');
            if *kind == Kind::Timeuuid && id.is_some() && !is_time {
                return Err(
                    "The type accepts only a UUID with the version 1. Write TimeUUID() \
                            for the current time."
                        .to_owned(),
                );
            }
            (
                id.map(str::to_ascii_lowercase),
                "UUID(\"6774a1c0-0000-4000-8000-000000000000\")",
            )
        }
        Kind::Timestamp => {
            let milliseconds = match arguments(data, TIMESTAMP) {
                Some([Data::Text(text)]) => time::read_timestamp(text),
                Some([number]) => number.as_integer(),
                _ => None,
            };
            (
                milliseconds.map(time::timestamp_literal),
                "Timestamp(\"2027-01-01T09:00:00.000Z\")",
            )
        }
        Kind::Date => {
            let days = match arguments(data, DATE) {
                Some([Data::Text(text)]) => time::read_date(text),
                Some([number]) => number.as_integer(),
                _ => None,
            };
            let days = days.filter(|days| time::is_storable(*days));
            (days.map(time::date_literal), "Date(\"2027-01-01\")")
        }
        Kind::Time => {
            let time = argument(data, TIME).and_then(time::read_time);
            (time.map(|time| text(&time)), "Time(\"09:00:00.000000000\")")
        }
        Kind::Duration => {
            let duration = argument(data, DURATION).and_then(time::read_duration);
            (duration, "Duration(\"1y2mo3d4h5m6s\")")
        }
        Kind::Inet => {
            let address = argument(data, INET).and_then(|text| text.parse::<IpAddr>().ok());
            (
                address.map(|address| text(&address.to_string())),
                "Inet(\"192.0.2.1\")",
            )
        }
        Kind::Blob => {
            let digits = argument(data, BLOB).filter(|text| text.starts_with("0x"));
            let bytes = digits.and_then(parse_hex);
            (
                bytes.map(|bytes| format!("0x{}", write_hex(&bytes))),
                "Blob(\"0xCAFE\")",
            )
        }
        kind => return Err(format!("Yorozu cannot write the type {kind}.")),
    };
    result.ok_or_else(|| format!("Write the value as {form}."))
}

fn collection(data: &Data, kind: &CollectionType<'_>) -> Result<String, String> {
    match kind {
        CollectionType::List(kind) => match data {
            Data::Array(parts) => Ok(format!("[{}]", list(parts, kind)?)),
            _ => Err("Write the value as [1, 2].".to_owned()),
        },
        CollectionType::Set(kind) => match arguments(data, SET) {
            Some([Data::Array(parts)]) => Ok(format!("{{{}}}", list(parts, kind)?)),
            _ => Err("Write the value as Set([1, 2]).".to_owned()),
        },
        CollectionType::Map(key_kind, value_kind) => {
            let mut pairs = Vec::new();
            let mut add = |key: &Data, value: &Data| -> Result<(), String> {
                let key = element(key, key_kind)?;
                pairs.push(format!("{key}: {}", element(value, value_kind)?));
                Ok(())
            };
            match (data, arguments(data, MAP)) {
                (Data::Object(fields), _) if is_text(key_kind) => {
                    for (key, value) in fields {
                        add(&Data::text(key), value)?;
                    }
                }
                (_, Some([Data::Array(parts)])) if !is_text(key_kind) => {
                    for part in parts {
                        match part {
                            Data::Array(pair) if let [key, value] = pair.as_slice() => {
                                add(key, value)?;
                            }
                            _ => return Err("Write each pair as [key, value].".to_owned()),
                        }
                    }
                }
                _ if is_text(key_kind) => {
                    return Err("Write the value as {\"key\": 1}.".to_owned());
                }
                _ => return Err("Write the value as Map([[1, \"a\"], [2, \"b\"]]).".to_owned()),
            }
            Ok(format!("{{{}}}", pairs.join(", ")))
        }
        _ => Err("Yorozu cannot write the type.".to_owned()),
    }
}

fn object(data: &Data, definition: &UserDefinedType<'_>) -> Result<String, String> {
    let Data::Object(fields) = data else {
        return Err("Write the value as {\"field\": 1}.".to_owned());
    };
    let kinds = &definition.field_types;
    if let Some((unknown, _)) = fields
        .iter()
        .find(|(name, _)| !kinds.iter().any(|(known, _)| known == name))
    {
        return Err(format!(
            "The type {} has no field {unknown}.",
            definition.name
        ));
    }
    let parts: Result<Vec<String>, String> = kinds
        .iter()
        .map(|(field_name, kind)| {
            let value = field(fields, field_name).unwrap_or(&Data::Null);
            let value = write(value, kind).map_err(|error| format!("{field_name}: {error}"))?;
            Ok(format!("{}: {value}", name(field_name)))
        })
        .collect();
    Ok(format!("{{{}}}", parts?.join(", ")))
}

/// Writes the elements of a collection.
fn list(parts: &[Data], kind: &ColumnType<'_>) -> Result<String, String> {
    let parts: Result<Vec<_>, _> = parts.iter().map(|part| element(part, kind)).collect();
    Ok(parts?.join(", "))
}

/// Writes an element of a collection.
fn element(data: &Data, kind: &ColumnType<'_>) -> Result<String, String> {
    match data {
        Data::Null => Err("A collection cannot contain null.".to_owned()),
        data => write(data, kind),
    }
}

/// Returns the parts of a value with a type that JSON does not have.
fn arguments<'a>(data: &'a Data, name: &str) -> Option<&'a [Data]> {
    match data {
        Data::Typed(typed) if typed.name == name => Some(&typed.arguments),
        _ => None,
    }
}

/// Returns the only text of a value with a type that JSON does not have.
fn argument<'a>(data: &'a Data, name: &str) -> Option<&'a str> {
    match arguments(data, name)? {
        [Data::Text(text)] => Some(text),
        _ => None,
    }
}

/// Returns a number with digits. The caller can have created the value without the parser.
fn number(data: &Data) -> Option<String> {
    let Data::Number(text) = data else {
        return None;
    };
    let digits = text.strip_prefix('-').unwrap_or(text);
    let (mantissa, exponent) = digits.split_once(['e', 'E']).unwrap_or((digits, "0"));
    let (whole, fraction) = mantissa.split_once('.').unwrap_or((mantissa, "0"));
    let exponent = exponent.strip_prefix(['-', '+']).unwrap_or(exponent);
    let is_number = |text: &str| !text.is_empty() && text.bytes().all(|b| b.is_ascii_digit());
    let is_valid = [whole, fraction, exponent].into_iter().all(is_number);
    is_valid.then(|| text.clone())
}

/// Returns an integer in the limits of a type, and the form for the explanation.
fn integer<T: Into<i64>>(data: &Data, min: T, max: T) -> (Option<String>, &'static str) {
    let limits = min.into()..=max.into();
    let number = data.as_integer().filter(|number| limits.contains(number));
    (number.map(|number| number.to_string()), WHOLE_NUMBER)
}

/// Returns a floating-point number, and the form for the explanation.
fn floating(data: &Data, is_finite: impl Fn(&str) -> bool) -> (Option<String>, &'static str) {
    let number = match data {
        Data::Number(text) if matches!(text.as_str(), "Infinity" | "-Infinity" | "NaN") => {
            Some(text.clone())
        }
        data => number(data).filter(|text| is_finite(text)),
    };
    (number, "a number that fits the type")
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::*;

    fn native(kind: NativeType) -> ColumnType<'static> {
        ColumnType::Native(kind)
    }

    fn collection(typ: CollectionType<'static>) -> ColumnType<'static> {
        ColumnType::Collection { frozen: true, typ }
    }

    fn address() -> ColumnType<'static> {
        ColumnType::UserDefinedType {
            frozen: true,
            definition: Arc::new(UserDefinedType {
                name: "address".into(),
                keyspace: "shop".into(),
                field_types: vec![
                    ("street".into(), native(NativeType::Text)),
                    ("No".into(), native(NativeType::Int)),
                ],
            }),
        }
    }

    fn written(text: &str, kind: &ColumnType<'_>) -> Result<String, String> {
        write(&Data::parse(text).unwrap(), kind)
    }

    #[test]
    fn the_type_of_the_column_decides_the_form() {
        use NativeType as Kind;
        for (kind, text, expected) in [
            (Kind::Text, r#""it's; -- 日本語""#, "'it''s; -- 日本語'"),
            (Kind::Ascii, r#""a""#, "'a'"),
            (Kind::Boolean, "true", "true"),
            (Kind::TinyInt, "-128", "-128"),
            (Kind::BigInt, "9223372036854775807", "9223372036854775807"),
            (
                Kind::Varint,
                "123456789012345678901234567890",
                "123456789012345678901234567890",
            ),
            (Kind::Decimal, "1.50", "1.50"),
            (Kind::Double, "1e300", "1e300"),
            (Kind::Float, "0.1", "0.1"),
            (
                Kind::Uuid,
                r#"UUID("6774A1C0-0000-4000-8000-000000000000")"#,
                "6774a1c0-0000-4000-8000-000000000000",
            ),
            (
                Kind::Timestamp,
                r#"Timestamp("2027-01-01T09:00:00+09:00")"#,
                "'2027-01-01T00:00:00.000Z'",
            ),
            (
                Kind::Timestamp,
                "Timestamp(9223372036854775807)",
                "9223372036854775807",
            ),
            (Kind::Date, r#"Date("2027-01-01")"#, "'2027-01-01'"),
            (Kind::Date, "Date(-2147483648)", "0"),
            (Kind::Time, r#"Time("09:30")"#, "'09:30:00.000000000'"),
            (Kind::Duration, r#"Duration("1y2mo")"#, "1y2mo"),
            (Kind::Inet, r#"Inet("2001:DB8::1")"#, "'2001:db8::1'"),
            (Kind::Blob, r#"Blob("0xCAFE")"#, "0xcafe"),
            (Kind::Blob, r#"Blob("0x")"#, "0x"),
            (Kind::Int, "Empty()", "blobAsint(0x)"),
            (Kind::Int, "null", "null"),
        ] {
            let text = written(text, &native(kind)).unwrap();
            assert!(
                text.eq_ignore_ascii_case(expected),
                "{text} is not {expected}"
            );
        }
        let special = Data::Number("-Infinity".to_owned());
        assert_eq!(write(&special, &native(Kind::Double)).unwrap(), "-Infinity");
    }

    #[test]
    fn a_wrong_value_has_an_explanation() {
        use NativeType as Kind;
        for (kind, text, part) in [
            (Kind::Text, "1", "\"text\""),
            (Kind::Ascii, r#""日本語""#, "ASCII"),
            (Kind::Text, "Empty()", "\"text\""),
            (Kind::Boolean, "1", "true or false"),
            (Kind::TinyInt, "128", "whole number"),
            (Kind::Int, "1.0", "whole number"),
            (Kind::Varint, "1e3", "whole number"),
            (Kind::Float, "1e300", "fits the type"),
            (
                Kind::Uuid,
                r#""6774a1c0-0000-4000-8000-000000000000""#,
                "UUID(",
            ),
            (Kind::Uuid, r#"UUID("1; DROP TABLE a")"#, "UUID("),
            (
                Kind::Timeuuid,
                r#"UUID("6774a1c0-0000-4000-8000-000000000000")"#,
                "version 1",
            ),
            (Kind::Timestamp, r#""2027-01-01""#, "Timestamp("),
            (Kind::Date, "Date(9999999999)", "Date("),
            (Kind::Time, r#"Time("25:00:00")"#, "Time("),
            (Kind::Duration, r#"Duration("1h; x")"#, "Duration("),
            (Kind::Inet, r#"Inet("localhost")"#, "Inet("),
            (Kind::Blob, r#"Blob("CAFE")"#, "Blob("),
            (Kind::Blob, r#"Blob("0xG0")"#, "Blob("),
        ] {
            let reason = written(text, &native(kind)).unwrap_err();
            assert!(reason.contains(part), "{reason}");
        }
        // Only the parser guarantees the characters of a number.
        for text in ["1; DROP TABLE a", "", "-", "1.", ".5", "0x1", "1e", "--1"] {
            let number = Data::Number(text.to_owned());
            for kind in [Kind::Int, Kind::Varint, Kind::Decimal, Kind::Double] {
                assert!(write(&number, &native(kind)).is_err(), "{text}");
            }
        }
    }

    #[test]
    fn a_collection_contains_values_of_its_type() {
        let int = || Box::new(native(NativeType::Int));
        let text = || Box::new(native(NativeType::Text));
        let vector = ColumnType::Vector {
            typ: Box::new(native(NativeType::Float)),
            dimensions: 2,
        };
        let tuple = ColumnType::Tuple(vec![*int(), *text()]);
        for (kind, text, expected) in [
            (collection(CollectionType::List(int())), "[1, 2]", "[1, 2]"),
            (
                collection(CollectionType::Set(text())),
                r#"Set(["a", "b'"])"#,
                "{'a', 'b'''}",
            ),
            (
                collection(CollectionType::Map(text(), int())),
                r#"{"a'": 1}"#,
                "{'a''': 1}",
            ),
            (
                collection(CollectionType::Map(int(), text())),
                r#"Map([[1, "a"]])"#,
                "{1: 'a'}",
            ),
            (vector.clone(), "[1.5, 2.0]", "[1.5, 2.0]"),
            (tuple.clone(), "Tuple([1, null])", "(1, null)"),
            (address(), r#"{"No": 1}"#, "{street: null, \"No\": 1}"),
        ] {
            assert_eq!(written(text, &kind).unwrap(), expected);
        }
        for (kind, text, part) in [
            (collection(CollectionType::List(int())), "[1, null]", "null"),
            (collection(CollectionType::Set(int())), "[1]", "Set("),
            (
                collection(CollectionType::Map(text(), int())),
                "Map([])",
                "{\"key\"",
            ),
            (collection(CollectionType::Map(int(), text())), "{}", "Map("),
            (
                collection(CollectionType::Map(int(), text())),
                "Map([1])",
                "pair",
            ),
            (vector, "[1.0]", "2 elements"),
            (tuple, "Tuple([1])", "2 elements"),
            (address(), r#"{"zip": 1}"#, "no field zip"),
            (address(), r#"{"No": "x"}"#, "No: "),
        ] {
            let reason = written(text, &kind).unwrap_err();
            assert!(reason.contains(part), "{reason}");
        }
    }
}
