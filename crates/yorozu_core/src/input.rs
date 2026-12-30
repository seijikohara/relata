//! Reads the values that the user types.

use jiff::civil::Date;
use serde::de::IgnoredAny;

use crate::{ColumnDefinition, Kind, Value};

/// The number of characters of a wrong text that an explanation repeats.
const SHOWN_LENGTH: usize = 40;
/// The largest number of hours in the type `time` of MySQL.
const LONGEST_TIME: u32 = 838;
/// The special values of a date in PostgreSQL and in MySQL.
const SPECIAL_DATES: [&str; 3] = ["infinity", "-infinity", "0000-00-00"];
/// The time that a date without a time has.
const MIDNIGHT: &str = "00:00:00";

/// Explains why a text is not valid for a column. The text is ready for the
/// user.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
#[error("{} is not {expected}", shorten(text))]
pub struct InvalidValue {
    /// The text of the user.
    pub text: String,
    /// The valid values, such as `a date. Use the form YYYY-MM-DD.`
    pub expected: &'static str,
}

fn shorten(text: &str) -> String {
    if text.is_empty() {
        return "An empty text".to_owned();
    }
    match text.char_indices().nth(SHOWN_LENGTH) {
        Some((end, _)) => format!("{}…", &text[..end]),
        None => text.to_owned(),
    }
}

/// The parts of a [`Value::DateTime`].
#[derive(Clone, Copy, PartialEq, Eq)]
enum Form {
    Date,
    Time,
    /// A date with a time.
    Both,
    Any,
}

impl Value {
    /// Reads a text that the user typed as a value of the given kind.
    ///
    /// An empty text is a value only for a column with texts. The text `NULL`
    /// is a normal text, so the user enters [`Value::Null`] in another way.
    /// [`ColumnDefinition::parse`] is more exact for a column.
    ///
    /// # Errors
    ///
    /// Returns the reason if the text is not valid for the kind. The server
    /// still checks the range of a number and the length of a text.
    pub fn parse(kind: Kind, text: &str) -> Result<Self, InvalidValue> {
        parse(kind, Form::Any, text)
    }
}

impl ColumnDefinition {
    /// Reads a text that the user typed as a value of this column. See
    /// [`Value::parse`].
    ///
    /// # Errors
    ///
    /// Returns the reason if the text is not valid for the type of the column.
    pub fn parse(&self, text: &str) -> Result<Value, InvalidValue> {
        let name = self.type_name.to_ascii_lowercase();
        let form = if name.starts_with("timestamp") || name.contains("datetime") {
            Form::Both
        } else if name.starts_with("date") {
            Form::Date
        } else if name.starts_with("time") {
            Form::Time
        } else {
            Form::Any
        };
        parse(self.kind, form, text)
    }
}

fn parse(kind: Kind, form: Form, text: &str) -> Result<Value, InvalidValue> {
    let is_text = matches!(kind, Kind::Text | Kind::Array | Kind::Other);
    // Spaces around a copied number have no meaning.
    let text = if is_text { text } else { text.trim() };
    let value = match kind {
        Kind::DateTime => read_time(form, text).map(Value::DateTime),
        Kind::Json => serde_json::from_str::<IgnoredAny>(text)
            .is_ok()
            .then(|| Value::Json(text.to_owned())),
        kind => Value::decode(kind, text),
    };
    value.ok_or_else(|| InvalidValue {
        text: text.to_owned(),
        expected: match (kind, form) {
            (Kind::Bool, _) => "a truth value. Use true or false.",
            (Kind::Integer, _) => "a whole number.",
            (Kind::Bytes, _) => "a list of bytes. Use hexadecimal digits, such as 0x00ff.",
            (Kind::Json, _) => "a JSON document.",
            (Kind::Uuid, _) => "a UUID.",
            (Kind::DateTime, Form::Date) => "a date. Use the form YYYY-MM-DD.",
            (Kind::DateTime, Form::Time) => "a time. Use the form HH:MM:SS.",
            (Kind::DateTime, Form::Both) => "a date with a time. Use the form YYYY-MM-DD HH:MM:SS.",
            (Kind::DateTime, Form::Any) => "a date or a time. Use the form YYYY-MM-DD HH:MM:SS.",
            _ => "a number.",
        },
    })
}

