//! JSON in a text.

use serde::de::IgnoredAny;
use yorozu_core::Data;

use crate::format;

/// The size of the largest text that the app reads as JSON. A larger document would need
/// a noticeable time for every selection.
pub const MAX_BYTES: usize = 1024 * 1024;

/// Reads a text that is JSON. The syntax for the editor accepts more, such as names without
/// quotation marks.
pub fn read(bytes: &[u8]) -> Option<Data> {
    if bytes.len() > MAX_BYTES {
        return None;
    }
    let text = std::str::from_utf8(bytes).ok()?;
    serde_json::from_str::<IgnoredAny>(text).ok()?;
    Data::parse(text).ok().filter(is_json)
}

/// Returns whether a value is useful as a tree. A number or a word is a simple text.
pub fn has_parts(data: &Data) -> bool {
    matches!(data, Data::Array(_) | Data::Object(_))
}

/// Returns whether JSON has a form for the value.
pub fn is_json(data: &Data) -> bool {
    match data {
        Data::Null | Data::Bool(_) | Data::Text(_) => true,
        Data::Number(number) => format::is_json_number(number),
        Data::Array(items) => items.iter().all(is_json),
        Data::Object(fields) => fields.iter().all(|(_, value)| is_json(value)),
        _ => false,
    }
}

/// Writes a document in the style of the earlier text.
pub fn write(data: &Data, earlier: &[u8]) -> Vec<u8> {
    if earlier.contains(&b'\n') {
        let mut text = data.to_pretty_text();
        if earlier.ends_with(b"\n") {
            text.push('\n');
        }
        return text.into_bytes();
    }
    // A name ends with a quotation mark.
    if earlier.windows(3).any(|part| part == b"\": ") {
        return data.to_text().into_bytes();
    }
    let mut text = String::new();
    write_compact(data, &mut text);
    text.into_bytes()
}

fn write_compact(data: &Data, text: &mut String) {
    match data {
        Data::Array(items) => {
            text.push('[');
            for (index, item) in items.iter().enumerate() {
                if index > 0 {
                    text.push(',');
                }
                write_compact(item, text);
            }
            text.push(']');
        }
        Data::Object(fields) => {
            text.push('{');
            for (index, (name, value)) in fields.iter().enumerate() {
                if index > 0 {
                    text.push(',');
                }
                text.push_str(&Data::text(name).to_text());
                text.push(':');
                write_compact(value, text);
            }
            text.push('}');
        }
        other => text.push_str(&other.to_text()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_json_is_a_document() {
        let document = read(br#"{"a": [1.50, "x"], "b": null}"#).unwrap();
        assert!(has_parts(&document));
        assert!(!has_parts(&read(b"42").unwrap()));
        for text in ["{a: 1}", "hello", "", "[1,]", "{'a': 1}", "ObjectId('x')"] {
            assert_eq!(read(text.as_bytes()), None, "{text}");
        }
        assert_eq!(read(b"[1]\xff"), None);
        assert_eq!(read(&vec![b' '; MAX_BYTES + 1]), None);
    }

    #[test]
    fn a_new_document_keeps_the_style() {
        let write_again = |text: &str| {
            let data = read(text.as_bytes()).unwrap();
            String::from_utf8(write(&data, text.as_bytes())).unwrap()
        };
        for text in [
            r#"{"a":1.50,"b":[true,null,"x: y"],"":{}}"#,
            r#"{"a": 1.50, "b": [true, null]}"#,
            "{\n  \"a\": 1\n}\n",
        ] {
            assert_eq!(write_again(text), text);
        }
    }

    #[test]
    fn a_special_value_is_not_json() {
        assert!(!is_json(&Data::Number("NaN".to_owned())));
        let id = Data::typed("ObjectId", [Data::text("x")]);
        assert!(!is_json(&Data::Array(vec![id])));
    }
}
