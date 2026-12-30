//! Finds out whether two values of different databases have the same meaning.

use jiff::{civil::DateTime, tz::Offset};

use crate::{Column, Kind, Value, value::write_hex};

/// How to read a text of a pair of columns. A text has the meaning of the other
/// column, because some databases store such a value as a text.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Meaning {
    Text,
    Time,
    Json,
    Uuid,
}

impl Meaning {
    pub fn of(left: &Column, right: &Column) -> Self {
        let has = |kind| left.kind == kind || right.kind == kind;
        if has(Kind::DateTime) {
            Self::Time
        } else if has(Kind::Json) {
            Self::Json
        } else if has(Kind::Uuid) {
            Self::Uuid
        } else {
            Self::Text
        }
    }

    pub fn is_same(self, left: &Value, right: &Value) -> bool {
        left == right || self.write(left) == self.write(right)
    }

    /// Returns a text that is equal for all values with the same meaning. The
    /// first character separates the groups of types.
    pub fn write(self, value: &Value) -> String {
        match value {
            Value::Null => "-".to_owned(),
            Value::Bool(value) => format!("#{}", number(if *value { "1" } else { "0" })),
            Value::Integer(_) | Value::Decimal(_) | Value::Float(_) | Value::Double(_) => {
                format!("#{}", number(&value.to_string()))
            }
            Value::Bytes(bytes) => format!("x{}", write_hex(bytes)),
            Value::Array(elements) => {
                let elements: Vec<String> = elements.iter().map(|item| self.write(item)).collect();
                format!("[{elements:?}")
            }
            Value::Text(text) => self.write_text(text),
            Value::DateTime(text) => Self::Time.write_text(text),
            Value::Json(text) => Self::Json.write_text(text),
            Value::Uuid(text) => Self::Uuid.write_text(text),
        }
    }

    fn write_text(self, text: &str) -> String {
        let meaning = match self {
            Self::Text => None,
            Self::Time => time(text).map(|time| format!("@{time}")),
            Self::Json => serde_json::from_str(text)
                .ok()
                .map(|document| format!("{{{}", json(&document))),
            Self::Uuid => Some(format!("u{}", text.to_ascii_lowercase())),
        };
        meaning.unwrap_or_else(|| format!("'{text}"))
    }
}

/// Writes a number with its significant digits and an exponent. The numbers
/// `1.0`, `1.00`, and `1e0` become the same text.
fn number(text: &str) -> String {
    let (sign, rest) = match text.strip_prefix('-') {
        Some(rest) => ("-", rest),
        None => ("", text.strip_prefix('+').unwrap_or(text)),
    };
    let (digits, exponent) = rest.split_once(['e', 'E']).unwrap_or((rest, "0"));
    let (whole, fraction) = digits.split_once('.').unwrap_or((digits, ""));
    let is_number = [whole, fraction]
        .iter()
        .all(|part| part.bytes().all(|byte| byte.is_ascii_digit()));
    let (true, Ok(exponent)) = (is_number, exponent.parse::<i128>()) else {
        // The special values NaN and Infinity.
        return text.to_ascii_lowercase();
    };
    let digits = format!("{whole}{fraction}");
    let significant = digits.trim_start_matches('0').trim_end_matches('0');
    if significant.is_empty() {
        return "0".to_owned();
    }
    let zeros = digits.len() - digits.trim_end_matches('0').len();
    let exponent = exponent - fraction.len() as i128 + zeros as i128;
    format!("{sign}{significant}e{exponent}")
}

/// Writes a date or a time without the parts that are 0. A time with an offset
/// becomes the same time in UTC.
fn time(text: &str) -> Option<String> {
    let bytes = text.as_bytes();
    let has_date = bytes.get(4) == Some(&b'-') && bytes.get(7) == Some(&b'-');
    if !has_date {
        // A time of the day, or a duration.
        let is_time = text.contains(':') && !text.contains(|c: char| c.is_ascii_alphabetic());
        return is_time.then(|| short(text));
    }
    let (day, clock) = text.split_once([' ', 'T']).unwrap_or((text, ""));
    let start = clock.find(['+', '-', 'Z', ' ']).unwrap_or(clock.len());
    let (clock, offset) = clock.split_at(start);
    let offset = offset.trim_start();
    if offset.is_empty() {
        return Some(join(day, clock));
    }
    let local = format!("{day}T{clock}").parse::<DateTime>().ok()?;
    let utc = read_offset(offset)?.to_timestamp(local).ok()?;
    let utc = Offset::UTC.to_datetime(utc).to_string();
    let (day, clock) = utc.split_once('T')?;
    // A time without an offset has another meaning.
    Some(format!("{}Z", join(day, clock)))
}

