//! Changes the white space and the case of keywords, and nothing else.

use crate::{
    Dialect, Token, TokenKind,
    layout::{Layout, has_layout},
    spacing::separates,
    split::split_tokens,
    tokenize,
};

/// The case that the formatter gives to keywords.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum KeywordCase {
    /// `SELECT`.
    #[default]
    Upper,
    /// `select`.
    Lower,
    /// The case in the text.
    Preserve,
}

/// The style of the formatted text.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FormatOptions {
    /// The case of the keywords. Types and functions keep their case.
    pub keyword_case: KeywordCase,
    /// The number of spaces for each level.
    pub indent: usize,
    /// The formatter puts the items of a longer list in separate lines.
    pub line_width: usize,
}

impl Default for FormatOptions {
    fn default() -> Self {
        Self {
            keyword_case: KeywordCase::Upper,
            indent: 4,
            line_width: 80,
        }
    }
}

/// The keywords that some dialects do not reserve, and that are rarely names. The
/// formatter changes the case of a word that can be a name only for this list,
/// because the case of a name can have a meaning.
const STRUCTURE: [&str; 57] = [
    "ADD",
    "ALTER",
    "ALWAYS",
    "APPLY",
    "BEGIN",
    "BETWEEN",
    "BY",
    "CASCADE",
    "CASE",
    "CAST",
    "COMMIT",
    "CONFLICT",
    "CROSS",
    "DELETE",
    "DESC",
    "DROP",
    "DUPLICATE",
    "END",
    "EXCEPT",
    "EXISTS",
    "EXPLAIN",
    "FETCH",
    "FOLLOWING",
    "FULL",
    "GENERATED",
    "IF",
    "INNER",
    "INSERT",
    "INTERSECT",
    "LATERAL",
    "LEFT",
    "LIKE",
    "MATERIALIZED",
    "NATURAL",
    "NOTHING",
    "NULLS",
    "OFFSET",
    "ONLY",
    "OUTER",
    "OVER",
    "PARTITION",
    "PRECEDING",
    "RANGE",
    "RECURSIVE",
    "RETURNING",
    "RIGHT",
    "ROLLBACK",
    "ROWS",
    "SET",
    "TEMPORARY",
    "TRANSACTION",
    "TRUNCATE",
    "UNBOUNDED",
    "UPDATE",
    "VALUES",
    "VIEW",
    "WITH",
];
/// Words that are often names, with the words before them that show a keyword.
const STRUCTURE_AFTER: [(&str, &[&str]); 4] = [
    ("KEY", &["PRIMARY", "FOREIGN", "UNIQUE", "DUPLICATE"]),
    ("NEXT", &["FETCH"]),
    ("FIRST", &["FETCH", "NULLS"]),
    ("LAST", &["NULLS"]),
];

/// Formats a script.
///
/// The result has the same tokens as the text, with the same comments. Only the
/// white space and the case of keywords differ. A statement with a body, such as
/// `CREATE FUNCTION`, keeps its lines. The function returns the text without a
/// change if it cannot keep the tokens.
#[must_use]
pub fn format(dialect: Dialect, text: &str, options: &FormatOptions) -> String {
    let result = Printer::format(dialect, text, options);
    if has_same_tokens(dialect, text, &result) {
        result
    } else {
        text.to_owned()
    }
}

/// Reports whether both texts have the same tokens. The case of keywords can
/// differ.
pub(crate) fn has_same_tokens(dialect: Dialect, left: &str, right: &str) -> bool {
    let (left_tokens, right_tokens) = (tokenize(dialect, left), tokenize(dialect, right));
    left_tokens.len() == right_tokens.len()
        && left_tokens.iter().zip(&right_tokens).all(|(a, b)| {
            let (a_text, b_text) = (a.text(left), b.text(right));
            a.kind == b.kind
                && (a_text == b_text
                    || a.kind == TokenKind::Keyword && a_text.eq_ignore_ascii_case(b_text))
        })
}

/// Writes tokens with new white space.
pub(crate) struct Printer<'a> {
    pub dialect: Dialect,
    pub text: &'a str,
    pub tokens: &'a [Token],
    pub options: &'a FormatOptions,
    output: String,
}

