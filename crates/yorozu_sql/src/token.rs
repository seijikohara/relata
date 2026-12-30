//! The tokens of SQL text, and the state between two lines.

use std::ops::Range;

/// What a part of the text is. An editor picks the color from the kind.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum TokenKind {
    /// A word with a meaning in the dialect.
    Keyword,
    /// A bare name.
    Identifier,
    /// A name between quotation marks, such as `"a"`, `` `a` ``, or `[a]`.
    QuotedIdentifier,
    /// A string literal with its prefix, such as `'a'`, `N'a'`, or `$$a$$`.
    String,
    /// A number.
    Number,
    /// A comment, or a mark around the text that MySQL runs, such as `/*!80000`.
    Comment,
    /// An operator, a comma, a period, or a parenthesis.
    Operator,
    /// A placeholder or a variable, such as `?`, `$1`, `:name`, or `@name`.
    Parameter,
    /// The end of a statement: `;`, the delimiter in force, or `GO`.
    Separator,
    /// A command for the client that the server never sees, such as `DELIMITER //`.
    Command,
}

/// A part of the text with one meaning. White space has no token.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Token {
    /// What the part is.
    pub kind: TokenKind,
    /// The position in the text, in bytes.
    pub range: Range<usize>,
}

impl Token {
    /// Returns the text of the token. `text` is the text that the token is from.
    #[must_use]
    pub fn text<'a>(&self, text: &'a str) -> &'a str {
        &text[self.range.clone()]
    }

    /// Reports whether the token is the bare word, in any case.
    pub(crate) fn is_word(&self, text: &str, word: &str) -> bool {
        matches!(self.kind, TokenKind::Keyword | TokenKind::Identifier)
            && self.text(text).eq_ignore_ascii_case(word)
    }

    /// Reports whether the token is one of the bare words, in any case.
    pub(crate) fn is_any(&self, text: &str, words: &[&str]) -> bool {
        words.iter().any(|word| self.is_word(text, word))
    }

    /// Reports whether the token is the operator.
    pub(crate) fn is_operator(&self, text: &str, operator: &str) -> bool {
        self.kind == TokenKind::Operator && self.text(text) == operator
    }
}

/// What the end of a line leaves open for the next line.
///
/// An editor stores one state for each line. After an edit, the editor reads the
/// lines from the changed line, and stops at the first line whose state is equal
/// to the stored state.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct LineState {
    pub(crate) open: Open,
    /// The delimiter that a MySQL script set in place of `;`.
    pub(crate) delimiter: Option<Box<str>>,
    /// The position is between `/*!` and `*/`. MySQL runs the text.
    pub(crate) in_conditional: bool,
}

/// A token without an end.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) enum Open {
    /// No token is open.
    #[default]
    Nothing,
    /// A block comment with the number of open levels.
    Comment(u32),
    /// A string or a name between quotation marks.
    Quoted(Quote),
    /// A PostgreSQL string that ends with the tag, such as `$body$`.
    Dollar(Box<str>),
}

/// How a quoted token ends.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Quote {
    pub kind: TokenKind,
    pub close: u8,
    /// Two closing marks stand for one mark in the text.
    pub doubles: bool,
    /// A backslash removes the meaning of the next character.
    pub backslash: bool,
}
