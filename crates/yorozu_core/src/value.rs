//! The values and the columns of a result.

use std::fmt::{self, Write as _};

use crate::array;

/// The values of one row, in the order of the columns.
pub type Row = Vec<Value>;

/// A value that keeps its type and its precision.
///
/// The [`Display`](fmt::Display) implementation returns the text for the
/// screen. [`Engine::literal`](crate::Engine::literal) returns the text for a
/// statement.
#[derive(Clone, Debug)]
pub enum Value {
    /// The missing value.
    Null,
    /// A truth value.
    Bool(bool),
    /// An integer. The range covers `BIGINT UNSIGNED`.
    Integer(i128),
    /// A decimal number with all digits that the server sent.
    Decimal(String),
    /// A floating-point number with single precision.
    Float(f32),
    /// A floating-point number with double precision.
    Double(f64),
    /// A text.
    Text(String),
    /// Bytes, such as an image.
    Bytes(Vec<u8>),
    /// A date, a time, or both, as the server writes them. An example is
    /// `2026-12-31 08:15:00.123456+09`.
    DateTime(String),
    /// A JSON document as the server writes it.
    Json(String),
    /// A UUID in lower case with hyphens.
    Uuid(String),
    /// The elements of an array.
    Array(Vec<Value>),
}

/// Compares floating-point numbers by their bits, so a value always equals
/// itself. The number NaN does not equal itself otherwise.
impl PartialEq for Value {
    fn eq(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Null, Self::Null) => true,
            (Self::Bool(this), Self::Bool(other)) => this == other,
            (Self::Integer(this), Self::Integer(other)) => this == other,
            (Self::Float(this), Self::Float(other)) => this.to_bits() == other.to_bits(),
            (Self::Double(this), Self::Double(other)) => this.to_bits() == other.to_bits(),
            (Self::Bytes(this), Self::Bytes(other)) => this == other,
            (Self::Array(this), Self::Array(other)) => this == other,
            (Self::Decimal(this), Self::Decimal(other))
            | (Self::Text(this), Self::Text(other))
            | (Self::DateTime(this), Self::DateTime(other))
            | (Self::Json(this), Self::Json(other))
            | (Self::Uuid(this), Self::Uuid(other)) => this == other,
            _ => false,
        }
    }
}

impl Eq for Value {}

impl Value {
    /// Returns whether the value is missing.
    pub fn is_null(&self) -> bool {
        matches!(self, Self::Null)
    }

    /// Reads the text of a server as a value of the given kind. Returns `None`
    /// if the text is not valid for the kind.
    ///
    /// The server wrote the text, so this function accepts every date, every
    /// JSON document, and every text of a type without a kind of its own.
    pub(crate) fn decode(kind: Kind, text: &str) -> Option<Self> {
        let owned = || text.to_owned();
        Some(match kind {
            Kind::Bool => Self::Bool(match text.to_ascii_lowercase().as_str() {
                "t" | "true" | "1" => true,
                "f" | "false" | "0" => false,
                _ => return None,
            }),
            Kind::Integer => Self::Integer(text.parse().ok()?),
            Kind::Decimal => is_decimal(text).then(|| Self::Decimal(owned()))?,
            Kind::Float => Self::Float(text.parse().ok()?),
            Kind::Double => Self::Double(text.parse().ok()?),
            Kind::Bytes => Self::Bytes(parse_hex(text)?),
            Kind::DateTime => Self::DateTime(owned()),
            Kind::Json => Self::Json(owned()),
            Kind::Uuid => is_uuid(text).then(|| Self::Uuid(text.to_ascii_lowercase()))?,
            Kind::Text | Kind::Array | Kind::Other => Self::Text(owned()),
        })
    }
}

/// Writes the text for the screen. Bytes appear as `0x` and hexadecimal digits.
impl fmt::Display for Value {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Null => formatter.write_str("NULL"),
            Self::Bool(value) => write!(formatter, "{value}"),
            Self::Integer(value) => write!(formatter, "{value}"),
            Self::Float(value) => formatter.write_str(&write_number(format!("{value:?}"))),
            Self::Double(value) => formatter.write_str(&write_number(format!("{value:?}"))),
            Self::Decimal(text)
            | Self::Text(text)
            | Self::DateTime(text)
            | Self::Json(text)
            | Self::Uuid(text) => formatter.write_str(text),
            Self::Bytes(bytes) => {
                formatter.write_str("0x")?;
                bytes
                    .iter()
                    .try_for_each(|byte| write!(formatter, "{byte:02x}"))
            }
            Self::Array(elements) => formatter.write_str(&array::write(elements)),
        }
    }
}

/// The group of a type. It selects the alignment, the editor, and the checks of
/// a value.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Kind {
    /// See [`Value::Bool`].
    Bool,
    /// See [`Value::Integer`].
    Integer,
    /// See [`Value::Decimal`].
    Decimal,
    /// See [`Value::Float`].
    Float,
    /// See [`Value::Double`].
    Double,
    /// See [`Value::Text`].
    Text,
    /// See [`Value::Bytes`].
    Bytes,
    /// See [`Value::DateTime`].
    DateTime,
    /// See [`Value::Json`].
    Json,
    /// See [`Value::Uuid`].
    Uuid,
    /// See [`Value::Array`].
    Array,
    /// Another type, such as an interval, a range, or an address. The values
    /// are [`Value::Text`].
    Other,
}

