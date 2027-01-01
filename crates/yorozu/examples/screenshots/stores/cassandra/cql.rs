//! Reads and writes the names, the texts, and the values of CQL.

use std::ops::Range;

use yorozu_core::Data;

use super::table::Kind;

/// The reserved words that the names of the example could contain.
const RESERVED: [&str; 6] = ["batch", "index", "order", "schema", "select", "table"];
/// The positions of the signs in a UUID, and its length.
const UUID_SIGNS: [usize; 4] = [8, 13, 18, 23];
const UUID_LENGTH: usize = 36;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TokenKind {
    /// A keyword, a name without quotation marks, a number, or a UUID.
    Word,
    /// A name between `"`.
    Name,
    /// A text between `'`.
    Text,
    Comment,
    /// One other character.
    Symbol,
    /// A name, a text, or a comment without an end.
    Open,
}

/// A part of a statement, with its position in bytes.
#[derive(Clone, Debug)]
pub struct Token {
    pub kind: TokenKind,
    pub range: Range<usize>,
}

pub fn tokens(text: &str) -> Vec<Token> {
    let mut tokens = Vec::new();
    let mut start = 0;
    while let Some(first) = text[start..].chars().next() {
        let rest = &text[start..];
        if first.is_whitespace() {
            start += first.len_utf8();
            continue;
        }
        let (kind, length) = match first {
            '\'' => quoted(TokenKind::Text, rest, '\''),
            '"' => quoted(TokenKind::Name, rest, '"'),
            _ if rest.starts_with("/*") => match rest.find("*/") {
                Some(end) => (TokenKind::Comment, end + "*/".len()),
                None => (TokenKind::Open, rest.len()),
            },
            _ if rest.starts_with("--") || rest.starts_with("//") => {
                (TokenKind::Comment, rest.find('\n').unwrap_or(rest.len()))
            }
            _ => match word(rest) {
                0 => (TokenKind::Symbol, first.len_utf8()),
                length => (TokenKind::Word, length),
            },
        };
        tokens.push(Token {
            kind,
            range: start..start + length,
        });
        start += length;
    }
    tokens
}

fn quoted(kind: TokenKind, text: &str, mark: char) -> (TokenKind, usize) {
    let mut position = 1;
    loop {
        let Some(end) = text[position..].find(mark) else {
            return (TokenKind::Open, text.len());
        };
        position += end + 1;
        // Two marks inside stand for one.
        if !text[position..].starts_with(mark) {
            return (kind, position);
        }
        position += 1;
    }
}

/// Returns the length of the word, the number, or the UUID at the start of a text.
fn word(text: &str) -> usize {
    if text.get(..UUID_LENGTH).is_some_and(is_uuid) {
        return UUID_LENGTH;
    }
    let digits = text.strip_prefix('-').unwrap_or(text);
    let is_number = digits.starts_with(|first: char| first.is_ascii_digit());
    let is_part = |part: char| part.is_alphanumeric() || part == '_' || is_number && part == '.';
    let digits = if is_number { digits } else { text };
    let length = digits.find(|part| !is_part(part)).unwrap_or(digits.len());
    text.len() - digits.len() + length
}

fn is_uuid(text: &str) -> bool {
    text.len() == UUID_LENGTH
        && text
            .bytes()
            .enumerate()
            .all(|(position, byte)| match UUID_SIGNS.contains(&position) {
                true => byte == b'-',
                false => byte.is_ascii_hexdigit(),
            })
}

/// Writes a name. A name with only small letters, digits, and `_` needs no quotation marks.
pub fn name(name: &str) -> String {
    let is_part = |byte: u8| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'_';
    let is_plain = name.starts_with(|first: char| first.is_ascii_lowercase())
        && name.bytes().all(is_part)
        && !RESERVED.contains(&name);
    match is_plain {
        true => name.to_owned(),
        false => format!("\"{}\"", name.replace('"', "\"\"")),
    }
}

pub fn text(value: &str) -> String {
    format!("'{}'", value.replace('\'', "''"))
}

/// Returns the only text of a value such as `UUID("…")`.
fn argument<'a>(data: &'a Data, name: &str) -> Option<&'a str> {
    match data {
        Data::Typed(typed) if typed.name == name => match typed.arguments.as_slice() {
            [Data::Text(text)] => Some(text),
            _ => None,
        },
        _ => None,
    }
}

/// Writes a value for a column. The failure explains the correct form.
pub fn write(data: &Data, kind: Kind) -> Result<String, String> {
    if *data == Data::Null {
        return Ok("null".to_owned());
    }
    let list = |parts: &[Data]| -> Result<String, String> {
        let parts = parts.iter().map(|part| write(part, Kind::Text));
        Ok(parts.collect::<Result<Vec<_>, _>>()?.join(", "))
    };
    let (value, form) = match kind {
        Kind::Text => (data.as_text().map(text), "\"text\""),
        Kind::Uuid => {
            let id = argument(data, "UUID").filter(|id| is_uuid(id));
            (
                id.map(str::to_ascii_lowercase),
                "UUID(\"6774a1c0-0000-4000-8000-000000000000\")",
            )
        }
        Kind::Timestamp => {
            let time = argument(data, "Timestamp").and_then(timestamp);
            (
                time.map(|time| text(&time)),
                "Timestamp(\"2027-01-01T09:00:00.000Z\")",
            )
        }
        Kind::Int => {
            let number = data.as_integer();
            let number = number.filter(|number| i32::try_from(*number).is_ok());
            (
                number.map(|number| number.to_string()),
                "a whole number that fits the type",
            )
        }
        Kind::Decimal => {
            let number = match data {
                Data::Number(number) => Some(number.clone()),
                _ => None,
            };
            (number, "a number, such as 1.50")
        }
        Kind::Boolean => {
            let value = match data {
                Data::Bool(value) => Some(value.to_string()),
                _ => None,
            };
            (value, "true or false")
        }
        Kind::Set => {
            let value = match data {
                Data::Typed(typed) if typed.name == "Set" => match typed.arguments.as_slice() {
                    [Data::Array(parts)] => Some(format!("{{{}}}", list(parts)?)),
                    _ => None,
                },
                _ => None,
            };
            (value, "Set([1, 2])")
        }
        Kind::Map => {
            let fields = data.fields().map(|fields| {
                let pairs = fields.iter().map(|(name, value)| {
                    let value = write(value, Kind::Int)?;
                    Ok(format!("{}: {value}", text(name)))
                });
                pairs.collect::<Result<Vec<_>, String>>()
            });
            let pairs = fields.transpose()?;
            (
                pairs.map(|pairs| format!("{{{}}}", pairs.join(", "))),
                "{\"key\": 1}",
            )
        }
    };
    value.ok_or_else(|| format!("Write the value as {form}."))
}

/// Writes a time such as `2026-12-31` or `2026-12-31T09:00:00Z` in the form of the server.
pub fn timestamp(text: &str) -> Option<String> {
    const COMPLETE: &str = "2026-12-31T09:00:00.000";
    let digits = text.strip_suffix('Z').unwrap_or(text).replace(' ', "T");
    let rest = COMPLETE.get(digits.len()..)?;
    let is_start = digits.len() >= "2026-12-31".len();
    let has_form = digits
        .bytes()
        .zip(COMPLETE.bytes())
        .all(|(byte, form)| byte == form || byte.is_ascii_digit() && form.is_ascii_digit());
    let rest = rest.replace(|digit: char| digit.is_ascii_digit(), "0");
    (is_start && has_form).then(|| format!("{digits}{rest}Z"))
}
