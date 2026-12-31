//! Splits Cypher into words, names, texts, and signs.

use std::{borrow::Cow, ops::Range};

use crate::SyntaxProblem;

/// The kind of a [`Token`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Kind {
    /// A keyword, a name without quotation marks, or a number.
    Word,
    /// A name between grave accents.
    Name,
    /// A text between quotation marks.
    Text,
    /// Another character.
    Sign(char),
}

/// A part of a statement. Comments and spaces are no parts.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Token {
    pub kind: Kind,
    /// The position in bytes.
    pub range: Range<usize>,
}

/// The tokens of a text.
#[derive(Debug, Default, PartialEq, Eq)]
pub(super) struct Tokens {
    pub tokens: Vec<Token>,
    /// A text, a name, or a comment without an end. It reaches the end of the text.
    pub problem: Option<SyntaxProblem>,
}

impl Token {
    /// Returns whether the token is a keyword, in any case.
    pub fn is(&self, text: &str, keyword: &str) -> bool {
        self.kind == Kind::Word && text[self.range.clone()].eq_ignore_ascii_case(keyword)
    }

    pub fn is_sign(&self, sign: char) -> bool {
        self.kind == Kind::Sign(sign)
    }
}

/// Splits a text.
pub(super) fn split(text: &str) -> Tokens {
    let mut tokens = Tokens::default();
    let mut position = 0;
    while let Some(first) = text[position..].chars().next() {
        let start = position;
        let rest = &text[start..];
        let (kind, length, missing) = if first.is_whitespace() {
            position += first.len_utf8();
            continue;
        } else if rest.starts_with("//") {
            position += rest.find(['\r', '\n']).unwrap_or(rest.len());
            continue;
        } else if let Some(comment) = rest.strip_prefix("/*") {
            match comment.find("*/") {
                Some(end) => {
                    position += end + "/**/".len();
                    continue;
                }
                None => (Kind::Sign('/'), rest.len(), Some("The comment has no end")),
            }
        } else if first == '`' {
            match name_end(rest) {
                Some(end) => (Kind::Name, end, None),
                None => (Kind::Name, rest.len(), Some("The name has no ` at its end")),
            }
        } else if matches!(first, '"' | '\'') {
            match text_end(rest, first) {
                Some(end) => (Kind::Text, end, None),
                None => (
                    Kind::Text,
                    rest.len(),
                    Some("The text has no quotation mark at its end"),
                ),
            }
        } else if is_word(first) {
            let end = rest.find(|character| !is_word(character));
            (Kind::Word, end.unwrap_or(rest.len()), None)
        } else {
            (Kind::Sign(first), first.len_utf8(), None)
        };
        position += length;
        if let Some(message) = missing {
            tokens.problem = Some(SyntaxProblem {
                message: message.to_owned(),
                range: start..start + first.len_utf8(),
            });
        }
        tokens.tokens.push(Token {
            kind,
            range: start..position,
        });
    }
    tokens
}

pub(super) fn is_word(character: char) -> bool {
    character.is_alphanumeric() || character == '_'
}

/// Returns the end of a name. Two grave accents together are a part of the name.
fn name_end(rest: &str) -> Option<usize> {
    let mut end = 1;
    loop {
        end += rest[end..].find('`')? + 1;
        if !rest[end..].starts_with('`') {
            return Some(end);
        }
        end += 1;
    }
}

fn text_end(rest: &str, quote: char) -> Option<usize> {
    let mut is_escaped = false;
    for (index, character) in rest.char_indices().skip(1) {
        match character {
            _ if is_escaped => is_escaped = false,
            '\\' => is_escaped = true,
            _ if character == quote => return Some(index + 1),
            _ => {}
        }
    }
    None
}

