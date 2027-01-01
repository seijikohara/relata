//! Finds the commands in a text, and their parts.

use std::{iter::successors, ops::Range};

use super::words::STATEMENTS;

/// The words before the name of a table.
pub(super) const SOURCES: [&str; 3] = ["FROM", "INTO", "UPDATE"];
/// The sign for a comment until the end of the line.
const LINE_COMMENT: &str = "--";

/// The kind of a [`Token`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Kind {
    /// A keyword, a name without quotation marks, or a number.
    Word,
    /// A name between quotation marks in PartiQL.
    Name,
    /// A text of PartiQL, or a text of JSON.
    Text,
    Comment,
    /// Another character.
    Sign(char),
}

/// A part of a command. Spaces are no parts.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Token {
    pub kind: Kind,
    /// The position in bytes.
    pub range: Range<usize>,
    /// Whether the end of the text, of the name, or of the comment is there.
    pub is_closed: bool,
}

impl Token {
    /// Returns whether the token is a keyword, in any case.
    pub fn is(&self, text: &str, keyword: &str) -> bool {
        self.kind == Kind::Word && text[self.range.clone()].eq_ignore_ascii_case(keyword)
    }

    pub fn is_sign(&self, sign: char) -> bool {
        self.kind == Kind::Sign(sign)
    }

    /// Returns whether the token ends with its line.
    pub fn is_line_comment(&self, text: &str) -> bool {
        self.kind == Kind::Comment && text[self.range.clone()].starts_with(LINE_COMMENT)
    }
}

/// The form of a [`Command`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Form {
    /// A statement in PartiQL. It ends before a semicolon.
    Statement,
    /// The name of an operation, and a body in JSON. It ends with the body.
    Operation,
    /// A text that starts with a sign.
    Unknown,
}

/// A command with its comments. The complete comments at the end are missing.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Command {
    pub form: Form,
    /// The list has at least one element.
    pub tokens: Vec<Token>,
}

impl Command {
    pub fn range(&self) -> Range<usize> {
        let end = self.tokens.last().map_or(0, |last| last.range.end);
        self.tokens.first().map_or(0, |first| first.range.start)..end
    }

    /// Returns the tokens without the comments.
    pub fn words(&self) -> impl Iterator<Item = &Token> + Clone {
        let tokens = self.tokens.iter();
        tokens.filter(|token| token.kind != Kind::Comment)
    }

    /// Returns the name of the first table in a statement.
    pub fn table(&self, text: &str) -> Option<String> {
        let mut words = self.words();
        words.find(|token| SOURCES.iter().any(|word| token.is(text, word)))?;
        words.next().and_then(|token| name(text, token))
    }
}

/// Returns a name without its quotation marks.
pub(super) fn name(text: &str, token: &Token) -> Option<String> {
    let whole = &text[token.range.clone()];
    match token.kind {
        Kind::Word => Some(whole.to_owned()),
        Kind::Name if token.is_closed => Some(whole[1..whole.len() - 1].replace("\"\"", "\"")),
        _ => None,
    }
}

/// Where a scan is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum State {
    /// A new command can start.
    Between,
    /// After the name of an operation. The body can follow.
    Named,
    /// In a body, with the number of the open objects.
    Body(usize),
    /// In a text that continues until a semicolon.
    Open,
}

/// The result of a scan.
#[derive(Debug)]
pub(super) struct Script {
    /// The comments at the end of a command belong to it.
    pub commands: Vec<Command>,
    /// The last part of the text, which can be a comment between two commands.
    pub last: Option<Token>,
    pub state: State,
}

/// Finds the commands.
pub(super) fn commands(text: &str) -> Vec<Command> {
    let mut commands = scan(text).commands;
    for command in &mut commands {
        let tokens = &mut command.tokens;
        while tokens
            .pop_if(|last| last.kind == Kind::Comment && last.is_closed)
            .is_some()
        {}
    }
    commands
}

/// Splits a text into its commands.
pub(super) fn scan(text: &str) -> Script {
    let mut commands: Vec<Command> = Vec::new();
    let mut state = State::Between;
    let mut last: Option<Token> = None;
    // The end of the last name of an operation.
    let mut name_end = 0;
    let mut position = 0;
    while let Some(token) = token_after(text, position, matches!(state, State::Body(_))) {
        position = token.range.end;
        last = Some(token.clone());
        let is_comment = token.kind == Kind::Comment;
        if state == State::Named && !is_comment && !token.is_sign('{') {
            // Another text on the line of the name is a mistake, so it belongs to the command.
            state = match text[name_end..token.range.start].contains('\n') {
                true => State::Between,
                false => State::Open,
            };
        }
        if state == State::Between {
            if is_comment || token.is_sign(';') {
                continue;
            }
            let is_statement = STATEMENTS.iter().any(|word| token.is(text, word));
            let form = match token.kind {
                Kind::Word if is_statement => Form::Statement,
                Kind::Word => Form::Operation,
                _ => Form::Unknown,
            };
            name_end = token.range.end;
            state = match form {
                Form::Operation => State::Named,
                Form::Statement | Form::Unknown => State::Open,
            };
            commands.push(Command {
                form,
                tokens: vec![token],
            });
            continue;
        }
        state = match state {
            State::Open if token.is_sign(';') => {
                state = State::Between;
                continue;
            }
            State::Named if token.is_sign('{') => State::Body(1),
            State::Body(depth) if token.is_sign('{') => State::Body(depth + 1),
            State::Body(1) if token.is_sign('}') => State::Between,
            State::Body(depth) if token.is_sign('}') => State::Body(depth - 1),
            state => state,
        };
        if let Some(command) = commands.last_mut() {
            command.tokens.push(token);
        }
    }
    Script {
        commands,
        last,
        state,
    }
}

