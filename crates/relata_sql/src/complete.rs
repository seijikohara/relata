//! Decides what an editor suggests at a position.

use std::ops::Range;

use crate::{
    Dialect, LineState, TableReference, Token, TokenKind,
    code::Code,
    scope::{
        BEFORE_TABLE, TABLE_OPTIONS, enclosing_parenthesis, is_name, name_at, query_around,
        scope_at,
    },
    token::Open,
    tokenize_line,
};

/// A kind of suggestion.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Suggestion {
    /// The names of tables and views, and of [`Completion::common_tables`].
    Table,
    /// The columns of [`Completion::column_tables`].
    Column,
    /// The functions of the dialect and of the database.
    Function,
    /// The keywords of the dialect.
    Keyword,
}

/// What an editor suggests at a position.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Completion {
    /// The word at the position, in bytes. A suggestion replaces the word. The
    /// range includes the quotation marks of a name.
    pub range: Range<usize>,
    /// The part of the word before the position, without quotation marks.
    pub prefix: String,
    /// The names before the word, such as `s` and `t` in `s.t.`, without quotation
    /// marks.
    pub qualifiers: Vec<String>,
    /// The kinds of suggestions, the best first. The list is empty in a string, in
    /// a comment, and at a new name.
    pub suggestions: Vec<Suggestion>,
    /// The tables that the position can use. The tables of the closest query are
    /// first.
    pub tables: Vec<TableReference>,
    /// The tables of the `WITH` clauses that the position can use.
    pub common_tables: Vec<TableReference>,
}

impl Completion {
    /// Lists the tables whose columns fit the position. The names before the word
    /// select the table.
    #[must_use]
    pub fn column_tables(&self) -> Vec<&TableReference> {
        let tables = self.tables.iter();
        tables
            .filter(|table| table.matches(&self.qualifiers))
            .collect()
    }

    fn nothing(offset: usize) -> Self {
        Self {
            range: offset..offset,
            prefix: String::new(),
            qualifiers: Vec::new(),
            suggestions: Vec::new(),
            tables: Vec::new(),
            common_tables: Vec::new(),
        }
    }
}

/// The words after which a value or a column follows.
const BEFORE_VALUE: [&str; 21] = [
    "SELECT",
    "DISTINCT",
    "ALL",
    "WHERE",
    "AND",
    "OR",
    "NOT",
    "ON",
    "HAVING",
    "BY",
    "WHEN",
    "THEN",
    "ELSE",
    "CASE",
    "IN",
    "LIKE",
    "BETWEEN",
    "RETURNING",
    "IS",
    "INTERVAL",
    "ANY",
];
/// The clauses that decide the meaning of a position.
const CLAUSES: [&str; 17] = [
    "SELECT",
    "FROM",
    "WHERE",
    "ON",
    "HAVING",
    "BY",
    "SET",
    "VALUES",
    "INTO",
    "LIMIT",
    "RETURNING",
    "JOIN",
    "USING",
    "UPDATE",
    "TABLE",
    "COLUMN",
    "WINDOW",
];
/// The words that call a procedure.
const CALLS: [&str; 3] = ["CALL", "EXEC", "EXECUTE"];

