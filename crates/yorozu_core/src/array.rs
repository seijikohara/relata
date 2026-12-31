//! The text form of the arrays of PostgreSQL, such as `{1,NULL,"a b"}`.

use crate::Value;

/// Reads an array, and converts each element with `element`.
///
/// Returns `None` if the text has another form. An array with a first index
/// other than 1 starts with its bounds, so it has another form too.
pub(crate) fn parse(text: &str, element: &impl Fn(&str) -> Value) -> Option<Value> {
    let mut reader = Reader {
        rest: text.strip_prefix('{')?,
        element,
    };
    let array = reader.array()?;
    reader.rest.is_empty().then_some(array)
}

struct Reader<'a, F> {
    rest: &'a str,
    element: &'a F,
}

impl<F: Fn(&str) -> Value> Reader<'_, F> {
    /// Reads the elements after an opening brace.
    fn array(&mut self) -> Option<Value> {
        let mut elements = Vec::new();
        if self.skip('}') {
            return Some(Value::Array(elements));
        }
        loop {
            elements.push(if self.skip('{') {
                self.array()?
            } else if self.skip('"') {
                self.quoted()?
            } else {
                self.plain()?
            });
            if self.skip('}') {
                return Some(Value::Array(elements));
            }
            if !self.skip(',') {
                return None;
            }
        }
    }

    fn skip(&mut self, expected: char) -> bool {
        match self.rest.strip_prefix(expected) {
            Some(rest) => {
                self.rest = rest;
                true
            }
            None => false,
        }
    }

    /// Reads a text after an opening quotation mark.
    fn quoted(&mut self) -> Option<Value> {
        let mut text = String::new();
        let mut characters = self.rest.char_indices();
        loop {
            match characters.next()? {
                (_, '\\') => text.push(characters.next()?.1),
                (index, '"') => {
                    self.rest = &self.rest[index + 1..];
                    return Some((self.element)(&text));
                }
                (_, character) => text.push(character),
            }
        }
    }

    fn plain(&mut self) -> Option<Value> {
        let end = self.rest.find([',', '}'])?;
        let (text, rest) = self.rest.split_at(end);
        self.rest = rest;
        Some(if text.eq_ignore_ascii_case("NULL") {
            Value::Null
        } else {
            (self.element)(text)
        })
    }
}

/// Writes an array so that PostgreSQL reads the same elements.
pub(crate) fn write(elements: &[Value]) -> String {
    let texts: Vec<String> = elements.iter().map(write_element).collect();
    format!("{{{}}}", texts.join(","))
}

fn write_element(element: &Value) -> String {
    let text = match element {
        Value::Null => return "NULL".to_owned(),
        Value::Array(elements) => return write(elements),
        Value::Bytes(bytes) => format!("\\x{}", crate::value::write_hex(bytes)),
        element => element.to_string(),
    };
    let is_plain = !text.is_empty()
        && !text.eq_ignore_ascii_case("NULL")
        && !text.contains(|character: char| {
            matches!(character, '{' | '}' | ',' | '"' | '\\') || character.is_whitespace()
        });
    if is_plain {
        text
    } else {
        format!("\"{}\"", text.replace('\\', "\\\\").replace('"', "\\\""))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn texts(text: &str) -> Option<Value> {
        parse(text, &|text| Value::Text(text.to_owned()))
    }

    fn text(text: &str) -> Value {
        Value::Text(text.to_owned())
    }

    #[test]
    fn reads_what_it_wrote() {
        for elements in [
            vec![],
            vec![Value::Null, text("NULL"), text("")],
            vec![text("a,b"), text(r#"say "yes" \ no"#), text("{日本}")],
            vec![
                Value::Array(vec![text("a"), text(" b ")]),
                Value::Array(vec![Value::Null, text("c")]),
            ],
        ] {
            assert_eq!(texts(&write(&elements)), Some(Value::Array(elements)));
        }
    }

    #[test]
    fn reads_the_form_of_the_server() {
        assert_eq!(
            texts(r#"{1,NULL,"a \"b\"",{x}}"#),
            Some(Value::Array(vec![
                text("1"),
                Value::Null,
                text("a \"b\""),
                Value::Array(vec![text("x")]),
            ]))
        );
    }

    #[test]
    fn other_forms_are_not_arrays() {
        for other in ["", "[0:1]={1,2}", "{1", "{1}x", "{\"a}", "{\"a\"b}"] {
            assert_eq!(texts(other), None, "{other}");
        }
    }
}