/// Checks a date, a time, or both. Adds the seconds if they are missing,
/// because SQL Server depends on the complete form.
fn read_time(expected: Form, text: &str) -> Option<String> {
    let is_special = SPECIAL_DATES
        .iter()
        .any(|special| text.eq_ignore_ascii_case(special));
    if is_special && expected != Form::Time {
        return Some(text.to_owned());
    }
    let Some((date, time)) = text.split_once([' ', 'T']) else {
        return match expected {
            Form::Date | Form::Both if is_date(text) => Some(text.to_owned()),
            Form::Time => read_clock(text, LONGEST_TIME),
            Form::Any if is_date(text) => Some(text.to_owned()),
            Form::Any => read_clock(text, LONGEST_TIME),
            _ => None,
        };
    };
    if is_date(date) {
        let clock = read_clock(time, 23)?;
        return match expected {
            // The server would remove the time without a message.
            Form::Date if clock != MIDNIGHT => None,
            Form::Date => Some(date.to_owned()),
            Form::Time => None,
            _ => Some(format!("{date}{}{clock}", &text[date.len()..=date.len()])),
        };
    }
    // The offset can follow a space.
    match expected {
        Form::Time | Form::Any => read_clock(text, LONGEST_TIME),
        _ => None,
    }
}

/// Returns whether the text is a day that exists, such as `2028-02-29`.
fn is_date(text: &str) -> bool {
    let parts: Vec<&str> = text.split('-').collect();
    let [year, month, day] = parts.as_slice() else {
        return false;
    };
    if !(4..=6).contains(&year.len()) {
        return false;
    }
    let (Some(year), Some(month), Some(day)) = (number(year), pair(month), pair(day)) else {
        return false;
    };
    // The crate knows the years up to 9999. The calendar repeats after 400
    // years.
    let same_year = i16::try_from(2000 + year % 400);
    let (month, day) = (i8::try_from(month), i8::try_from(day));
    let (Ok(same_year), Ok(month), Ok(day)) = (same_year, month, day) else {
        return false;
    };
    year > 0 && Date::new(same_year, month, day).is_ok()
}

/// Reads a number that contains only digits.
fn number(text: &str) -> Option<u32> {
    let is_number = text.bytes().all(|byte| byte.is_ascii_digit());
    text.parse().ok().filter(|_| is_number)
}

/// Reads a number with two digits.
fn pair(text: &str) -> Option<u32> {
    number(text).filter(|_| text.len() == 2)
}

/// Checks a time such as `08:15`, `-838:59:59`, or `08:15:00.123 +09:00`.
fn read_clock(text: &str, last_hour: u32) -> Option<String> {
    let start = usize::from(text.starts_with('-') && last_hour == LONGEST_TIME);
    let end = text[start..]
        .find(['+', '-', 'Z', ' '])
        .map_or(text.len(), |end| start + end);
    let (clock, offset) = text.split_at(end);
    let (whole, fraction) = clock[start..]
        .split_once('.')
        .unwrap_or((&clock[start..], "0"));
    let parts: Vec<&str> = whole.split(':').collect();
    let is_valid = match parts.as_slice() {
        [hour, minute, rest @ ..] if rest.len() <= 1 => {
            let second = rest.first().map_or(Some(0), |second| pair(second));
            hour.len() >= 2
                && number(hour).is_some_and(|hour| hour <= last_hour)
                && pair(minute).is_some_and(|minute| minute < 60)
                && second.is_some_and(|second| second < 60)
        }
        _ => false,
    };
    let has_fraction = !fraction.is_empty() && fraction.bytes().all(|byte| byte.is_ascii_digit());
    if !is_valid || !has_fraction || !is_offset(offset.trim_start()) {
        return None;
    }
    let seconds = if parts.len() == 2 { ":00" } else { "" };
    Some(format!("{clock}{seconds}{offset}"))
}

