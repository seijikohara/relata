//! Finds the statements in a text, and whether they only read.

use std::ops::Range;

use super::super::tokens::{Token, TokenKind, tokens};

const DESC: &str = "DESC";
const DESCRIBE: &str = "DESCRIBE";

/// A name with its keyspace, without quotation marks.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Name {
    pub keyspace: Option<String>,
    pub name: String,
    /// The position of the complete name in the text, in bytes.
    pub range: Range<usize>,
    /// The index of the next token.
    pub next: usize,
}

/// The tokens of a text without its comments.
#[derive(Clone, Debug)]
pub(super) struct Words<'a> {
    pub text: &'a str,
    pub tokens: Vec<Token>,
}

impl<'a> Words<'a> {
    pub fn new(text: &'a str) -> Self {
        let mut tokens = tokens(text);
        tokens.retain(|token| !token.is_comment(text));
        Self { text, tokens }
    }

    /// Returns whether the token is a keyword, in any case.
    pub fn is(&self, index: usize, word: &str) -> bool {
        let token = self.tokens.get(index);
        token.is_some_and(|token| token.is_word(self.text, word))
    }

    pub fn is_any(&self, index: usize, words: &[&str]) -> bool {
        words.iter().any(|word| self.is(index, word))
    }

    /// Returns whether the token is a sign, such as `;`.
    pub fn is_sign(&self, index: usize, sign: &str) -> bool {
        let token = self.tokens.get(index);
        token.is_some_and(|token| {
            token.kind == TokenKind::Symbol && self.text[token.range.clone()] == *sign
        })
    }

    /// Returns the first position of a keyword in a part of the tokens.
    pub fn find(&self, mut part: Range<usize>, word: &str) -> Option<usize> {
        part.find(|index| self.is(*index, word))
    }

    /// Returns the index after `IF EXISTS` and `IF NOT EXISTS`.
    pub fn after_if(&self, index: usize) -> usize {
        if !self.is(index, "if") {
            return index;
        }
        let end = index + 1 + usize::from(self.is(index + 1, "not"));
        end + usize::from(self.is(end, "exists"))
    }

    /// Reads one name without its keyspace.
    pub fn identifier(&self, index: usize) -> Option<String> {
        let token = self.tokens.get(index)?;
        let text = &self.text[token.range.clone()];
        match token.kind {
            TokenKind::Word => Some(text.to_ascii_lowercase()),
            TokenKind::Name => Some(text[1..text.len() - 1].replace("\"\"", "\"")),
            _ => None,
        }
    }

    /// Reads a name that can have a keyspace.
    pub fn name(&self, index: usize) -> Option<Name> {
        let first = self.identifier(index)?;
        let second = self
            .is_sign(index + 1, ".")
            .then(|| self.identifier(index + 2))
            .flatten();
        let (keyspace, name, last) = match second {
            Some(name) => (Some(first), name, index + 2),
            None => (None, first, index),
        };
        Some(Name {
            keyspace,
            name,
            range: self.tokens[index].range.start..self.tokens[last].range.end,
            next: last + 1,
        })
    }
}

/// Finds the statements for a selection. An empty selection gives the statement at the
/// cursor. The end of the line after a semicolon belongs to the statement.
pub(super) fn selected(text: &str, selection: Range<usize>) -> Vec<Range<usize>> {
    if !selection.is_empty() {
        let part = text.get(selection.clone()).unwrap_or_default();
        let ranges = statements(part).into_iter();
        return ranges
            .map(|range| range.start + selection.start..range.end + selection.start)
            .collect();
    }
    let cursor = text.floor_char_boundary(selection.start);
    let statements = statements(text);
    let has_line_break = |range: Range<usize>| text[range].contains('\n');
    let next = statements.partition_point(|range| range.start <= cursor);
    let before = next.checked_sub(1).map(|index| &statements[index]);
    let found = before
        .filter(|range| cursor <= range.end || !has_line_break(range.end..cursor))
        .or_else(|| {
            let after = statements.get(next);
            after.filter(|range| !has_line_break(cursor..range.start))
        });
    found.cloned().into_iter().collect()
}

