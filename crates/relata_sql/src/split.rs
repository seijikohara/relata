//! Divides a script into statements.

use std::ops::Range;

use crate::{Dialect, Token, TokenKind, tokenize};

/// The words after `CREATE` or `ALTER` that tell the type of the object. The
/// first word of the list in a statement decides.
const OBJECTS: [&str; 22] = [
    "PROCEDURE",
    "PROC",
    "FUNCTION",
    "TRIGGER",
    "EVENT",
    "RULE",
    "TABLE",
    "VIEW",
    "INDEX",
    "DATABASE",
    "SCHEMA",
    "USER",
    "ROLE",
    "LOGIN",
    "SEQUENCE",
    "TYPE",
    "DOMAIN",
    "EXTENSION",
    "SERVER",
    "TABLESPACE",
    "SYNONYM",
    "POLICY",
];
/// The words after `BEGIN` that start a transaction or a conversation in SQL
/// Server, and not a block.
const BEGIN_WITHOUT_BLOCK: [&str; 5] = [
    "TRAN",
    "TRANSACTION",
    "DISTRIBUTED",
    "DIALOG",
    "CONVERSATION",
];
/// The words after `END` that close a construct without `BEGIN` or `CASE`.
const END_WITHOUT_BLOCK: [&str; 6] = ["IF", "LOOP", "WHILE", "REPEAT", "FOR", "CONVERSATION"];

/// A statement in a script.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Statement {
    /// The position in the script, in bytes. The range starts with the comments
    /// before the statement, and ends before the separator.
    pub range: Range<usize>,
    /// The number of the batch from 0. `GO` starts a batch in SQL Server. Other
    /// dialects have one batch.
    pub batch: usize,
    /// How often the script runs the batch, from the number after `GO`.
    pub repeat: u32,
}

/// Divides a script into statements. A part without code gives no statement.
///
/// The body of a function, procedure, trigger, or event belongs to its `CREATE`
/// statement. In SQL Server, a statement with `DECLARE` continues to the end of
/// the batch, because the variables exist only in the same request.
#[must_use]
pub fn split_statements(dialect: Dialect, text: &str) -> Vec<Statement> {
    let tokens = tokenize(dialect, text);
    let parts = split_tokens(dialect, text, &tokens);
    parts.into_iter().map(|part| part.statement).collect()
}

/// Finds the statement at a position in the script, in bytes.
///
/// The end of the line after the separator belongs to the statement. A blank line
/// between two statements belongs to neither.
#[must_use]
pub fn statement_at(dialect: Dialect, text: &str, offset: usize) -> Option<Statement> {
    let statements = split_statements(dialect, text);
    let has_line_break =
        |range: Range<usize>| text.get(range).is_none_or(|between| between.contains('\n'));
    let next = statements.partition_point(|statement| statement.range.start <= offset);
    let before = next.checked_sub(1).map(|index| &statements[index]);
    before
        .filter(|before| offset <= before.range.end || !has_line_break(before.range.end..offset))
        .or_else(|| {
            let after = statements.get(next);
            after.filter(|after| !has_line_break(offset..after.range.start))
        })
        .cloned()
}

/// A statement with the positions of its tokens.
pub(crate) struct Part {
    pub statement: Statement,
    pub tokens: Range<usize>,
}

/// Divides the tokens of a script into statements.
pub(crate) fn split_tokens(dialect: Dialect, text: &str, tokens: &[Token]) -> Vec<Part> {
    let mut parts: Vec<Part> = Vec::new();
    let mut batch = 0;
    let mut batch_start = 0;
    let mut start = 0;
    let mut block = Block::new(dialect);
    for (index, token) in tokens.iter().enumerate() {
        let is_batch_end = is_batch_separator(text, token);
        let ends = match token.kind {
            TokenKind::Command => true,
            TokenKind::Separator => {
                is_batch_end
                    || !block.is_open()
                        && !next_code(tokens, index).is_some_and(|next| {
                            dialect == Dialect::SqlServer && next.is_word(text, "ELSE")
                        })
            }
            _ => false,
        };
        if !ends {
            block.read(text, tokens, index);
            continue;
        }
        parts.extend(part(text, tokens, start..index, batch));
        start = index + 1;
        block = Block::new(dialect);
        if is_batch_end {
            let count = text[token.range.clone()].split_whitespace().nth(1);
            let repeat = count.and_then(|count| count.parse().ok()).unwrap_or(1);
            for part in &mut parts[batch_start..] {
                part.statement.repeat = repeat;
            }
            batch += 1;
            batch_start = parts.len();
        }
    }
    parts.extend(part(text, tokens, start..tokens.len(), batch));
    parts
}

