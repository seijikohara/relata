//! Translates the values of the driver into values for the user.

use scylla::{
    cluster::metadata::{CollectionType, ColumnType, NativeType},
    value::{Counter, CqlDate, CqlDuration, CqlTime, CqlTimestamp, CqlValue},
};

use super::{number, time};
use crate::{Data, value::write_hex};

pub(super) const UUID: &str = "UUID";
pub(super) const TIMESTAMP: &str = "Timestamp";
pub(super) const DATE: &str = "Date";
pub(super) const TIME: &str = "Time";
pub(super) const DURATION: &str = "Duration";
pub(super) const INET: &str = "Inet";
pub(super) const BLOB: &str = "Blob";
pub(super) const SET: &str = "Set";
pub(super) const MAP: &str = "Map";
pub(super) const TUPLE: &str = "Tuple";
/// A value without bytes. Old programs store it, for example for the type `int`.
pub(super) const EMPTY: &str = "Empty";

/// The largest number that appears with decimal digits, in bytes. The time for the digits
/// grows with the square of the length.
const MAX_NUMBER: usize = 1 << 14;

/// Translates a value of a column. The type decides how an empty map looks.
pub(super) fn read(value: Option<CqlValue>, kind: &ColumnType<'_>) -> Data {
    match value {
        Some(value) => translate(value, kind),
        None => Data::Null,
    }
}

fn translate(value: CqlValue, kind: &ColumnType<'_>) -> Data {
    let typed = |name, text: String| Data::typed(name, [Data::Text(text)]);
    let bytes = |bytes: &[u8]| {
        let digits = write_hex(bytes).to_ascii_uppercase();
        typed(BLOB, format!("0x{digits}"))
    };
    match value {
        CqlValue::Ascii(text) | CqlValue::Text(text) => Data::Text(text),
        CqlValue::Boolean(value) => Data::Bool(value),
        CqlValue::TinyInt(number) => Data::integer(number),
        CqlValue::SmallInt(number) => Data::integer(number),
        CqlValue::Int(number) => Data::integer(number),
        CqlValue::BigInt(number) | CqlValue::Counter(Counter(number)) => Data::integer(number),
        CqlValue::Varint(number) => match number.as_signed_bytes_be_slice() {
            digits if digits.len() > MAX_NUMBER => bytes(digits),
            digits => Data::Number(number::integer(digits)),
        },
        CqlValue::Decimal(number) => match number.as_signed_be_bytes_slice_and_exponent() {
            (digits, _) if digits.len() > MAX_NUMBER => bytes(digits),
            (digits, scale) => Data::Number(number::decimal(digits, scale)),
        },
        CqlValue::Float(number) => Data::Number(number::float(number)),
        CqlValue::Double(number) => Data::Number(number::double(number)),
        CqlValue::Uuid(id) => typed(UUID, id.to_string()),
        CqlValue::Timeuuid(id) => typed(UUID, id.to_string()),
        CqlValue::Timestamp(CqlTimestamp(milliseconds)) => match time::timestamp(milliseconds) {
            Some(text) => typed(TIMESTAMP, text),
            None => Data::typed(TIMESTAMP, [Data::integer(milliseconds)]),
        },
        CqlValue::Date(CqlDate(stored)) => match time::date(time::days(stored)) {
            Some(text) => typed(DATE, text),
            None => Data::typed(DATE, [Data::integer(time::days(stored))]),
        },
        CqlValue::Time(CqlTime(nanoseconds)) => typed(TIME, time::time(nanoseconds)),
        CqlValue::Duration(CqlDuration {
            months,
            days,
            nanoseconds,
        }) => typed(DURATION, time::duration(months, days, nanoseconds)),
        CqlValue::Inet(address) => typed(INET, address.to_string()),
        CqlValue::Blob(content) => bytes(&content),
        CqlValue::List(parts) | CqlValue::Vector(parts) => Data::Array(list(parts, kind)),
        CqlValue::Set(parts) => Data::typed(SET, [Data::Array(list(parts, kind))]),
        CqlValue::Map(pairs) => map(pairs, kind),
        CqlValue::Tuple(parts) => {
            let kinds: &[ColumnType<'_>] = match kind {
                ColumnType::Tuple(kinds) => kinds,
                _ => &[],
            };
            let parts = parts.into_iter().zip(kinds);
            let parts = parts.map(|(part, kind)| read(part, kind)).collect();
            Data::typed(TUPLE, [Data::Array(parts)])
        }
        CqlValue::UserDefinedType { fields, .. } => {
            let kinds: &[_] = match kind {
                ColumnType::UserDefinedType { definition, .. } => &definition.field_types,
                _ => &[],
            };
            let fields = fields.into_iter().zip(kinds);
            let fields = fields.map(|((name, value), (_, kind))| (name, read(value, kind)));
            Data::Object(fields.collect())
        }
        // `Empty`, and the values of a later version of the driver.
        _ => Data::typed(EMPTY, []),
    }
}

fn list(parts: Vec<CqlValue>, kind: &ColumnType<'_>) -> Vec<Data> {
    let (ColumnType::Vector { typ: kind, .. }
    | ColumnType::Collection {
        typ: CollectionType::List(kind) | CollectionType::Set(kind),
        ..
    }) = kind
    else {
        return Vec::new();
    };
    let parts = parts.into_iter();
    parts.map(|part| translate(part, kind)).collect()
}

fn map(pairs: Vec<(CqlValue, CqlValue)>, kind: &ColumnType<'_>) -> Data {
    let ColumnType::Collection {
        typ: CollectionType::Map(key_kind, value_kind),
        ..
    } = kind
    else {
        return Data::Null;
    };
    let pairs = pairs
        .into_iter()
        .map(|(key, value)| (translate(key, key_kind), translate(value, value_kind)));
    if is_text(key_kind) {
        let fields = pairs.map(|(key, value)| (key.as_text().unwrap_or_default().into(), value));
        return Data::Object(fields.collect());
    }
    let pairs = pairs.map(|(key, value)| Data::Array(vec![key, value]));
    Data::typed(MAP, [Data::Array(pairs.collect())])
}

/// Returns whether the values of a type are texts. A map with such keys looks like an object.
pub(super) fn is_text(kind: &ColumnType<'_>) -> bool {
    matches!(
        kind,
        ColumnType::Native(NativeType::Ascii | NativeType::Text)
    )
}

/// Returns whether a value of a type has no content. The server stores the parts of some columns
/// separately, and then cannot distinguish such a value from a missing one.
pub(super) fn is_empty(value: &Data, kind: &ColumnType<'_>) -> bool {
    match value {
        Data::Array(parts) => parts.is_empty(),
        Data::Object(fields) => {
            let is_map = matches!(kind, ColumnType::Collection { .. });
            fields
                .iter()
                .all(|(_, value)| !is_map && *value == Data::Null)
        }
        Data::Typed(typed) if matches!(typed.name.as_str(), SET | MAP) => {
            matches!(typed.arguments.as_slice(), [Data::Array(parts)] if parts.is_empty())
        }
        _ => false,
    }
}