/// Joins a day with a time. A day has the same meaning as its first moment.
fn join(day: &str, clock: &str) -> String {
    match short(clock).as_str() {
        "" | "00:00" => day.to_owned(),
        clock => format!("{day} {clock}"),
    }
}

/// Removes the zeros at the end of the fraction, and then the seconds if they
/// are 0.
fn short(clock: &str) -> String {
    let clock = match clock.split_once('.') {
        Some((_, fraction)) if !fraction.bytes().all(|byte| byte.is_ascii_digit()) => clock,
        Some(_) => clock.trim_end_matches('0').trim_end_matches('.'),
        None => clock,
    };
    let has_seconds = clock.matches(':').count() == 2;
    match clock.strip_suffix(":00") {
        Some(short) if has_seconds => short.to_owned(),
        _ => clock.to_owned(),
    }
}

/// Reads an offset such as `+09`, `+09:00`, `-0330`, or `Z`.
fn read_offset(text: &str) -> Option<Offset> {
    if text == "Z" {
        return Some(Offset::UTC);
    }
    let sign = if text.starts_with('-') { -1 } else { 1 };
    let digits: String = text.chars().filter(char::is_ascii_digit).collect();
    let part = |range: std::ops::Range<usize>| match digits.get(range) {
        Some(part) => part.parse::<i32>().ok(),
        None => Some(0),
    };
    let seconds = part(0..2)? * 3600 + part(2..4)? * 60 + part(4..6)?;
    Offset::from_seconds(sign * seconds).ok()
}