/// Replaces the codes such as `\u0027`. The server replaces them before it looks for
/// texts and names, so a code can end a text.
pub(super) fn decode(text: &str) -> Cow<'_, str> {
    if !text.contains("\\u") {
        return Cow::Borrowed(text);
    }
    let mut units: Vec<u16> = Vec::with_capacity(text.len());
    let mut rest = text;
    let mut is_escaped = false;
    while let Some(character) = rest.chars().next() {
        let code = rest.strip_prefix("\\u").and_then(|rest| rest.get(..4));
        let code = code.and_then(|digits| u16::from_str_radix(digits, 16).ok());
        if let Some(code) = code.filter(|_| !is_escaped) {
            units.push(code);
            rest = &rest["\\u0000".len()..];
            continue;
        }
        is_escaped = character == '\\' && !is_escaped;
        units.extend_from_slice(character.encode_utf16(&mut [0; 2]));
        rest = &rest[character.len_utf8()..];
    }
    Cow::Owned(String::from_utf16_lossy(&units))
}

/// Writes a name between grave accents. The code for a backslash prevents that the server
/// reads a part of the name as the code of another character.
pub(super) fn quote(name: &str) -> String {
    format!("`{}`", name.replace('\\', "\\u005C").replace('`', "``"))
}

/// Writes a text between quotation marks.
pub(super) fn quote_text(text: &str) -> String {
    let mut quoted = String::with_capacity(text.len() + 2);
    quoted.push('\'');
    for character in text.chars() {
        match character {
            '\\' => quoted.push_str("\\\\"),
            '\'' => quoted.push_str("\\'"),
            '\n' => quoted.push_str("\\n"),
            '\r' => quoted.push_str("\\r"),
            '\t' => quoted.push_str("\\t"),
            character => quoted.push(character),
        }
    }
    quoted.push('\'');
    quoted
}

#[cfg(test)]
mod tests {
    use super::*;

    fn texts(text: &str) -> Vec<&str> {
        let tokens = split(text).tokens.into_iter();
        tokens.map(|token| &text[token.range]).collect()
    }

    #[test]
    fn a_text_has_tokens() {
        let text = "MATCH (n:`a``; b`) // x;\nWHERE n.日='it\\'s;' /* ; */ RETURN \"\\\\\"";
        assert_eq!(
            texts(text),
            [
                "MATCH",
                "(",
                "n",
                ":",
                "`a``; b`",
                ")",
                "WHERE",
                "n",
                ".",
                "日",
                "=",
                "'it\\'s;'",
                "RETURN",
                "\"\\\\\""
            ]
        );
        assert_eq!(split(text).problem, None);
    }

    #[test]
    fn a_missing_end_is_a_problem() {
        for (text, start) in [("a 'b\\'", 2), ("a `b``", 2), ("a /* b", 2), ("a \"", 2)] {
            let tokens = split(text);
            assert_eq!(tokens.problem.unwrap().range, start..start + 1, "{text}");
            assert_eq!(tokens.tokens.len(), 2, "{text}");
        }
    }

    #[test]
    fn the_server_reads_a_quoted_name() {
        assert_eq!(quote("a`b"), "`a``b`");
        for name in [
            "a",
            "a``b",
            "x\\u0060) DELETE n //",
            "\\\\u0060",
            "日 本",
            "",
        ] {
            let quoted = quote(name);
            let decoded = decode(&quoted);
            let tokens = split(&decoded);
            assert_eq!(tokens.tokens.len(), 1, "{quoted}");
            assert_eq!(decoded[1..decoded.len() - 1].replace("``", "`"), name);
        }
    }

    #[test]
    fn a_quoted_text_stays_one_text() {
        assert_eq!(quote_text("it's\n\\"), "'it\\'s\\n\\\\'");
        for text in ["\\u0027 DELETE n", "\\", "'", "\\'"] {
            let quoted = quote_text(text);
            assert_eq!(split(&decode(&quoted)).tokens.len(), 1, "{quoted}");
        }
    }

    #[test]
    fn a_code_becomes_its_character() {
        assert_eq!(decode("'a\\u0027 \\uD83D\\uDE00"), "'a' 😀");
        assert_eq!(decode("\\\\u0027 \\u00"), "\\\\u0027 \\u00");
    }
}
