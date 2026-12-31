//! Short texts for values. A value can have many megabytes, so the functions read only
//! the part that the text shows.

use yorozu_core::{Data, Fields};

/// The number of characters of a text in one line.
const LIMIT: usize = 200;
/// The number of equal characters before the first difference of two long texts.
const CONTEXT: usize = 20;

/// Returns the start of a value in one line.
pub fn preview(data: &Data) -> String {
    let mut line = Line::default();
    line.write(data);
    line.text
}

/// Returns the start of a text in one line. The text has no quotation marks.
pub fn shorten(text: &str) -> String {
    let mut line = Line::default();
    line.push(text);
    line.text
        .chars()
        .map(|character| {
            if character.is_control() {
                ' '
            } else {
                character
            }
        })
        .collect()
}

/// Returns short texts of two different texts. If the start is equal, the texts begin near
/// the first difference.
pub fn shorten_pair(first: &str, second: &str) -> (String, String) {
    let (short, other) = (shorten(first), shorten(second));
    if short != other {
        return (short, other);
    }
    let pairs = first.chars().zip(second.chars());
    let equal = pairs.take_while(|(first, second)| first == second).count();
    let start = equal.saturating_sub(CONTEXT);
    let tail = |text: &str| {
        let tail: String = text.chars().skip(start).take(LIMIT + 1).collect();
        format!("…{}", shorten(&tail))
    };
    (tail(first), tail(second))
}

/// Describes a value for a row of the tree. An open value shows its parts below the row, so
/// its text contains only what the parts do not show.
pub fn summary(data: &Data, is_open: bool) -> String {
    let count = |noun: &str| crate::format::count(data.count().unwrap_or_default(), noun);
    match data {
        _ if !is_open => preview(data),
        Data::Array(_) => count("element"),
        Data::Object(_) => count("field"),
        Data::Path(_) => count("part"),
        Data::Node(node) => format!("({})  {}", labels(&node.labels), node.id),
        Data::Relationship(relationship) => format!(
            "[:{}]  {}, from {} to {}",
            relationship.kind, relationship.id, relationship.start, relationship.end
        ),
        _ => preview(data),
    }
}

/// Writes the labels of a node, such as `:Customer:Member`.
pub fn labels(labels: &[String]) -> String {
    labels.iter().map(|label| format!(":{label}")).collect()
}

/// A text that ends after [`LIMIT`] characters.
#[derive(Default)]
struct Line {
    text: String,
    length: usize,
    is_cut: bool,
}

impl Line {
    /// Adds a text, or the part of it that has space.
    fn push(&mut self, text: &str) {
        if self.is_cut {
            return;
        }
        match text.char_indices().nth(LIMIT - self.length) {
            Some((end, _)) => {
                self.text.push_str(&text[..end]);
                self.text.push('…');
                self.is_cut = true;
            }
            None => {
                self.text.push_str(text);
                self.length += text.chars().count();
            }
        }
    }

    fn write(&mut self, data: &Data) {
        match data {
            Data::Text(text) => self.write_text(text),
            Data::Array(parts) => self.write_list("[", parts, ", ", "]"),
            Data::Path(parts) => self.write_list("", parts, "–", ""),
            Data::Typed(typed) => {
                self.push(&typed.name);
                self.write_list("(", &typed.arguments, ", ", ")");
            }
            Data::Object(fields) => self.write_fields(fields),
            Data::Node(node) => {
                self.push("(");
                self.push(&labels(&node.labels));
                self.write_properties(&node.properties);
                self.push(")");
            }
            Data::Relationship(relationship) => {
                self.push("[:");
                self.push(&relationship.kind);
                self.write_properties(&relationship.properties);
                self.push("]");
            }
            Data::Null | Data::Bool(_) | Data::Number(_) => self.push(&data.to_text()),
        }
    }

    /// Adds the start of a text with quotation marks.
    fn write_text(&mut self, text: &str) {
        // One more character shows that the text continues.
        let end = text.char_indices().nth(LIMIT + 1);
        let start = end.map_or(text, |(end, _)| &text[..end]);
        self.push(&Data::text(start).to_text());
    }

