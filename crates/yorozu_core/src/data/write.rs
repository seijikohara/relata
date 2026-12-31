//! Writes values as text.

use std::fmt::Write as _;

use super::{Data, Fields};

/// The spaces of one level.
const INDENT: usize = 2;
/// A list or a document with a shorter text stays on one line.
const LINE_LIMIT: usize = 80;

impl Data {
    /// Writes the value in one line. [`Data::parse`] reads the same value.
    pub fn to_text(&self) -> String {
        let mut text = String::new();
        write(&mut text, self);
        text
    }

    /// Writes the value with one line for each field. Short parts stay on one line.
    pub fn to_pretty_text(&self) -> String {
        let mut text = String::new();
        write_lines(&mut text, self, 0);
        text
    }
}

fn write(text: &mut String, data: &Data) {
    match data {
        Data::Null => text.push_str("null"),
        Data::Bool(value) => text.push_str(if *value { "true" } else { "false" }),
        Data::Number(number) => text.push_str(number),
        Data::Text(value) => write_string(text, value),
        Data::Array(parts) | Data::Path(parts) => write_list(text, '[', parts, ']'),
        Data::Object(fields) => write_fields(text, fields),
        Data::Typed(typed) => {
            text.push_str(&typed.name);
            write_list(text, '(', &typed.arguments, ')');
        }
        Data::Node(node) => write_fields(text, &node.properties),
        Data::Relationship(relationship) => write_fields(text, &relationship.properties),
    }
}

fn write_list(text: &mut String, open: char, parts: &[Data], close: char) {
    text.push(open);
    for (index, part) in parts.iter().enumerate() {
        if index > 0 {
            text.push_str(", ");
        }
        write(text, part);
    }
    text.push(close);
}

fn write_fields(text: &mut String, fields: &Fields) {
    text.push('{');
    for (index, (name, value)) in fields.iter().enumerate() {
        if index > 0 {
            text.push_str(", ");
        }
        write_string(text, name);
        text.push_str(": ");
        write(text, value);
    }
    text.push('}');
}

fn write_lines(text: &mut String, data: &Data, level: usize) {
    let is_top = level == 0;
    let (open, close, count) = match data {
        Data::Array(parts) | Data::Path(parts) => ('[', ']', parts.len()),
        Data::Object(fields) => ('{', '}', fields.len()),
        Data::Node(node) => ('{', '}', node.properties.len()),
        Data::Relationship(relationship) => ('{', '}', relationship.properties.len()),
        _ => return write(text, data),
    };
    let line = data.to_text();
    if count == 0 || (!is_top && line.chars().count() <= LINE_LIMIT) {
        text.push_str(&line);
        return;
    }
    let start_line = |text: &mut String, level: usize| {
        text.push('\n');
        text.extend(std::iter::repeat_n(' ', level * INDENT));
    };
    let separate = |text: &mut String, index: usize| {
        if index > 0 {
            text.push(',');
        }
        start_line(text, level + 1);
    };
    text.push(open);
    match data {
        Data::Array(parts) | Data::Path(parts) => {
            for (index, part) in parts.iter().enumerate() {
                separate(text, index);
                write_lines(text, part, level + 1);
            }
        }
        Data::Object(fields) => write_field_lines(text, fields, level, separate),
        Data::Node(node) => write_field_lines(text, &node.properties, level, separate),
        Data::Relationship(relationship) => {
            write_field_lines(text, &relationship.properties, level, separate);
        }
        _ => {}
    }
    start_line(text, level);
    text.push(close);
}

fn write_field_lines(
    text: &mut String,
    fields: &Fields,
    level: usize,
    separate: impl Fn(&mut String, usize),
) {
    for (index, (name, value)) in fields.iter().enumerate() {
        separate(text, index);
        write_string(text, name);
        text.push_str(": ");
        write_lines(text, value, level + 1);
    }
}

/// Writes a JSON string.
pub(super) fn write_string(text: &mut String, value: &str) {
    text.push('"');
    for character in value.chars() {
        match character {
            '"' => text.push_str("\\\""),
            '\\' => text.push_str("\\\\"),
            '\n' => text.push_str("\\n"),
            '\r' => text.push_str("\\r"),
            '\t' => text.push_str("\\t"),
            // A control character is not visible.
            character if character.is_control() || matches!(character, '\u{2028}' | '\u{2029}') => {
                let mut units = [0; 2];
                for unit in character.encode_utf16(&mut units) {
                    let _ = write!(text, "\\u{unit:04x}");
                }
            }
            character => text.push(character),
        }
    }
    text.push('"');
}

#[cfg(test)]
mod tests {
    use super::*;

    fn object(fields: &[(&str, Data)]) -> Data {
        let fields = fields
            .iter()
            .map(|(name, value)| ((*name).to_owned(), value.clone()));
        Data::Object(fields.collect())
    }

    #[test]
    fn a_text_is_json() {
        let value = object(&[
            ("a", Data::text("line\n\"quote\" \u{7}\u{2028}")),
            ("b", Data::Array(vec![Data::Bool(true), Data::Null])),
            (
                "c",
                Data::typed("Timestamp", [Data::integer(1), Data::integer(2)]),
            ),
        ]);
        assert_eq!(
            value.to_text(),
            r#"{"a": "line\n\"quote\" \u0007\u2028", "b": [true, null], "c": Timestamp(1, 2)}"#
        );
    }

    #[test]
    fn a_long_part_has_a_line_for_each_field() {
        let long = "x".repeat(LINE_LIMIT);
        let value = object(&[
            ("id", Data::integer(1)),
            ("short", object(&[("city", Data::text("Osaka"))])),
            ("long", Data::Array(vec![Data::text(&long), object(&[])])),
        ]);
        let expected = format!(
            "{{\n  \"id\": 1,\n  \"short\": {{\"city\": \"Osaka\"}},\n  \"long\": [\n    \
             \"{long}\",\n    {{}}\n  ]\n}}"
        );
        assert_eq!(value.to_pretty_text(), expected);
        assert_eq!(object(&[]).to_pretty_text(), "{}");
        assert_eq!(Data::Null.to_pretty_text(), "null");
    }
}
