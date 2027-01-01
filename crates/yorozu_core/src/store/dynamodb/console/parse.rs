//! Translates the text of a command into the operation for the server.
//!
//! A statement in PartiQL becomes the operation `ExecuteStatement`. The server receives no
//! comment, so a comment cannot hide a statement from the protection.

use std::ops::Range;

use serde_json::{Value, json};

use super::{
    super::{request::EXECUTE_STATEMENT, table::text_at},
    scan::{Command, Form, Kind, Token, commands},
    words::OPERATIONS,
};
use crate::{Data, SyntaxProblem};

/// An operation that the server can receive.
#[derive(Debug)]
pub(super) struct Parsed {
    /// The name as the API writes it.
    pub operation: String,
    /// An object.
    pub body: Value,
    /// The text of a statement that the user wrote without an operation.
    content: Option<Content>,
}

/// A part of a command without its comments.
#[derive(Debug, Default)]
struct Content {
    text: String,
    /// The positions in the content, each with its position in the text of the user.
    parts: Vec<(usize, usize)>,
}

impl Content {
    /// Reads the tokens of a command. A space replaces each comment, because a comment can
    /// separate two words.
    fn read<'a>(text: &str, tokens: impl Iterator<Item = &'a Token>) -> Self {
        let mut content = Self::default();
        let mut end: Option<usize> = None;
        for token in tokens {
            let start = end.unwrap_or(token.range.start);
            if token.kind == Kind::Comment {
                content.push(&text[start..token.range.start], start);
                content.push(" ", token.range.start);
            } else {
                content.push(&text[start..token.range.end], start);
            }
            end = Some(token.range.end);
        }
        content
    }

    fn push(&mut self, part: &str, source: usize) {
        self.parts.push((self.text.len(), source));
        self.text.push_str(part);
    }

    /// Returns the position in the text of the user.
    fn source(&self, position: usize) -> usize {
        let index = self.parts.partition_point(|(start, _)| *start <= position);
        let part = index.checked_sub(1).and_then(|index| self.parts.get(index));
        part.map_or(0, |(start, source)| source + position - start)
    }
}

impl Parsed {
    /// Returns whether the user wrote a statement without an operation.
    pub fn is_statement(&self) -> bool {
        self.content.is_some()
    }

    /// Returns the statement of the operation with its table and its words.
    pub fn statement(&self) -> Option<(&str, Command)> {
        if self.operation != EXECUTE_STATEMENT {
            return None;
        }
        let text = text_at(&self.body, "Statement");
        let command = commands(text).into_iter().next()?;
        (command.form == Form::Statement).then_some((text, command))
    }

    /// Returns the position in the text of the user for a line and a column of the statement.
    /// Both numbers start at 1, and a column is a character.
    pub fn position(&self, line: usize, column: usize) -> Option<usize> {
        let content = self.content.as_ref()?;
        let mut lines = content.text.split_inclusive('\n');
        let skipped = lines.by_ref().take(line.saturating_sub(1));
        let start: usize = skipped.map(str::len).sum();
        let line = lines.next().unwrap_or_default().trim_end();
        let mut characters = line.char_indices().skip(column.saturating_sub(1));
        let offset = characters.next().map_or(line.len(), |(offset, _)| offset);
        Some(content.source(start + offset))
    }
}

/// Reads the text of one command.
pub(super) fn parse(text: &str) -> Result<Parsed, SyntaxProblem> {
    let mut commands = commands(text).into_iter();
    let command = match (commands.next(), commands.next()) {
        (Some(command), None) => command,
        (Some(_), Some(second)) => {
            return Err(problem(
                "Another command starts here",
                second.tokens[0].range.clone(),
            ));
        }
        (None, _) => return Err(problem(START, 0..text.len())),
    };
    if let Some(open) = command.tokens.iter().find(|token| !token.is_closed) {
        let (message, length) = match open.kind {
            Kind::Comment => ("The comment has no end", 2),
            _ => ("The text has no quotation mark at its end", 1),
        };
        let start = open.range.start;
        return Err(problem(message, start..start + length));
    }
    match command.form {
        Form::Statement => statement(text, &command),
        Form::Operation => operation(text, &command),
        Form::Unknown => Err(problem(START, command.tokens[0].range.clone())),
    }
}

const START: &str = "A command starts with SELECT, INSERT, UPDATE, DELETE, or EXISTS, or with the \
                     name of an operation such as DescribeTable";

fn problem(message: &str, range: Range<usize>) -> SyntaxProblem {
    SyntaxProblem {
        message: message.to_owned(),
        range,
    }
}

fn statement(text: &str, command: &Command) -> Result<Parsed, SyntaxProblem> {
    if let Some(parameter) = command.words().find(|token| token.is_sign('?')) {
        return Err(problem(
            "Write a value in place of ?. For a binary value, use the operation ExecuteStatement \
             with the field Parameters",
            parameter.range.clone(),
        ));
    }
    let content = Content::read(text, command.tokens.iter());
    Ok(Parsed {
        operation: EXECUTE_STATEMENT.to_owned(),
        body: json!({ "Statement": content.text }),
        content: Some(content),
    })
}

fn operation(text: &str, command: &Command) -> Result<Parsed, SyntaxProblem> {
    let name = command.tokens[0].range.clone();
    let written = &text[name.clone()];
    let known = OPERATIONS
        .iter()
        .find(|known| known.eq_ignore_ascii_case(written));
    // The server can know a newer operation.
    if known.is_none() && !written.bytes().all(|byte| byte.is_ascii_alphanumeric()) {
        return Err(problem(START, name));
    }
    let mut body = command.tokens.iter().skip(1).peekable();
    while body.next_if(|token| token.kind == Kind::Comment).is_some() {}
    let body = match body.peek() {
        None => json!({}),
        Some(first) if first.is_sign('{') => object(&Content::read(text, body))?,
        Some(first) => {
            return Err(problem(
                "The body of an operation starts with {",
                first.range.clone(),
            ));
        }
    };
    Ok(Parsed {
        operation: known.map_or(written, |known| known).to_owned(),
        body,
        content: None,
    })
}

/// Reads an object of strict JSON.
fn object(content: &Content) -> Result<Value, SyntaxProblem> {
    let text = content.text.as_str();
    let error = match serde_json::from_str::<Value>(text) {
        Ok(value) => return Ok(value),
        Err(error) => error,
    };
    // The parser of the app explains most problems in its own words. It also accepts texts that
    // are not JSON.
    let problem = match Data::parse(text) {
        Err(problem) => problem,
        Ok(_) => {
            let mut lines = text.split_inclusive('\n');
            let skipped = lines.by_ref().take(error.line().saturating_sub(1));
            let line: usize = skipped.map(str::len).sum();
            let start = (line + error.column().saturating_sub(1)).min(text.len());
            let start = text.floor_char_boundary(start);
            let length = text[start..].chars().next().map_or(0, char::len_utf8);
            problem(
                "The body is not JSON. JSON needs double quotation marks around each name and \
                 each text, and it has no comma at the end of a list",
                start..start + length,
            )
        }
    };
    let start = content.source(problem.range.start);
    Err(SyntaxProblem {
        range: start..content.source(problem.range.end).max(start),
        ..problem
    })
}

#[cfg(test)]
mod tests;
