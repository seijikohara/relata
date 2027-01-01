//! The text of a value in a cell, and the value of the text in a field.

use gpui_kit::SharedString;
use yorozu_core::{Data, Typed};

use crate::ui::data_tree::preview::{preview, shorten};

/// The longest text that a field in a cell can change. A longer text needs several lines.
const FIELD_LIMIT: usize = 1_000;

/// Returns the start of a value in one line for a cell. A text has no quotation marks.
pub fn cell_text(value: &Data) -> SharedString {
    match value {
        Data::Text(text) if text.is_empty() => "\"\"".into(),
        Data::Text(text) => shorten(text).into(),
        value => match content(value) {
            Some(text) => shorten(text).into(),
            None => preview(value).into(),
        },
    }
}

/// Returns the complete value for the clipboard. A text has no quotation marks.
pub fn copied_text(value: &Data) -> String {
    match value {
        Data::Text(text) => text.clone(),
        value => content(value).map_or_else(|| value.to_pretty_text(), str::to_owned),
    }
}

/// Returns whether a value is a number, which ends at the right edge of its cell.
pub fn is_number(value: &Data) -> bool {
    match value {
        Data::Number(_) => true,
        Data::Typed(typed) => matches!(typed.name.as_str(), "NumberDecimal" | "NumberLong"),
        _ => false,
    }
}

/// Returns the content of a type with one text, such as `ObjectId`.
fn content(value: &Data) -> Option<&str> {
    match value {
        Data::Typed(typed) => match typed.arguments.as_slice() {
            [Data::Text(text)] => Some(text),
            _ => None,
        },
        _ => None,
    }
}

/// Returns the first text of a field for a value. `None` means that the value needs the editor
/// with several lines.
pub fn field_text(value: Option<&Data>) -> Option<String> {
    let text = match value {
        None | Some(Data::Null) => return Some(String::new()),
        Some(Data::Text(text)) => text.clone(),
        Some(value @ (Data::Bool(_) | Data::Number(_))) => value.to_text(),
        Some(value) => content(value)?.to_owned(),
    };
    let is_line = !text.contains(char::is_control) && text.len() <= FIELD_LIMIT;
    is_line.then_some(text)
}

/// Reads the text of a field. The new value has the type of `model`, which is the earlier value
/// or another value of the column.
///
/// `has_floating_type` tells that the database stores a number with a decimal point as another
/// type.
///
/// # Errors
///
/// Returns a sentence that explains why the text has no value of the type.
pub fn read_field(
    text: &str,
    model: Option<&Data>,
    has_floating_type: bool,
) -> Result<Data, String> {
    match model {
        Some(Data::Text(_)) => Ok(Data::text(text)),
        Some(Data::Number(model)) => number(text.trim(), has_floating_type && is_floating(model)),
        Some(Data::Bool(_)) => match text.trim().to_ascii_lowercase().as_str() {
            "true" => Ok(Data::Bool(true)),
            "false" => Ok(Data::Bool(false)),
            _ => Err(format!("Write true or false. {OTHER_TYPE}")),
        },
        Some(value @ Data::Typed(Typed { name, .. })) if content(value).is_some() => {
            Ok(Data::typed(name, [Data::text(text)]))
        }
        _ => Data::parse(text).map_err(|problem| {
            format!(
                "{}. Yorozu does not know the type of the field, so a text needs quotation marks.",
                problem.message.trim_end_matches('.')
            )
        }),
    }
}

const OTHER_TYPE: &str = "Edit the complete text in the panel to use another type.";

fn number(text: &str, needs_point: bool) -> Result<Data, String> {
    match Data::parse(text) {
        Ok(Data::Number(number)) if needs_point && !is_floating(&number) => {
            Ok(Data::Number(format!("{number}.0")))
        }
        Ok(number @ Data::Number(_)) => Ok(number),
        _ => Err(format!("Write a number. {OTHER_TYPE}")),
    }
}

/// Returns whether a number is a floating-point number and not an integer.
fn is_floating(number: &str) -> bool {
    number.contains(|part: char| !part.is_ascii_digit() && part != '-')
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_cell_has_one_line_without_quotation_marks() {
        assert_eq!(cell_text(&Data::text("a\nb")), "a b");
        assert_eq!(cell_text(&Data::text("")), "\"\"");
        assert_eq!(cell_text(&Data::Null), "null");
        let id = Data::typed("ObjectId", [Data::text("6774")]);
        assert_eq!(cell_text(&id), "6774");
        assert_eq!(cell_text(&Data::Array(vec![Data::text("a")])), "[\"a\"]");
        assert_eq!(copied_text(&id), "6774");
    }

    #[test]
    fn only_a_short_value_has_a_field() {
        assert_eq!(field_text(None), Some(String::new()));
        assert_eq!(field_text(Some(&Data::integer(5))), Some("5".to_owned()));
        assert_eq!(field_text(Some(&Data::text("a\nb"))), None);
        assert_eq!(field_text(Some(&Data::text("a".repeat(2_000)))), None);
        assert_eq!(field_text(Some(&Data::Array(Vec::new()))), None);
        let time = Data::typed("Timestamp", [Data::integer(1), Data::integer(2)]);
        assert_eq!(field_text(Some(&time)), None);
    }

    #[test]
    fn a_field_keeps_the_type() {
        let read = |text: &str, model: &Data| read_field(text, Some(model), true);
        assert_eq!(read("5", &Data::text("a")), Ok(Data::text("5")));
        assert_eq!(read(" 5 ", &Data::integer(1)), Ok(Data::integer(5)));
        let double = Data::Number("1.5".to_owned());
        assert_eq!(read("2", &double), Ok(Data::Number("2.0".to_owned())));
        assert_eq!(read("2e3", &double), Ok(Data::Number("2e3".to_owned())));
        // The type of the column does not depend on the decimal point.
        assert_eq!(read_field("2", Some(&double), false), Ok(Data::integer(2)));
        assert!(
            read("abc", &double)
                .unwrap_err()
                .starts_with("Write a number.")
        );
        assert_eq!(read("TRUE", &Data::Bool(false)), Ok(Data::Bool(true)));
        assert!(read("1", &Data::Bool(false)).is_err());
        let price = Data::typed("NumberDecimal", [Data::text("1.10")]);
        let new = Data::typed("NumberDecimal", [Data::text("2.20")]);
        assert_eq!(read("2.20", &price), Ok(new));
    }

    #[test]
    fn a_field_without_a_type_reads_a_value() {
        assert_eq!(read_field("5", None, true), Ok(Data::integer(5)));
        assert_eq!(
            read_field("\"a\"", Some(&Data::Null), true),
            Ok(Data::text("a"))
        );
        let problem = read_field("Osaka", None, true).unwrap_err();
        assert!(problem.contains("quotation marks"), "{problem}");
    }
}
