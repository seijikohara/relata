//! Checks the values that the user typed, before the server sees them.

use std::time::{Duration, SystemTime, UNIX_EPOCH};

use super::reply::score;
use crate::{Data, Error, StreamEntry};

/// The latest end of a key in milliseconds since 1970. The server adds its own time to the
/// remaining time, and the sum must fit in 63 bits.
const MAX_END: u64 = u64::MAX / 4;

/// Reads the number of a sorted set. The server rejects a number that is too large for its
/// type, but Rust reads such a number as infinity.
pub(super) fn number(text: &str) -> Result<f64, Error> {
    let is_infinity = || {
        let name = text.trim_start_matches(['+', '-']);
        name.eq_ignore_ascii_case("inf") || name.eq_ignore_ascii_case("infinity")
    };
    match text.parse::<f64>() {
        Ok(number) if number.is_infinite() && !is_infinity() => Err(Error::NotPossible(format!(
            "The number {text} is too large. Use a smaller number, or inf."
        ))),
        Ok(number) if !number.is_nan() => Ok(number),
        _ => Err(Error::NotPossible(format!(
            "“{text}” is not a number. Use a number such as 1.5."
        ))),
    }
}

/// Writes the number of a sorted set in the normal form. The server rejects some forms that
/// Rust accepts, such as `1e-400`. A text that is not a number does not change.
pub(super) fn normal(text: &str) -> String {
    number(text).map_or_else(|_| text.to_owned(), score)
}

/// Checks the identifiers of the entries of a new stream, with the newest entry first. The
/// server adds only an entry that is newer than all earlier ones.
pub(super) fn check_entries(entries: &[StreamEntry]) -> Result<(), Error> {
    // The server rejects the identifier 0-0.
    let mut last = (0, 0);
    let mut is_chosen = false;
    for StreamEntry { id, .. } in entries.iter().rev() {
        if id.is_empty() {
            is_chosen = true;
            continue;
        }
        let Some(position) = position(id) else {
            return Err(Error::NotPossible(format!(
                "“{id}” is not the identifier of an entry. Use an identifier such as \
                 1767139200000-0, or leave it empty."
            )));
        };
        // The server chooses its current time, so the order of a later entry is unknown.
        if is_chosen || position <= last {
            return Err(Error::NotPossible(format!(
                "The entry {id} is not newer than the entry before it. Use identifiers in \
                 ascending order from 0-1, and leave only the identifiers of the newest entries \
                 empty."
            )));
        }
        last = position;
    }
    if is_chosen && last == (u64::MAX, u64::MAX) {
        return Err(Error::NotPossible(
            "No identifier is newer than the largest one. Use a smaller identifier.".to_owned(),
        ));
    }
    Ok(())
}

/// Reads the time and the number of an identifier. The number can be missing.
fn position(id: &str) -> Option<(u64, u64)> {
    let digits = |text: &str| {
        let is_number = text.bytes().all(|byte| byte.is_ascii_digit());
        text.parse().ok().filter(|_| is_number)
    };
    match id.split_once('-') {
        Some((time, number)) => Some((digits(time)?, digits(number)?)),
        None => Some((digits(id)?, 0)),
    }
}

/// Returns the end of a new expiry in milliseconds since 1970.
pub(super) fn end(expires_in: Option<Duration>) -> Result<Option<u64>, Error> {
    let Some(time) = expires_in else {
        return Ok(None);
    };
    // The server deletes a key without a remaining time immediately.
    if time < Duration::from_millis(1) {
        return Err(Error::NotPossible(
            "The time until the end of the key is too short. Use at least 1 millisecond."
                .to_owned(),
        ));
    }
    let now = SystemTime::now().duration_since(UNIX_EPOCH);
    let end = now.unwrap_or_default().saturating_add(time).as_millis();
    match u64::try_from(end) {
        Ok(end) if end <= MAX_END => Ok(Some(end)),
        _ => Err(Error::NotPossible(
            "The time until the end of the key is too long. Use a shorter time, or keep the key."
                .to_owned(),
        )),
    }
}

/// Checks that a document has only the types of JSON.
pub(super) fn check_json(document: &Data) -> Result<(), Error> {
    match document {
        Data::Null | Data::Bool(_) | Data::Text(_) => Ok(()),
        Data::Number(number) if serde_json::from_str::<serde_json::Number>(number).is_ok() => {
            Ok(())
        }
        Data::Array(items) => items.iter().try_for_each(check_json),
        Data::Object(fields) => fields.iter().try_for_each(|(_, value)| check_json(value)),
        value => Err(Error::NotPossible(format!(
            "JSON has no value such as {}. Use a text or a number.",
            value.to_text()
        ))),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_document_has_only_json() {
        assert_eq!(
            check_json(&Data::parse("{a: [1.5, null]}").unwrap()),
            Ok(())
        );
        for text in ["{a: ObjectId(\"1\")}", "[NaN]", "Infinity"] {
            let error = check_json(&Data::parse(text).unwrap()).unwrap_err();
            assert!(
                error.to_string().starts_with("JSON has no value"),
                "{error}"
            );
        }
    }

    #[test]
    fn the_server_receives_the_normal_form_of_a_number() {
        for (text, expected) in [
            ("1.50", "1.5"),
            ("1e-400", "0"),
            ("+1000", "1e3"),
            ("-INFINITY", "-inf"),
            ("1e400", "1e400"),
            ("x", "x"),
        ] {
            assert_eq!(normal(text), expected);
        }
    }

    #[test]
    fn the_entries_of_a_stream_have_an_order() {
        // The first entry is the newest one.
        let check = |ids: &[&str]| {
            let entries = ids.iter().map(|id| StreamEntry {
                id: (*id).to_owned(),
                fields: Vec::new(),
            });
            check_entries(&entries.collect::<Vec<_>>())
        };
        let largest = format!("{0}-{0}", u64::MAX);
        for ids in [
            &["5-2", "5-1", "4"][..],
            &["", "", "5-1"],
            &["0-1"],
            &[&largest, "1-1"],
            &[],
        ] {
            assert_eq!(check(ids), Ok(()), "{ids:?}");
        }
        for ids in [
            &["5-1", "5-1"][..],
            &["5-1", "5-2"],
            &["5", "5-0"],
            &["5-1", ""],
            &["0-0"],
            &["", &largest],
            &["x"],
            &["5-"],
            &["-5"],
            &["+5-1"],
            &["5-*"],
            &["5-1-1"],
            &["18446744073709551616-0"],
        ] {
            assert!(check(ids).is_err(), "{ids:?}");
        }
    }

    #[test]
    fn a_number_and_a_time_have_limits() {
        assert_eq!(number("1e3"), Ok(1000.0));
        assert_eq!(number("-inf"), Ok(f64::NEG_INFINITY));
        assert_eq!(number("+Infinity"), Ok(f64::INFINITY));
        for text in ["nan", "1e400", "-1e400", ""] {
            assert!(number(text).is_err(), "{text}");
        }
        assert!(number(" 2").is_err());
        assert_eq!(end(None), Ok(None));
        for time in [
            Duration::from_micros(1),
            Duration::from_millis(MAX_END),
            Duration::MAX,
        ] {
            assert!(end(Some(time)).is_err(), "{time:?}");
        }
        assert!(end(Some(Duration::from_secs(1))).unwrap() > Some(1_700_000_000_000));
    }
}