/// A column of a result.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Column {
    /// The name or the alias in the statement.
    pub name: String,
    /// The type as the server names it.
    pub type_name: String,
    /// The group of the type. SQLite can return values of other kinds, because
    /// it stores a type for each value.
    pub kind: Kind,
}

/// Changes the shortest exact form of Rust into the form of the databases.
fn write_number(number: String) -> String {
    match number.as_str() {
        "inf" => "Infinity".to_owned(),
        "-inf" => "-Infinity".to_owned(),
        number => number.strip_suffix(".0").unwrap_or(number).to_owned(),
    }
}

/// Returns whether the text is a decimal number, such as `-1.50`, `1e3`, or the
/// special values of PostgreSQL.
fn is_decimal(text: &str) -> bool {
    let is_special = ["nan", "infinity", "-infinity"]
        .iter()
        .any(|special| text.eq_ignore_ascii_case(special));
    // The parser of the standard library also accepts `inf`.
    is_special
        || (text.parse::<f64>().is_ok() && text.contains(|digit: char| digit.is_ascii_digit()))
}

/// Returns whether a text has the form of a UUID.
pub(crate) fn is_uuid(text: &str) -> bool {
    let groups: Vec<&str> = text.split('-').collect();
    let lengths: Vec<usize> = groups.iter().map(|group| group.len()).collect();
    lengths == [8, 4, 4, 4, 12]
        && groups
            .iter()
            .all(|group| group.bytes().all(|byte| byte.is_ascii_hexdigit()))
}

/// Reads bytes such as `0x01ff` or `\x01ff`.
pub(crate) fn parse_hex(text: &str) -> Option<Vec<u8>> {
    let digits = text
        .strip_prefix("0x")
        .or_else(|| text.strip_prefix("\\x"))
        .unwrap_or(text);
    if digits.len() % 2 != 0 || !digits.is_ascii() {
        return None;
    }
    let digit = |byte: u8| char::from(byte).to_digit(16);
    digits
        .as_bytes()
        .as_chunks::<2>()
        .0
        .iter()
        .map(|[high, low]| u8::try_from(digit(*high)? * 16 + digit(*low)?).ok())
        .collect()
}

/// Writes bytes as hexadecimal digits without a prefix.
pub(crate) fn write_hex(bytes: &[u8]) -> String {
    let mut text = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        // Writing to a string cannot fail.
        let _ = write!(text, "{byte:02x}");
    }
    text
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_text_keeps_the_precision() {
        assert_eq!(
            Value::Integer(u64::MAX.into()).to_string(),
            "18446744073709551615"
        );
        assert_eq!(Value::Decimal("1.10".to_owned()).to_string(), "1.10");
        assert_eq!(Value::Float(0.1).to_string(), "0.1");
        assert_eq!(Value::Double(0.1 + 0.2).to_string(), "0.30000000000000004");
        assert_eq!(Value::Double(1e300).to_string(), "1e300");
        assert_eq!(Value::Double(-5.0).to_string(), "-5");
        assert_eq!(Value::Float(f32::NEG_INFINITY).to_string(), "-Infinity");
        assert_eq!(Value::Bytes(vec![0, 255]).to_string(), "0x00ff");
        assert_eq!(Value::Null.to_string(), "NULL");
    }

    #[test]
    fn not_a_number_equals_itself() {
        assert_eq!(Value::Double(f64::NAN), Value::Double(f64::NAN));
        assert_ne!(Value::Double(0.0), Value::Double(-0.0));
        assert_ne!(Value::Integer(1), Value::Text("1".to_owned()));
        assert_ne!(Value::Null, Value::Text(String::new()));
    }

    #[test]
    fn reads_a_text_of_each_kind() {
        let parse = Value::decode;
        assert_eq!(parse(Kind::Bool, "t"), Some(Value::Bool(true)));
        assert_eq!(parse(Kind::Bool, "yes"), None);
        assert_eq!(
            parse(Kind::Integer, "-9223372036854775808"),
            Some(Value::Integer(i64::MIN.into()))
        );
        assert_eq!(parse(Kind::Integer, "1.5"), None);
        assert_eq!(parse(Kind::Integer, ""), None);
        assert_eq!(
            parse(Kind::Decimal, "NaN"),
            Some(Value::Decimal("NaN".to_owned()))
        );
        assert_eq!(parse(Kind::Decimal, "inf"), None);
        assert_eq!(parse(Kind::Decimal, "1,5"), None);
        assert_eq!(
            parse(Kind::Double, "Infinity"),
            Some(Value::Double(f64::INFINITY))
        );
        assert_eq!(
            parse(Kind::Bytes, "0x00fF"),
            Some(Value::Bytes(vec![0, 255]))
        );
        assert_eq!(parse(Kind::Bytes, "0x0"), None);
        assert_eq!(parse(Kind::Bytes, "0xあ"), None);
        assert_eq!(parse(Kind::Bytes, "+1"), None);
        assert_eq!(
            parse(Kind::Uuid, "6F9619FF-8B86-D011-B42D-00C04FC964FF"),
            Some(Value::Uuid(
                "6f9619ff-8b86-d011-b42d-00c04fc964ff".to_owned()
            ))
        );
        assert_eq!(parse(Kind::Uuid, "6f9619ff"), None);
    }
}