    fn write_list(&mut self, open: &str, parts: &[Data], separator: &str, close: &str) {
        self.push(open);
        for (index, part) in parts.iter().enumerate() {
            if self.is_cut {
                return;
            }
            if index > 0 {
                self.push(separator);
            }
            self.write(part);
        }
        self.push(close);
    }

    fn write_properties(&mut self, fields: &Fields) {
        if !fields.is_empty() {
            self.push(" ");
            self.write_fields(fields);
        }
    }

    fn write_fields(&mut self, fields: &Fields) {
        self.push("{");
        for (index, (name, value)) in fields.iter().enumerate() {
            if self.is_cut {
                return;
            }
            if index > 0 {
                self.push(", ");
            }
            self.write_text(name);
            self.push(": ");
            self.write(value);
        }
        self.push("}");
    }
}

#[cfg(test)]
mod tests {
    use yorozu_core::{Node, Relationship};

    use super::*;

    fn node(name: &str) -> Data {
        Data::Node(Box::new(Node {
            id: "4:a:1".to_owned(),
            labels: vec!["Customer".to_owned(), "Member".to_owned()],
            properties: vec![("name".to_owned(), Data::text(name))],
        }))
    }

    fn step() -> Data {
        Data::Relationship(Box::new(Relationship {
            id: "5:a:2".to_owned(),
            kind: "KNOWS".to_owned(),
            start: "4:a:1".to_owned(),
            end: "4:a:3".to_owned(),
            properties: Vec::new(),
        }))
    }

    #[test]
    fn a_short_value_has_its_complete_text() {
        let text = r#"{"a": [1, "b\n"], "c": ObjectId("6774"), "d": {}, "e": null}"#;
        assert_eq!(preview(&Data::parse(text).unwrap()), text);
        let path = Data::Path(vec![node("Mina"), step()]);
        let expected = r#"(:Customer:Member {"name": "Mina"})–[:KNOWS]"#;
        assert_eq!(preview(&path), expected);
    }

    #[test]
    fn a_long_value_ends_with_an_ellipsis() {
        for data in [
            Data::text("é".repeat(1_000)),
            Data::Array(vec![Data::integer(1); 1_000]),
            Data::Object(vec![("é".repeat(1_000), Data::Null)]),
            Data::Array(vec![Data::text("é".repeat(1_000)); 3]),
        ] {
            let text = preview(&data);
            assert_eq!(text.chars().count(), LIMIT + 1, "{text}");
            assert!(text.ends_with('…'));
        }
        // The quotation marks need the space of two characters.
        let text = "x".repeat(LIMIT - 2);
        assert_eq!(preview(&Data::text(&text)), format!("\"{text}\""));
        assert_eq!(shorten("a\nb"), "a b");
        assert_eq!(shorten(&"x".repeat(LIMIT)).len(), LIMIT);
    }

    #[test]
    fn two_long_texts_show_their_difference() {
        assert_eq!(shorten_pair("a", "b"), ("a".to_owned(), "b".to_owned()));
        let start = "x".repeat(LIMIT * 2);
        let (first, second) = shorten_pair(&format!("{start}one"), &format!("{start}two"));
        assert_eq!(first, format!("…{}one", "x".repeat(CONTEXT)));
        assert_eq!(second, format!("…{}two", "x".repeat(CONTEXT)));
        let (first, second) = shorten_pair(&start, &format!("{start}y"));
        assert_ne!(first, second);
    }

    #[test]
    fn an_open_value_shows_what_its_parts_do_not_show() {
        let data = Data::parse("{a: 1, b: 2}").unwrap();
        assert_eq!(summary(&data, true), "2 fields");
        assert_eq!(summary(&data, false), r#"{"a": 1, "b": 2}"#);
        assert_eq!(summary(&Data::Array(vec![Data::Null]), true), "1 element");
        assert_eq!(summary(&node("Mina"), true), "(:Customer:Member)  4:a:1");
        assert_eq!(
            summary(&step(), true),
            "[:KNOWS]  5:a:2, from 4:a:1 to 4:a:3"
        );
    }
}