/// Decides what an editor suggests at the offset in the script, in bytes. An
/// offset in the middle of a character gives no suggestion.
#[must_use]
pub fn complete(dialect: Dialect, text: &str, offset: usize) -> Completion {
    let Some((before, after)) = text.split_at_checked(offset) else {
        return Completion::nothing(offset);
    };
    let (mut tokens, mut state) = tokenize_line(dialect, before, &LineState::default());
    if let Open::Dollar(tag) = &state.open
        && let Some(token) = tokens.last()
    {
        // The body of a function in PostgreSQL is a string with statements.
        let start = token.range.start + tag.len();
        let length = text[start..].find(&**tag).unwrap_or(text.len() - start);
        if offset < start || offset > start + length {
            return Completion::nothing(offset);
        }
        let mut inner = complete(dialect, &text[start..start + length], offset - start);
        inner.range = inner.range.start + start..inner.range.end + start;
        return inner;
    }
    let is_open = state.open != Open::Nothing;
    let mut word = offset..offset;
    if let Some(last) = tokens.last().filter(|last| last.range.end == offset) {
        match last.kind {
            TokenKind::Keyword | TokenKind::Identifier | TokenKind::QuotedIdentifier => {
                word = last.range.start..offset;
                tokens.pop();
            }
            TokenKind::Comment if !is_open && last.text(text).ends_with("*/") => {}
            TokenKind::String if !is_open => {}
            TokenKind::Operator | TokenKind::Separator => {}
            _ => return Completion::nothing(offset),
        }
    }
    let prefix = dialect.unquote_identifier(&text[word.clone()]);
    if word.is_empty() || !text[word.start..].starts_with(['"', '`', '[']) {
        let rest = after.find(|c: char| !c.is_alphanumeric() && c != '_' && c != '$');
        word.end += rest.unwrap_or(after.len());
    }
    // The text after the word has its own tokens, because an open quotation mark
    // at the position would hide them.
    state.open = Open::Nothing;
    let start = tokens.iter().rposition(|token| ends_statement(text, token));
    tokens.drain(..start.map_or(0, |start| start + 1));
    let before_count = tokens
        .iter()
        .filter(|t| t.kind != TokenKind::Comment)
        .count();
    let (following, _) = tokenize_line(dialect, &text[word.end..], &state);
    let following = following.into_iter().map(|token| Token {
        range: token.range.start + word.end..token.range.end + word.end,
        ..token
    });
    tokens.extend(following.take_while(|token| !ends_statement(text, token)));
    // The names before the word are not a part of the statement yet.
    let code = Code::new(dialect, text, tokens.iter());
    let mut cursor = before_count;
    let mut qualifiers = Vec::new();
    while cursor >= 2 && code.is_operator(cursor - 1, ".") && is_any_name(&code, cursor - 2) {
        qualifiers.insert(0, name_at(&code, cursor - 2));
        cursor -= 2;
    }
    let removed = cursor..before_count;
    let kept = code.tokens.iter().enumerate();
    let kept = kept.filter(|(index, _)| !removed.contains(index));
    let code = Code::new(dialect, text, kept.map(|(_, token)| *token));

    let scope = scope_at(&code, cursor);
    let mut completion = Completion {
        range: word,
        prefix,
        qualifiers,
        suggestions: suggestions(&code, cursor),
        tables: scope.tables,
        common_tables: scope.common_tables,
    };
    if !completion.qualifiers.is_empty() {
        completion.suggestions = if completion.suggestions.first() == Some(&Suggestion::Table) {
            vec![Suggestion::Table]
        } else if completion.column_tables().is_empty() {
            // The name can be a schema.
            vec![Suggestion::Table, Suggestion::Function]
        } else {
            vec![Suggestion::Column]
        };
    }
    completion
}

/// Reports whether the token ends a statement, also inside a body.
fn ends_statement(text: &str, token: &Token) -> bool {
    matches!(token.kind, TokenKind::Separator | TokenKind::Command) || token.is_operator(text, ";")
}

fn is_any_name(code: &Code, index: usize) -> bool {
    matches!(
        code.kind(index),
        Some(TokenKind::Identifier | TokenKind::QuotedIdentifier | TokenKind::Keyword)
    )
}