/// Finds the ranges of all statements, without the semicolons and without the comments around
/// them. A batch and a transaction are one statement with their semicolons.
fn statements(text: &str) -> Vec<Range<usize>> {
    let words = Words::new(text);
    let mut ranges = Vec::new();
    let mut start = None;
    let mut block_end = None;
    for (index, token) in words.tokens.iter().enumerate() {
        if block_end.is_none() && words.is_sign(index, ";") {
            start = None;
            continue;
        }
        if start.is_none() {
            start = Some(token.range.start);
            block_end = end_of_block(&words, index);
            ranges.push(token.range.clone());
        }
        if let Some(range) = ranges.last_mut() {
            range.end = token.range.end;
        }
        if let Some([first, second]) = block_end
            && index > 0
            && words.is(index - 1, first)
            && words.is(index, second)
        {
            block_end = None;
        }
    }
    ranges
}

/// Returns the last words of a block that starts at the position. A block without an end
/// reaches the end of the text, because its statements must not run alone.
fn end_of_block(words: &Words<'_>, index: usize) -> Option<[&'static str; 2]> {
    if !words.is(index, "begin") {
        return None;
    }
    let kind = index + 1;
    let kind = kind + usize::from(words.is_any(kind, &["unlogged", "counter", "logged"]));
    if words.is(kind, "batch") {
        Some(["apply", "batch"])
    } else {
        words
            .is(kind, "transaction")
            .then_some(["commit", "transaction"])
    }
}

/// Returns whether a text is one statement that only reads. Every doubt counts as a change.
///
/// The server has no mode that only reads, so the function is the protection of a connection.
pub(in crate::store::cassandra) fn reads(text: &str) -> bool {
    let words = Words::new(text);
    let mut count = words.tokens.len();
    while count > 0 && words.is_sign(count - 1, ";") {
        count -= 1;
    }
    let has_open_part = tokens(text)
        .iter()
        .any(|token| token.kind == TokenKind::Open);
    if has_open_part || (0..count).any(|index| words.is_sign(index, ";")) {
        return false;
    }
    if words.is(0, "list") {
        let lists_permissions = words.identifier(1).is_some() && words.is(2, "permissions");
        return words.is_any(1, &["roles", "users"]) || lists_permissions;
    }
    words.is_any(0, &["select", "describe", "desc"])
}

/// The text of a statement for the server.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Sent {
    pub text: String,
    /// Where the statement starts in the text of the user, in bytes.
    start: usize,
    /// The number of bytes that [`DESCRIBE`] has more than the word of the user.
    growth: usize,
}

impl Sent {
    /// Removes the comments around a statement. The server does not accept a comment without a
    /// line break at its end. The short word `DESC` belongs to cqlsh.
    pub fn new(text: &str) -> Self {
        let words = Words::new(text);
        let (Some(first), Some(last)) = (words.tokens.first(), words.tokens.last()) else {
            return Self {
                text: String::new(),
                start: 0,
                growth: 0,
            };
        };
        let start = first.range.start;
        let content = &text[start..last.range.end];
        match words.is(0, DESC) {
            true => Self {
                text: format!("{DESCRIBE}{}", &content[DESC.len()..]),
                start,
                growth: DESCRIBE.len() - DESC.len(),
            },
            false => Self {
                text: content.to_owned(),
                start,
                growth: 0,
            },
        }
    }

    /// Translates a position in the sent text into a position in the text of the user.
    pub fn position(&self, position: usize) -> usize {
        let is_in_word = self.growth > 0 && position < DESCRIBE.len();
        let position = match is_in_word {
            true => position.min(DESC.len()),
            false => position - self.growth,
        };
        position + self.start
    }
}

#[cfg(test)]
mod tests;
