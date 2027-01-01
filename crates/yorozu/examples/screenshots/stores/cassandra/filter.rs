//! Examines the condition of the user like the real connection.

use yorozu_core::{Error, ServerError, SyntaxProblem};

use super::{
    cql::{Token, TokenKind, tokens},
    parser::{self, Selection},
};

const ONLY_CONDITION: &str = "Write only the condition. Yorozu adds the order and the limit.";
const FILTERING: &str = "To run the query anyway, add ALLOW FILTERING to the end of the \
                         condition. The server can then read the whole table.";

/// Checks a condition, and returns the end of the part before `ALLOW FILTERING`.
pub fn check(filter: &str) -> Result<Option<usize>, SyntaxProblem> {
    let tokens = tokens(filter);
    let problem = |token: &Token, message: &str| SyntaxProblem {
        message: message.to_owned(),
        range: token.range.clone(),
    };
    let is_word = |index: usize, word: &str| {
        let token = tokens.get(index);
        token.is_some_and(|token| filter[token.range.clone()].eq_ignore_ascii_case(word))
    };
    let mut open: Vec<(&Token, char)> = Vec::new();
    let mut end = None;
    for (index, token) in tokens.iter().enumerate() {
        let first = filter[token.range.clone()].chars().next();
        match token.kind {
            TokenKind::Open => {
                return Err(SyntaxProblem {
                    message: "The text has no end.".to_owned(),
                    range: token.range.start..token.range.start + 1,
                });
            }
            TokenKind::Comment => {
                return Err(problem(token, "A condition cannot contain a comment."));
            }
            TokenKind::Symbol => match first {
                Some(';') => {
                    return Err(problem(token, "A condition cannot contain a semicolon."));
                }
                Some('(') => open.push((token, ')')),
                Some('[') => open.push((token, ']')),
                Some('{') => open.push((token, '}')),
                Some(end @ (')' | ']' | '}'))
                    if open.pop().is_none_or(|(_, expected)| expected != end) =>
                {
                    return Err(problem(token, &format!("No part starts before {end}")));
                }
                _ => {}
            },
            TokenKind::Word => {
                let is_order = is_word(index, "order") || is_word(index, "group");
                if is_word(index, "limit") || is_order && is_word(index + 1, "by") {
                    return Err(problem(token, ONLY_CONDITION));
                }
                if index == 0 && is_word(index, "where") {
                    return Err(problem(token, "Write the condition without WHERE."));
                }
                if is_word(index, "allow") && is_word(index + 1, "filtering") {
                    if index + 2 < tokens.len() {
                        let message = "Write ALLOW FILTERING at the end of the condition.";
                        return Err(SyntaxProblem {
                            range: token.range.start..tokens[index + 1].range.end,
                            ..problem(token, message)
                        });
                    }
                    end = Some(token.range.start);
                }
            }
            TokenKind::Name | TokenKind::Text => {}
        }
    }
    match open.pop() {
        Some((token, end)) => Err(problem(token, &format!("The character {end} is missing."))),
        None => Ok(end),
    }
}

pub fn read(filter: &str) -> Result<Selection, Error> {
    let end = check(filter).map_err(Error::Syntax)?;
    let restriction = &filter[..end.unwrap_or(filter.len())];
    let restrictions = parser::read_condition(restriction).map_err(Error::Syntax)?;
    Ok(Selection {
        restrictions,
        order: Vec::new(),
        allows_filtering: end.is_some(),
    })
}

/// Adds the proposal of Yorozu for a condition that reads the whole table.
pub fn explain(error: Error) -> Error {
    match error {
        Error::Server(error) if error.message.contains("ALLOW FILTERING") => {
            Error::Server(ServerError {
                detail: Some(FILTERING.to_owned()),
                ..error
            })
        }
        error => error,
    }
}