/// Decides the kinds of suggestions before the token at the index.
fn suggestions(code: &Code, index: usize) -> Vec<Suggestion> {
    use Suggestion::{Column, Function, Keyword, Table};
    let Some(before) = index.checked_sub(1) else {
        return vec![Keyword];
    };
    let value = vec![Column, Function, Keyword];
    let open = enclosing_parenthesis(code, index);
    let region = open.map_or(0, |open| open + 1)..index;
    let is_query = open.is_none() || code.is_any(region.start, &["SELECT", "WITH"]);
    if let Some(open) = open.filter(|_| !is_query) {
        return in_parentheses(code, open, before);
    }
    let query = query_around(code, &region, index);
    let depth = code.depths.get(query.start).copied().unwrap_or(0);
    let clause = query
        .clone()
        .rev()
        .find(|&index| code.depths[index] == depth && code.is_any(index, &CLAUSES));
    let is_clause = |words: &[&str]| clause.is_some_and(|clause| code.is_any(clause, words));
    let is_index = code.is(query.start, "CREATE") && code.is(before, "ON");
    let is_new_item = code.is_operator(before, ",");
    let is_table = code.is_any(before, &BEFORE_TABLE)
        && !(before > 0 && code.is_any(before - 1, &["DISTINCT", "FOR", "KEY", "DO"]))
        || code.is_any(before, &TABLE_OPTIONS) && is_clause(&BEFORE_TABLE)
        || is_new_item && is_clause(&["FROM"]);
    if is_table || is_index || code.is_any(before, &["TRUNCATE", "DESCRIBE"]) {
        vec![Table]
    } else if code.is_any(before, &CALLS) {
        vec![Function]
    } else if (is_new_item || code.is(before, "SET")) && is_clause(&["SET"])
        || code.is(before, "COLUMN")
        || code.is(before, "UPDATE") && before > 0 && code.is(before - 1, "KEY")
    {
        vec![Column]
    } else if code.is(before, "AS") && is_clause(&["SELECT", "FROM", "JOIN"]) {
        // The user writes a new name.
        Vec::new()
    } else if code.is_any(before, &BEFORE_VALUE) || starts_operand(code, before) {
        value
    } else {
        vec![Keyword]
    }
}

/// Decides the kinds of suggestions in parentheses without a query.
fn in_parentheses(code: &Code, open: usize, before: usize) -> Vec<Suggestion> {
    use Suggestion::{Column, Function, Keyword};
    let is_item = before == open || code.is_operator(before, ",");
    // The columns in "INSERT INTO t (a, b)", "USING (a)", and "CREATE INDEX i ON t (a)".
    let mut owner = open;
    while owner >= 2 && is_name(code, owner - 1) && code.is_operator(owner - 2, ".") {
        owner -= 2;
    }
    let has_table = owner >= 2
        && is_name(code, owner - 1)
        && (code.is(owner - 2, "INTO") || code.is(owner - 2, "ON") && code.is(0, "CREATE"));
    if has_table || open > 0 && code.is(open - 1, "USING") {
        return if is_item { vec![Column] } else { vec![Keyword] };
    }
    if code.is(0, "CREATE") && code.depths[open] == 0 {
        return if is_item { Vec::new() } else { vec![Keyword] };
    }
    let is_value = is_item
        || code.is_any(before, &BEFORE_VALUE)
        || code.is(before, "FROM")
        || starts_operand(code, before);
    if !is_value {
        vec![Keyword]
    } else if open > 0 && code.is(open - 1, "VALUES") {
        vec![Function, Keyword]
    } else {
        vec![Column, Function, Keyword]
    }
}

/// Reports whether an operand follows the token, such as after `=`.
fn starts_operand(code: &Code, before: usize) -> bool {
    // "*" after "SELECT" or a period selects all columns.
    let is_star = code.is_operator(before, "*")
        && (before == 0
            || code.is_any(before - 1, &["SELECT", "DISTINCT", "ALL"])
            || code.is_operator(before - 1, ".")
            || code.is_operator(before - 1, ","));
    code.kind(before) == Some(TokenKind::Operator)
        && ![")", "]", "."].contains(&code.word(before))
        && !is_star
}

#[cfg(test)]
#[path = "complete_tests.rs"]
mod tests;
