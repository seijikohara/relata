//! Checks the values that the user typed, before the server sees them.

use std::time::{Duration, SystemTime, UNIX_EPOCH};

use crate::{Data, Error};

/// Reads the number of a sorted set.
pub(super) fn number(text: &str) -> Result<f64, Error> {
    match text.parse::<f64>() {
        Ok(number) if !number.is_nan() => Ok(number),
        _ => Err(Error::NotPossible(format!(
            "“{text}” is not a number. Use a number such as 1.5."
        ))),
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
    let end = now.unwrap_or_default().saturating_add(time);
    Ok(Some(u64::try_from(end.as_millis()).unwrap_or(u64::MAX)))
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
    fn a_number_and_a_time_have_limits() {
        assert_eq!(number("1e3"), Ok(1000.0));
        assert_eq!(number("-inf"), Ok(f64::NEG_INFINITY));
        assert!(number("nan").is_err());
        assert!(number(" 2").is_err());
        assert_eq!(end(None), Ok(None));
        assert!(end(Some(Duration::from_micros(1))).is_err());
        assert!(end(Some(Duration::from_secs(1))).unwrap() > Some(1_700_000_000_000));
    }
}