/// Splits a statement or an expression into its parts.
pub(super) fn tokens(text: &str) -> Vec<Token> {
    let first = token_after(text, 0, false);
    successors(first, |token| token_after(text, token.range.end, false)).collect()
}

/// Reads the next part. JSON has other rules for quotation marks than PartiQL.
fn token_after(text: &str, position: usize, is_json: bool) -> Option<Token> {
    let rest = text[position..].trim_start();
    let first = rest.chars().next()?;
    let start = text.len() - rest.len();
    let (kind, end) = if rest.starts_with(LINE_COMMENT) {
        let end = rest.find('\n').unwrap_or(rest.len());
        (Kind::Comment, Some(end))
    } else if let Some(comment) = rest.strip_prefix("/*") {
        let end = comment.find("*/").map(|end| end + "/**/".len());
        (Kind::Comment, end)
    } else if is_json && first == '"' {
        (Kind::Text, json_end(rest))
    } else if !is_json && matches!(first, '\'' | '"') {
        let kind = match first {
            '"' => Kind::Name,
            _ => Kind::Text,
        };
        (kind, quote_end(rest, first))
    } else if is_word(first) {
        let end = rest.find(|character| !is_word(character));
        (Kind::Word, Some(end.unwrap_or(rest.len())))
    } else {
        (Kind::Sign(first), Some(first.len_utf8()))
    };
    Some(Token {
        kind,
        range: start..start + end.unwrap_or(rest.len()),
        is_closed: end.is_some(),
    })
}

pub(super) fn is_word(character: char) -> bool {
    character.is_alphanumeric() || character == '_'
}

/// Returns the end of a text or of a name in PartiQL. Two quotation marks together are a part of
/// it, and a backslash has no meaning.
fn quote_end(rest: &str, quote: char) -> Option<usize> {
    let mut end = 1;
    loop {
        end += rest[end..].find(quote)? + 1;
        if !rest[end..].starts_with(quote) {
            return Some(end);
        }
        end += 1;
    }
}

/// Returns the end of a text in JSON.
fn json_end(rest: &str) -> Option<usize> {
    let mut is_escaped = false;
    for (index, character) in rest.char_indices().skip(1) {
        match character {
            _ if is_escaped => is_escaped = false,
            '\\' => is_escaped = true,
            '"' => return Some(index + 1),
            _ => {}
        }
    }
    None
}

/// Returns whether a statement certainly only reads: it starts with `SELECT`, and no other
/// statement can hide in it.
///
/// A comment is not certain, because the server could find another end of it.
pub(in super::super) fn is_selection(statement: &str) -> bool {
    let tokens = tokens(statement);
    // The server can ignore a semicolon at the end.
    let end = tokens.len() - usize::from(tokens.last().is_some_and(|last| last.is_sign(';')));
    let is_certain =
        |token: &Token| token.kind != Kind::Comment && !token.is_sign(';') && token.is_closed;
    let first = tokens.first();
    first.is_some_and(|first| first.is(statement, "SELECT")) && tokens[..end].iter().all(is_certain)
}

/// Finds the commands for a selection. An empty selection gives the command at the cursor. The
/// end of the line after a command belongs to it.
pub(super) fn selected(text: &str, selection: Range<usize>) -> Vec<Range<usize>> {
    if !selection.is_empty() {
        let part = text.get(selection.clone()).unwrap_or_default();
        let ranges = commands(part).into_iter().map(|command| command.range());
        return ranges
            .map(|range| range.start + selection.start..range.end + selection.start)
            .collect();
    }
    let cursor = text.floor_char_boundary(selection.start);
    let ranges: Vec<_> = commands(text).iter().map(Command::range).collect();
    let has_line_break = |range: Range<usize>| text[range].contains('\n');
    let next = ranges.partition_point(|range| range.start <= cursor);
    let before = next.checked_sub(1).map(|index| &ranges[index]);
    let found = before
        .filter(|range| cursor <= range.end || !has_line_break(range.end..cursor))
        .or_else(|| {
            let after = ranges.get(next);
            after.filter(|range| !has_line_break(cursor..range.start))
        });
    found.cloned().into_iter().collect()
}

#[cfg(test)]
mod tests;
