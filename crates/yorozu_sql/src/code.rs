//! The code of a statement without its comments.

use std::ops::Range;

use crate::{
    Dialect, Token, TokenKind,
    split::{is_plain_comment, split_tokens},
    tokenize,
};

/// The words that start the statement after `EXPLAIN`.
const STATEMENTS: [&str; 7] = [
    "SELECT", "WITH", "INSERT", "UPDATE", "DELETE", "REPLACE", "MERGE",
];

/// The tokens of a statement that the server reads.
pub(crate) struct Code<'a> {
    pub dialect: Dialect,
    pub text: &'a str,
    pub tokens: Vec<&'a Token>,
    /// The number of open parentheses around each token. A parenthesis has the
    /// depth of the text around it.
    pub depths: Vec<usize>,
}

impl<'a> Code<'a> {
    pub fn new(dialect: Dialect, text: &'a str, tokens: impl Iterator<Item = &'a Token>) -> Self {
        let tokens: Vec<_> = tokens
            .filter(|token| token.kind != TokenKind::Comment)
            .collect();
        let mut depth = 0_usize;
        let depths = tokens
            .iter()
            .map(|token| {
                if token.is_operator(text, ")") {
                    depth = depth.saturating_sub(1);
                }
                let own = depth;
                depth += usize::from(token.is_operator(text, "("));
                own
            })
            .collect();
        Self {
            dialect,
            text,
            tokens,
            depths,
        }
    }

    pub fn len(&self) -> usize {
        self.tokens.len()
    }

    /// Reports whether the token at the index is the bare word.
    pub fn is(&self, index: usize, word: &str) -> bool {
        self.is_any(index, &[word])
    }

    /// Reports whether the token at the index is one of the bare words.
    pub fn is_any(&self, index: usize, words: &[&str]) -> bool {
        let token = self.tokens.get(index);
        token.is_some_and(|token| token.is_any(self.text, words))
    }

    pub fn is_operator(&self, index: usize, operator: &str) -> bool {
        let token = self.tokens.get(index);
        token.is_some_and(|token| token.is_operator(self.text, operator))
    }

    pub fn kind(&self, index: usize) -> Option<TokenKind> {
        self.tokens.get(index).map(|token| token.kind)
    }

    /// Returns the text of the token at the index, or an empty text after the end.
    pub fn word(&self, index: usize) -> &'a str {
        let token = self.tokens.get(index);
        token.map_or("", |token| token.text(self.text))
    }

    /// Finds the first of the words in the range at the depth of the range start.
    pub fn find(&self, range: Range<usize>, words: &[&str]) -> Option<usize> {
        let depth = *self.depths.get(range.start)?;
        range
            .into_iter()
            .find(|&index| self.depths[index] == depth && self.is_any(index, words))
    }

    /// Returns the index after the parenthesis that closes the one at the index.
    pub fn after_parentheses(&self, open: usize) -> usize {
        let closes = |&index: &usize| {
            self.depths[index] == self.depths[open] && self.is_operator(index, ")")
        };
        (open + 1..self.len())
            .find(closes)
            .map_or(self.len(), |close| close + 1)
    }

    /// Reports whether a word starts a statement: at the start, in parentheses, or
    /// after the queries of a `WITH` clause.
    ///
    /// SQL Server needs no separator between two statements. The words are
    /// reserved there, so a word starts a statement unless it belongs to a clause.
    pub fn starts_statement(&self, index: usize) -> bool {
        // "REPLACE(" and "INSERT(" are functions of MySQL.
        if self.is_operator(index + 1, "(") && !self.is_any(index, &["WITH", "SELECT"]) {
            return false;
        }
        let Some(before) = index.checked_sub(1) else {
            return true;
        };
        if self.dialect == Dialect::SqlServer {
            return !self.is_any(before, &["THEN", "FOR", "OF", "GRANT", "REVOKE", "DENY"])
                && !self.is_foreign_key_action(index)
                && ![",", "."]
                    .iter()
                    .any(|operator| self.is_operator(before, operator))
                && !(self.is(index, "MERGE") && self.is_any(index + 1, &["JOIN", "UNION"]));
        }
        // "EXPLAIN ANALYZE DELETE FROM t" has options before the statement.
        let is_planned = self.is_any(0, &["EXPLAIN", "ANALYZE", "DESCRIBE", "DESC"])
            && self.find(0..index, &STATEMENTS).is_none();
        is_planned || self.is_operator(before, "(") || self.is_operator(before, ")")
    }

    /// Reports whether the word is a part of a foreign key, as in
    /// "ON DELETE CASCADE". After "SET NOCOUNT ON", the word starts a statement.
    fn is_foreign_key_action(&self, index: usize) -> bool {
        let action = index + 1;
        index > 0
            && self.is(index - 1, "ON")
            && self.is_any(index, &["UPDATE", "DELETE"])
            && (self.is(action, "CASCADE")
                || self.is(action, "NO") && self.is(action + 1, "ACTION")
                || self.is(action, "SET") && self.is_any(action + 1, &["NULL", "DEFAULT"]))
    }

    /// Returns the index after the settings of SQL Server that start at the index,
    /// such as "SET NOCOUNT ON". Other settings end where only the server knows.
    pub fn after_switches(&self, start: usize) -> usize {
        let mut next = start;
        while let Some(end) = self.after_switch(next) {
            next = end;
        }
        next
    }

    fn after_switch(&self, start: usize) -> Option<usize> {
        if self.dialect != Dialect::SqlServer || !self.is(start, "SET") {
            return None;
        }
        let has_target = self.is_any(start + 1, &["IDENTITY_INSERT", "STATISTICS", "OFFSETS"]);
        // The switch can have several names, or a name with qualifiers.
        let mut name = start + 1 + usize::from(has_target);
        while [",", ".", ".."]
            .iter()
            .any(|operator| self.is_operator(name + 1, operator))
        {
            name += 2;
        }
        self.is_any(name + 1, &["ON", "OFF"]).then_some(name + 2)
    }
}

/// Calls the function for the code of each statement in the text.
///
/// The server decides from its version whether it runs the text in a conditional
/// comment of MySQL. The function gets both forms of such a statement.
pub(crate) fn for_each_statement(dialect: Dialect, text: &str, mut visit: impl FnMut(&Code)) {
    let tokens = tokenize(dialect, text);
    for part in split_tokens(dialect, text, &tokens) {
        let tokens = &tokens[part.tokens];
        visit(&Code::new(dialect, text, tokens.iter()));
        let is_mark =
            |token: &Token| token.kind == TokenKind::Comment && !is_plain_comment(text, token);
        if tokens.iter().any(is_mark) {
            let mut is_inside = false;
            let outside = tokens.iter().filter(|token| {
                if is_mark(token) {
                    is_inside = token.text(text) != "*/";
                }
                !is_inside
            });
            visit(&Code::new(dialect, text, outside));
        }
    }
}