/// Returns whether the text is a distance to UTC, such as `+09:00`, or empty.
fn is_offset(text: &str) -> bool {
    if text.is_empty() || text == "Z" {
        return true;
    }
    let Some(digits) = text.strip_prefix(['+', '-']) else {
        return false;
    };
    let (hour, minute) = match digits.split_once(':') {
        Some(parts) => parts,
        None => digits.split_at_checked(2).unwrap_or((digits, "")),
    };
    let is_minute = minute.is_empty() && !digits.contains(':');
    pair(hour).is_some_and(|hour| hour < 24)
        && (is_minute || pair(minute).is_some_and(|minute| minute < 60))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn column(kind: Kind, type_name: &str) -> ColumnDefinition {
        ColumnDefinition {
            name: "a".to_owned(),
            type_name: type_name.to_owned(),
            kind,
            is_nullable: true,
            default: None,
            generated: None,
            is_auto_increment: false,
            comment: None,
        }
    }

    /// Reads a text for a column with dates or times.
    fn time(type_name: &str, text: &str) -> Option<String> {
        let value = column(Kind::DateTime, type_name).parse(text);
        value.ok().map(|value| value.to_string())
    }

    #[test]
    fn the_reason_is_ready_for_the_user() {
        let reason = |kind, text| Value::parse(kind, text).unwrap_err().to_string();
        let date = column(Kind::DateTime, "date").parse("2026-02-30");
        assert_eq!(
            date.unwrap_err().to_string(),
            "2026-02-30 is not a date. Use the form YYYY-MM-DD."
        );
        assert_eq!(reason(Kind::Integer, "1.5"), "1.5 is not a whole number.");
        assert_eq!(
            reason(Kind::Integer, ""),
            "An empty text is not a whole number."
        );
        assert_eq!(
            reason(Kind::Json, "{a: 1}"),
            "{a: 1} is not a JSON document."
        );
        let long = reason(Kind::Uuid, &"日".repeat(50));
        assert_eq!(long, format!("{}… is not a UUID.", "日".repeat(40)));
    }

    #[test]
    fn an_empty_text_is_not_null() {
        let empty = Value::Text(String::new());
        assert_eq!(Value::parse(Kind::Text, ""), Ok(empty));
        assert_eq!(
            Value::parse(Kind::Text, "NULL"),
            Ok(Value::Text("NULL".to_owned()))
        );
        for kind in [Kind::Bool, Kind::Decimal, Kind::DateTime, Kind::Json] {
            assert!(Value::parse(kind, "").is_err(), "{kind:?}");
        }
    }

    #[test]
    fn spaces_around_a_number_have_no_meaning() {
        assert_eq!(Value::parse(Kind::Integer, " 5\n"), Ok(Value::Integer(5)));
        assert_eq!(
            Value::parse(Kind::Text, " a "),
            Ok(Value::Text(" a ".to_owned()))
        );
    }

    #[test]
    fn a_date_must_exist() {
        for date in ["2026-12-31", "2028-02-29", "12026-01-01", "infinity"] {
            assert_eq!(time("date", date).as_deref(), Some(date));
        }
        for text in [
            "2026-02-29",
            "2026-13-01",
            "2026-1-5",
            "26-01-05",
            "2026-01-05-1",
            "0000-01-01",
            "2026/01/05",
            "+026-01-05",
            "2026-01-05 08:15",
            "08:15:00",
        ] {
            assert_eq!(time("date", text), None, "{text}");
        }
        // A date with the time 0 loses nothing.
        let date = time("date", "2026-12-31 00:00:00");
        assert_eq!(date.as_deref(), Some("2026-12-31"));
    }

    #[test]
    fn a_time_can_have_an_offset() {
        for text in [
            "2026-12-31 08:15:00.123456+09",
            "2026-12-31 08:15:00 +09:00",
            "2026-12-31T08:15:00Z",
            "2026-12-31 08:15:00-0330",
            "2026-12-31",
        ] {
            assert_eq!(time("timestamptz", text).as_deref(), Some(text));
        }
        let short = time("datetime2(7)", "2026-12-31 08:15 +09:00");
        assert_eq!(short.as_deref(), Some("2026-12-31 08:15:00 +09:00"));
        for text in [
            "2026-12-31 24:00:00",
            "2026-12-31 08:60:00",
            "2026-12-31 08:15:00.",
            "2026-12-31 08:15:00+9",
            "2026-12-31 08:15:00 UTC",
            "08:15:00",
        ] {
            assert_eq!(time("timestamp", text), None, "{text}");
        }
    }

    #[test]
    fn a_duration_can_be_longer_than_a_day() {
        assert_eq!(time("time", "-838:59:59").as_deref(), Some("-838:59:59"));
        assert_eq!(time("time", "08:15").as_deref(), Some("08:15:00"));
        assert_eq!(
            time("timetz", "08:15:00+09").as_deref(),
            Some("08:15:00+09")
        );
        for text in ["839:00:00", "2026-12-31", "2026-12-31 08:15:00", "8", ""] {
            assert_eq!(time("time", text), None, "{text}");
        }
    }
}