/// Returns the statement of the tokens, or `None` if they contain no code.
fn part(text: &str, tokens: &[Token], mut range: Range<usize>, batch: usize) -> Option<Part> {
    // A comment in the line of the previous separator describes the previous
    // statement.
    while let Some(previous) = range.start.checked_sub(1)
        && range.start < range.end
        && is_plain_comment(text, &tokens[range.start])
        && !text[tokens[previous].range.end..tokens[range.start].range.start].contains('\n')
    {
        range.start += 1;
    }
    let tokens_in_part = &tokens[range.clone()];
    if !tokens_in_part
        .iter()
        .any(|token| token.kind != TokenKind::Comment)
    {
        return None;
    }
    let first = tokens_in_part.first()?;
    let last = tokens_in_part.last()?;
    Some(Part {
        statement: Statement {
            range: first.range.start..last.range.end,
            batch,
            repeat: 1,
        },
        tokens: range,
    })
}

/// Reports whether the token is a comment that no server runs.
pub(crate) fn is_plain_comment(text: &str, token: &Token) -> bool {
    let comment = token.text(text);
    token.kind == TokenKind::Comment
        && !["/*!", "/*M!", "*/"]
            .iter()
            .any(|mark| comment.starts_with(mark))
}

fn is_batch_separator(text: &str, token: &Token) -> bool {
    let first = token.text(text).as_bytes()[0];
    token.kind == TokenKind::Separator && first.eq_ignore_ascii_case(&b'G')
}

/// Returns the first token after the index that is not a comment.
fn next_code(tokens: &[Token], index: usize) -> Option<&Token> {
    let after = tokens.get(index + 1..)?;
    after.iter().find(|token| token.kind != TokenKind::Comment)
}

/// The construct around a position, in which a semicolon ends no statement.
struct Block {
    dialect: Dialect,
    /// The statement creates or alters an object. The object is unknown before
    /// the word that tells the type.
    definition: Option<Option<&'static str>>,
    is_first: bool,
    depth: usize,
    /// The statement continues to the end of the batch.
    fills_batch: bool,
}

impl Block {
    fn new(dialect: Dialect) -> Self {
        Self {
            dialect,
            definition: None,
            is_first: true,
            depth: 0,
            fills_batch: false,
        }
    }

    fn is_open(&self) -> bool {
        self.fills_batch || self.depth > 0
    }

    /// Follows the constructs that the token opens and closes.
    fn read(&mut self, text: &str, tokens: &[Token], index: usize) {
        let token = &tokens[index];
        if token.kind == TokenKind::Comment {
            return;
        }
        let is_sql_server = self.dialect == Dialect::SqlServer;
        if self.is_first {
            self.is_first = false;
            let defines =
                token.is_word(text, "CREATE") || is_sql_server && token.is_word(text, "ALTER");
            self.definition = defines.then_some(None);
        } else if self.definition == Some(None) {
            let object = OBJECTS
                .into_iter()
                .find(|object| token.is_word(text, object));
            self.definition = object.map(Some).or(self.definition);
            self.fills_batch |= is_sql_server && self.has_body();
        }
        self.fills_batch |= is_sql_server && token.is_word(text, "DECLARE");
        if self.definition == Some(Some("RULE")) {
            if token.is_operator(text, "(") {
                self.depth += 1;
            } else if token.is_operator(text, ")") {
                self.depth = self.depth.saturating_sub(1);
            }
        }
        if token.kind != TokenKind::Keyword {
            return;
        }
        let next = next_code(tokens, index);
        let next_is = |words: &[&str]| next.is_some_and(|next| next.is_any(text, words));
        if token.is_word(text, "BEGIN") {
            let opens = match self.dialect {
                Dialect::MySql => self.depth > 0 || self.has_body() || next_is(&["NOT"]),
                Dialect::Postgres => next_is(&["ATOMIC"]),
                Dialect::Sqlite => self.has_body(),
                Dialect::SqlServer => {
                    !next_is(&BEGIN_WITHOUT_BLOCK)
                        && next.is_some_and(|next| next.kind != TokenKind::Separator)
                }
            };
            self.depth += usize::from(opens);
        } else if token.is_word(text, "CASE") && self.depth > 0 {
            // "END CASE" has one more "CASE".
            let is_end = index > 0 && tokens[index - 1].is_word(text, "END");
            self.depth += usize::from(!is_end);
        } else if token.is_word(text, "END") && !next_is(&END_WITHOUT_BLOCK) {
            self.depth = self.depth.saturating_sub(1);
        }
    }

    /// Reports whether the statement defines an object with statements in its body.
    fn has_body(&self) -> bool {
        matches!(
            self.definition,
            Some(Some(
                "PROCEDURE" | "PROC" | "FUNCTION" | "TRIGGER" | "EVENT"
            ))
        )
    }
}

#[cfg(test)]
#[path = "split_tests.rs"]
mod tests;