/// Writes a document with sorted keys. The databases do not keep their order.
fn json(document: &serde_json::Value) -> String {
    match document {
        serde_json::Value::Number(value) => number(&value.to_string()),
        serde_json::Value::Array(items) => {
            let items: Vec<String> = items.iter().map(json).collect();
            format!("[{}]", items.join(","))
        }
        serde_json::Value::Object(items) => {
            let mut items: Vec<String> = items
                .iter()
                .map(|(key, item)| format!("{key:?}:{}", json(item)))
                .collect();
            items.sort_unstable();
            format!("{{{}}}", items.join(","))
        }
        other => other.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn decimal(text: &str) -> Value {
        Value::Decimal(text.to_owned())
    }

    fn time(text: &str) -> Value {
        Value::DateTime(text.to_owned())
    }

    fn text(text: &str) -> Value {
        Value::Text(text.to_owned())
    }

    #[test]
    fn numbers_compare_by_their_value() {
        let same = |left, right| Meaning::Text.is_same(&left, &right);
        assert!(same(decimal("1.0"), decimal("1.00")));
        assert!(same(decimal("100"), Value::Integer(100)));
        assert!(same(decimal("-0.0"), Value::Integer(0)));
        assert!(same(Value::Double(0.1), decimal("0.10")));
        assert!(same(
            Value::Double(1e300),
            decimal(&format!("1{}", "0".repeat(300)))
        ));
        assert!(same(Value::Float(0.1), Value::Double(0.1)));
        assert!(same(Value::Bool(true), Value::Integer(1)));
        assert!(same(decimal("NaN"), Value::Double(f64::NAN)));
        for (left, right) in [
            (decimal("0.1"), decimal("0.01")),
            (decimal("10"), decimal("1")),
            (Value::Integer(-1), Value::Integer(1)),
            (Value::Bool(true), Value::Integer(2)),
            (Value::Integer(5), text("5")),
            (Value::Null, text("")),
            (Value::Null, Value::Integer(0)),
            (
                Value::Integer(i128::from(u64::MAX)),
                Value::Integer(i128::from(u64::MAX) - 1),
            ),
        ] {
            assert!(!same(left.clone(), right.clone()), "{left:?} {right:?}");
        }
    }

    #[test]
    fn times_compare_by_their_moment() {
        let same = |left: &str, right: &str| Meaning::Text.is_same(&time(left), &time(right));
        assert!(same("2026-12-31 08:15:00", "2026-12-31 08:15:00.000000"));
        assert!(same("2026-12-31 08:15:00.120", "2026-12-31T08:15:00.12"));
        assert!(same("2026-12-31", "2026-12-31 00:00:00.000"));
        assert!(same("08:15:00", "08:15:00.000"));
        assert!(same("-838:59:00", "-838:59:00.0"));
        assert!(same(
            "2026-12-31 08:15:00+09",
            "2026-12-30 23:15:00.000 +00:00"
        ));
        assert!(same("2026-12-31 08:15:00-0330", "2026-12-31 11:45:00Z"));
        for (left, right) in [
            ("2026-12-31 08:15:00", "2026-12-31 08:15:10"),
            ("2026-12-31 08:15:00", "2026-12-31 08:15:00+00"),
            ("2026-12-31 10:00:00", "2026-12-31 10:00:00.1"),
            ("08:15:00", "08:15:01"),
            ("infinity", "-infinity"),
        ] {
            assert!(!same(left, right), "{left} {right}");
        }
    }

    #[test]
    fn a_text_has_the_meaning_of_the_other_column() {
        let day = "2026-12-31 08:15:00";
        assert!(Meaning::Time.is_same(&text(day), &time(&format!("{day}.000"))));
        assert!(!Meaning::Text.is_same(&text(day), &text(&format!("{day}.000"))));
        let id = "6f9619ff-8b86-d011-b42d-00c04fc964ff";
        let upper = text(&id.to_uppercase());
        assert!(Meaning::Uuid.is_same(&upper, &Value::Uuid(id.to_owned())));
        assert!(!Meaning::Text.is_same(&upper, &text(id)));
        let left = text(r#"{"b": [1.50, null], "a": "x"}"#);
        let right = Value::Json(r#"{"a":"x","b":[1.5,null]}"#.to_owned());
        assert!(Meaning::Json.is_same(&left, &right));
        assert!(!Meaning::Json.is_same(&text(r#"{"a": "1"}"#), &text(r#"{"a": 1}"#)));
        // A text that is no document is a normal text.
        assert!(!Meaning::Json.is_same(&text("{a"), &text("{ a")));
    }

    #[test]
    fn the_numbers_of_a_document_keep_their_digits() {
        let document = |number: &str| Value::Json(format!(r#"{{"a": [{number}]}}"#));
        let same = |left, right| Meaning::Json.is_same(&document(left), &document(right));
        for (left, right) in [
            ("1", "1.0"),
            ("1e2", "100"),
            ("1E+2", "100.00"),
            ("0.00015", "1.5e-4"),
            ("0", "-0.0"),
            ("18446744073709551617", "18446744073709551617.0"),
            ("1e400", "10e399"),
            ("1.5e-9223372036854775808", "15e-9223372036854775809"),
        ] {
            assert!(same(left, right), "{left} {right}");
        }
        for (left, right) in [
            ("18446744073709551617", "18446744073709551618"),
            ("0.12345678901234567891", "0.12345678901234567892"),
            ("9007199254740993.0", "9007199254740992.0"),
            ("1e400", "1e401"),
            ("1", "-1"),
            ("1", "\"1\""),
        ] {
            assert!(!same(left, right), "{left} {right}");
        }
    }

    #[test]
    fn the_borders_of_elements_matter() {
        let array = |items: &[&str]| Value::Array(items.iter().map(|item| text(item)).collect());
        let same = |left, right| Meaning::Text.is_same(&left, &right);
        assert!(same(
            Value::Array(vec![decimal("1.0"), Value::Null]),
            Value::Array(vec![Value::Integer(1), Value::Null])
        ));
        assert!(!same(array(&["a", "b"]), array(&["a\", \"b"])));
        assert!(!same(array(&["a,b"]), array(&["a", "b"])));
    }
}
