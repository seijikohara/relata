//! Reads and writes JSON with the exact digits and the order of the fields.

use serde_json::Number;

use crate::{Data, Error, Fields};

/// Reads an answer of the server.
pub(super) fn read(bytes: &[u8]) -> Result<Data, Error> {
    let text = std::str::from_utf8(bytes).map_err(|error| unreadable(&error.to_string()))?;
    Data::parse(text).map_err(|problem| unreadable(&problem.message))
}

fn unreadable(reason: &str) -> Error {
    Error::NotPossible(format!(
        "Yorozu cannot read the answer of the server: {}.",
        reason.trim_end_matches('.')
    ))
}

/// Explains why a value has no form in JSON.
pub(super) fn problem(data: &Data) -> Option<String> {
    match data {
        Data::Null | Data::Bool(_) | Data::Text(_) => None,
        Data::Number(number) => {
            let is_valid = serde_json::from_str::<Number>(number).is_ok();
            (!is_valid).then(|| format!("JSON has no number {number}."))
        }
        Data::Array(parts) => parts.iter().find_map(problem),
        Data::Object(fields) => fields.iter().find_map(|(_, value)| problem(value)),
        Data::Typed(typed) => Some(format!(
            "JSON has no type {}. Write the value as a text or as a number.",
            typed.name
        )),
        Data::Node(_) | Data::Relationship(_) | Data::Path(_) => {
            Some("JSON has no parts of a graph.".to_owned())
        }
    }
}

/// Writes a value for the server.
pub(super) fn write(data: &Data) -> Result<String, Error> {
    check(data)?;
    Ok(data.to_text())
}

pub(super) fn check(data: &Data) -> Result<(), Error> {
    problem(data).map_or(Ok(()), |text| Err(Error::NotPossible(text)))
}

/// Creates an object.
pub(super) fn object<const N: usize>(fields: [(&str, Data); N]) -> Data {
    let fields = fields.into_iter();
    Data::Object(
        fields
            .map(|(name, value)| (name.to_owned(), value))
            .collect(),
    )
}

/// Returns a value inside of objects.
pub(super) fn at<'a>(data: &'a Data, names: &[&str]) -> Option<&'a Data> {
    names.iter().try_fold(data, |data, name| data.get(name))
}

/// Returns a text inside of objects.
pub(super) fn text_at<'a>(data: &'a Data, names: &[&str]) -> Option<&'a str> {
    at(data, names)?.as_text()
}

/// Returns the elements of a list inside of objects.
pub(super) fn list_at<'a>(data: &'a Data, names: &[&str]) -> &'a [Data] {
    match at(data, names) {
        Some(Data::Array(parts)) => parts,
        _ => &[],
    }
}

/// Returns the fields of an object inside of objects.
pub(super) fn fields_at<'a>(data: &'a Data, names: &[&str]) -> &'a [(String, Data)] {
    at(data, names)
        .and_then(Data::fields)
        .map_or(&[], Fields::as_slice)
}

/// Returns whether a setting is `true` or `false`. The server writes some of them as a text.
pub(super) fn is(data: Option<&Data>, expected: bool) -> bool {
    match data {
        Some(Data::Bool(value)) => *value == expected,
        Some(Data::Text(text)) => text == if expected { "true" } else { "false" },
        _ => false,
    }
}

/// Returns the text of a simple value, and JSON for another one.
pub(super) fn plain(data: &Data) -> String {
    match data {
        Data::Text(text) => text.clone(),
        Data::Null => String::new(),
        other => other.to_text(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_answer_keeps_the_digits_and_the_order() {
        let text = r#"{"z": 12345678901234567890.123456789, "a": 1.0, "b": [1E400, -0]}"#;
        let data = read(text.as_bytes()).unwrap();
        assert_eq!(write(&data).unwrap(), text);
        let error = read(b"<html>").unwrap_err().to_string();
        assert!(
            error.starts_with("Yorozu cannot read the answer"),
            "{error}"
        );
        assert!(read(b"\xff").is_err());
    }

    #[test]
    fn only_json_reaches_the_server() {
        for text in ["NaN", "[Date(\"2026-12-31\")]", "{a: -Infinity}", "007"] {
            assert!(write(&Data::parse(text).unwrap()).is_err(), "{text}");
        }
        assert_eq!(
            write(&Data::parse("{a: .5}").unwrap()).unwrap(),
            "{\"a\": 0.5}"
        );
    }
}