impl<'a> Printer<'a> {
    fn new(
        dialect: Dialect,
        text: &'a str,
        tokens: &'a [Token],
        options: &'a FormatOptions,
    ) -> Self {
        Self {
            dialect,
            text,
            tokens,
            options,
            output: String::with_capacity(text.len()),
        }
    }

    /// Formats the text without a check of the result.
    fn format(dialect: Dialect, text: &str, options: &FormatOptions) -> String {
        let tokens = tokenize(dialect, text);
        let mut printer = Printer::new(dialect, text, &tokens, options);
        let mut next = 0;
        for part in split_tokens(dialect, text, &tokens) {
            printer.copy(next..part.tokens.start);
            printer.start_statement(part.tokens.start);
            if has_layout(text, &tokens[part.tokens.clone()]) {
                Layout::new(&mut printer, part.tokens.clone()).print();
            } else {
                printer.write(part.tokens.start);
                printer.copy(part.tokens.start + 1..part.tokens.end);
            }
            next = part.tokens.end;
        }
        printer.copy(next..tokens.len());
        let mut result = printer.output;
        let end = tokens.last().map_or(text.len(), |last| last.range.end);
        if text[end..].contains('\n') {
            result.push('\n');
        }
        result
    }

    /// Returns the white space before the token in the text.
    pub fn gap(&self, index: usize) -> &'a str {
        let start = index
            .checked_sub(1)
            .map_or(0, |previous| self.tokens[previous].range.end);
        &self.text[start..self.tokens[index].range.start]
    }

    /// Writes the tokens with the white space of the text.
    fn copy(&mut self, range: std::ops::Range<usize>) {
        for index in range {
            let token = &self.tokens[index];
            // A semicolon follows the statement directly, unless a comment to the
            // end of the line is before it.
            let is_semicolon = token.kind == TokenKind::Separator && token.text(self.text) == ";";
            if is_semicolon && !self.is_after_line_comment(index) {
                self.write(index);
                continue;
            }
            if !self.output.is_empty() {
                let gap = self.gap(index);
                self.output.push_str(gap);
            }
            self.write(index);
        }
    }

    /// Starts a line for the next statement. One blank line stays.
    fn start_statement(&mut self, index: usize) {
        if !self.output.is_empty() {
            let has_blank_line = self.gap(index).matches('\n').count() > 1;
            self.output
                .push_str(if has_blank_line { "\n\n" } else { "\n" });
        }
    }

    /// Starts a line at the level.
    pub fn start_line(&mut self, level: usize) {
        self.output.push('\n');
        let spaces = level * self.options.indent;
        self.output.extend(std::iter::repeat_n(' ', spaces));
    }

    /// Writes a space if the token needs one after the previous token.
    pub fn separate(&mut self, index: usize) {
        if separates(self, index) {
            self.output.push(' ');
        }
    }

    /// Writes the token without white space.
    pub fn write(&mut self, index: usize) {
        let token = self.tokens[index].text(self.text);
        match self.options.keyword_case {
            KeywordCase::Upper if self.changes_case(index) => {
                self.output.push_str(&token.to_ascii_uppercase());
            }
            KeywordCase::Lower if self.changes_case(index) => {
                self.output.push_str(&token.to_ascii_lowercase());
            }
            _ => self.output.push_str(token),
        }
    }

    /// Reports whether a comment to the end of the line is before the token.
    pub fn is_after_line_comment(&self, index: usize) -> bool {
        let previous = index.checked_sub(1).map(|index| &self.tokens[index]);
        previous.is_some_and(|previous| {
            previous.kind == TokenKind::Comment && !previous.text(self.text).starts_with(['/', '*'])
        })
    }

    fn changes_case(&self, index: usize) -> bool {
        let token = &self.tokens[index];
        let word = token.text(self.text);
        let is_after =
            |words: &[&str]| index > 0 && self.tokens[index - 1].is_any(self.text, words);
        token.kind == TokenKind::Keyword
            && (self.dialect.is_reserved(word)
                || token.is_any(self.text, &STRUCTURE) && !is_after(&["AS"])
                || STRUCTURE_AFTER
                    .iter()
                    .any(|(key, before)| token.is_word(self.text, key) && is_after(before)))
    }
}

#[cfg(test)]
#[path = "format_tests.rs"]
mod tests;
