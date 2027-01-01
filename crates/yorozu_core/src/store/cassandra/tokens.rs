//! Finds the parts of a CQL text, such as names, texts, and comments.

use std::ops::Range;

/// The kind of a [`Token`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum TokenKind {
    /// A keyword, a name without quotation marks, or a number.
    Word,
    /// A name between `"`.
    Name,
    /// A text between `'` or between `$$`.
    Text,
    /// A comment after `--` or `//`, or between `/*` and `*/`.
    Comment,
    /// One other character.
    Symbol,
    /// A name, a text, or a comment without an end. The token reaches the end of the text.
    Open,
}

/// A part of a CQL text. Space does not belong to any part.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Token {
    pub kind: TokenKind,
    /// The position in bytes.
    pub range: Range<usize>,
}

impl Token {
    /// Returns whether the token is a keyword. The case has no meaning.
    pub fn is_word(&self, text: &str, word: &str) -> bool {
        self.kind == TokenKind::Word && text[self.range.clone()].eq_ignore_ascii_case(word)
    }

    /// Returns whether the token is a comment, also without an end.
    pub fn is_comment(&self, text: &str) -> bool {
        match self.kind {
            TokenKind::Comment => true,
            TokenKind::Open => text[self.range.clone()].starts_with("/*"),
            _ => false,
        }
    }
}

/// Returns the parts of a text.
pub(super) fn tokens(text: &str) -> Vec<Token> {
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
            _ if rest.starts_with("$$") => enclosed(TokenKind::Text, rest, "$$"),
            _ if rest.starts_with("/*") => enclosed(TokenKind::Comment, rest, "*/"),
            _ if rest.starts_with("--") || rest.starts_with("//") => {
                let end = rest.find(['\n', '\r']).unwrap_or(rest.len());
                (TokenKind::Comment, end)
            }
            _ if is_part(first) => {
                let end = rest.find(|other| !is_part(other)).unwrap_or(rest.len());
                (TokenKind::Word, end)
            }
            _ => (TokenKind::Symbol, first.len_utf8()),
        };
        tokens.push(Token {
            kind,
            range: start..start + length,
        });
        start += length;
    }
    tokens
}

/// Returns whether a character belongs to a word.
pub(super) fn is_part(character: char) -> bool {
    character.is_alphanumeric() || character == '_'
}

/// Returns the length of a part that starts with a quotation mark. Two marks inside stand for
/// one.
fn quoted(kind: TokenKind, rest: &str, mark: char) -> (TokenKind, usize) {
    let mut length = mark.len_utf8();
    loop {
        let Some(end) = rest[length..].find(mark) else {
            return (TokenKind::Open, rest.len());
        };
        length += end + mark.len_utf8();
        if !rest[length..].starts_with(mark) {
            return (kind, length);
        }
        length += mark.len_utf8();
    }
}

/// Returns the length of a part between two characters and `end`.
fn enclosed(kind: TokenKind, rest: &str, end: &str) -> (TokenKind, usize) {
    match rest[2..].find(end) {
        Some(length) => (kind, 2 + length + end.len()),
        None => (TokenKind::Open, rest.len()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parts(text: &str) -> Vec<(TokenKind, &str)> {
        let tokens = tokens(text).into_iter();
        tokens
            .map(|token| (token.kind, &text[token.range]))
            .collect()
    }

    #[test]
    fn a_text_has_parts() {
        use TokenKind::{Comment, Name, Symbol, Text, Word};
        assert_eq!(
            parts("\"a\"\"b\" = 'it''s' AND 受注=$$;'$$ -- x;\n/* ' */ c//d"),
            [
                (Name, "\"a\"\"b\""),
                (Symbol, "="),
                (Text, "'it''s'"),
                (Word, "AND"),
                (Word, "受注"),
                (Symbol, "="),
                (Text, "$$;'$$"),
                (Comment, "-- x;"),
                (Comment, "/* ' */"),
                (Word, "c"),
                (Comment, "//d"),
            ]
        );
        assert_eq!(parts(" \n"), []);
    }

    #[test]
    fn a_part_without_an_end_is_open() {
        for text in ["'a", "'a''", "\"a", "$$a$", "/* a *"] {
            assert_eq!(parts(text), [(TokenKind::Open, text)]);
        }
    }
}
