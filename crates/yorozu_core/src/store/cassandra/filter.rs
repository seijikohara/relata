//! Examines the condition of the user, which is the text after `WHERE`.

use super::{
    failure::SYNTAX,
    request::Read,
    tokens::{Token, TokenKind, tokens},
};
use crate::{Error, ServerError, SyntaxProblem};

/// The explanation for a part of a statement after the condition.
const ONLY_CONDITION: &str = "Write only the condition. Yorozu adds the order and the limit.";
/// The explanation for a server that needs the permission to read every row.
const FILTERING: &str = "To run the query anyway, add ALLOW FILTERING to the end of the \
                         condition. The server can then read the whole table.";

/// A condition that [`read`] accepted. It cannot end the statement or start another one.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) struct Condition<'a> {
    restriction: &'a str,
    /// Where the restriction starts in the text of the user, in bytes.
    start: usize,
    allows_filtering: bool,
}

impl<'a> Condition<'a> {
    /// Returns the condition without `ALLOW FILTERING`. An empty text selects everything.
    pub fn restriction(&self) -> &'a str {
        self.restriction
    }

    /// Returns whether the server can read rows that do not fit the condition.
    pub fn allows_filtering(&self) -> bool {
        self.allows_filtering
    }
}

/// Reads the condition of the user.
pub(super) fn read(filter: &str) -> Result<Condition<'_>, SyntaxProblem> {
    let tokens = tokens(filter);
    check(filter, &tokens)?;
    let is_word = |index: usize, word| {
        let token = tokens.get(index);
        token.is_some_and(|token| token.is_word(filter, word))
    };
    let mut content = tokens.as_slice();
    for index in 0..tokens.len() {
        if is_word(index, "allow") && is_word(index + 1, "filtering") {
            if index + 2 < tokens.len() {
                let range = tokens[index].range.start..tokens[index + 1].range.end;
                return Err(SyntaxProblem {
                    message: "Write ALLOW FILTERING at the end of the condition.".to_owned(),
                    range,
                });
            }
            content = &tokens[..index];
        }
    }
    let (start, end) = match content {
        [] => (0, 0),
        [first, ..] => (
            first.range.start,
            content.last().map_or(0, |last| last.range.end),
        ),
    };
    Ok(Condition {
        restriction: &filter[start..end],
        start,
        allows_filtering: content.len() < tokens.len(),
    })
}

/// Refuses a text that is not one condition.
fn check(filter: &str, tokens: &[Token]) -> Result<(), SyntaxProblem> {
    let problem = |token: &Token, message: &str| SyntaxProblem {
        message: message.to_owned(),
        range: token.range.clone(),
    };
    let is_word = |index: usize, word| {
        let token: Option<&Token> = tokens.get(index);
        token.is_some_and(|token| token.is_word(filter, word))
    };
    let mut open: Vec<(&Token, char)> = Vec::new();
    for (index, token) in tokens.iter().enumerate() {
        match token.kind {
            TokenKind::Open => {
                let end = token.range.start + 1;
                return Err(SyntaxProblem {
                    message: "The text has no end.".to_owned(),
                    range: token.range.start..end,
                });
            }
            TokenKind::Comment => {
                return Err(problem(token, "A condition cannot contain a comment."));
            }
            TokenKind::Symbol => match filter[token.range.clone()].chars().next() {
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
                let is_end = is_word(index, "limit")
                    || (is_word(index, "order") || is_word(index, "group"))
                        && is_word(index + 1, "by")
                    || is_word(index, "per") && is_word(index + 1, "partition");
                if is_end {
                    return Err(problem(token, ONLY_CONDITION));
                }
                if index == 0 && is_word(index, "where") {
                    return Err(problem(token, "Write the condition without WHERE."));
                }
            }
            TokenKind::Name | TokenKind::Text => {}
        }
    }
    match open.pop() {
        Some((token, end)) => Err(problem(token, &format!("The character {end} is missing."))),
        None => Ok(()),
    }
}

/// Explains why the server rejected a condition. A position in the statement becomes a
/// position in the text of the user.
pub(super) fn explain(error: Error, read: &Read, filter: &str, condition: &Condition<'_>) -> Error {
    let Error::Server(error) = error else {
        return error;
    };
    if let Some((position, message)) = locate(read.text(), &error) {
        let start = read.condition();
        // The server can find a mistake at the end of the condition in the text behind it.
        let position = position.clamp(start, start + condition.restriction.len());
        let position = position - start + condition.start;
        let length = filter[position..].chars().next().map_or(0, char::len_utf8);
        return Error::Syntax(SyntaxProblem {
            message: message.to_owned(),
            range: position..position + length,
        });
    }
    let needs_filtering = error.message.contains("ALLOW FILTERING");
    Error::Server(ServerError {
        detail: match needs_filtering {
            true => Some(FILTERING.to_owned()),
            false => error.detail,
        },
        ..error
    })
}

/// Returns the position of a syntax error in a statement, in bytes, and the explanation
/// without the position. The server writes `line 1:14` before the explanation.
pub(super) fn locate<'a>(statement: &str, error: &'a ServerError) -> Option<(usize, &'a str)> {
    if error.code != SYNTAX {
        return None;
    }
    let rest = error.message.strip_prefix("line ")?;
    let (position, message) = rest.split_once(' ')?;
    let (line, column) = position.split_once(':')?;
    let (line, column): (usize, usize) = (line.parse().ok()?, column.parse().ok()?);
    let lines = statement.split_inclusive('\n');
    let start = lines.take(line.checked_sub(1)?).map(str::len).sum();
    // The server counts the units of UTF-16.
    let mut units = 0;
    let end = statement[start..].char_indices().find(|(_, character)| {
        let is_found = units >= column;
        units += character.len_utf16();
        is_found
    });
    let offset = end.map_or(statement.len() - start, |(offset, _)| offset);
    Some((start + offset, message))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        Direction,
        store::{Place, PlaceKind},
    };

    fn problem(filter: &str) -> (String, &str) {
        let problem = read(filter).expect_err(filter);
        (problem.message, &filter[problem.range])
    }

    #[test]
    fn a_condition_can_allow_filtering() {
        for (filter, restriction, allows_filtering) in [
            ("", "", false),
            ("  id = 1\n", "id = 1", false),
            ("a = 'ORDER BY;' ", "a = 'ORDER BY;'", false),
            ("a = 1 allow\n filtering ", "a = 1", true),
            ("ALLOW FILTERING", "", true),
            ("a = 'ALLOW FILTERING'", "a = 'ALLOW FILTERING'", false),
            (
                "(a, b) > (1, 2) AND m = {'a': [1]}",
                "(a, b) > (1, 2) AND m = {'a': [1]}",
                false,
            ),
            (
                "\"limit\" = $$--$$ AND \"order\" = 2",
                "\"limit\" = $$--$$ AND \"order\" = 2",
                false,
            ),
        ] {
            let condition = read(filter).unwrap();
            assert_eq!(condition.restriction(), restriction);
            assert_eq!(condition.allows_filtering(), allows_filtering, "{filter}");
        }
    }

    #[test]
    fn a_condition_cannot_leave_its_place() {
        for (filter, part) in [
            ("a = 1; DROP TABLE b", ";"),
            ("a = 1 -- x", "-- x"),
            ("a = 1 // x", "// x"),
            ("a = 1 /* x */", "/* x */"),
            ("a = 'x", "'"),
            ("a = \"x", "\""),
            ("a = $$x", "$"),
            ("a IN (1, 2", "("),
            ("a = 1)", ")"),
            ("a = [1)", ")"),
            ("a = 1 ORDER BY b", "ORDER"),
            ("a = 1 limit 5", "limit"),
            ("a = 1 PER PARTITION LIMIT 5", "PER"),
            ("a = 1 GROUP BY b", "GROUP"),
            ("WHERE a = 1", "WHERE"),
            ("a = 1 ALLOW FILTERING AND b = 2", "ALLOW FILTERING"),
        ] {
            assert_eq!(problem(filter).1, part, "{filter}");
        }
    }

    #[test]
    fn a_syntax_error_has_a_position_in_the_condition() {
        let place = Place::new(PlaceKind::Table, ["shop", "orders"]);
        let filter = "  a = '😀'\n  AND = 2";
        let condition = read(filter).unwrap();
        let sort = [("b".to_owned(), Direction::Descending)];
        let read = Read::rows(&place, &condition, &sort, 10);
        assert_eq!(
            read.text(),
            "SELECT * FROM shop.orders WHERE a = '😀'\n  AND = 2 ORDER BY b DESC"
        );
        let explain = |message: &str| {
            let error = Error::Server(ServerError {
                code: "2000".to_owned(),
                message: message.to_owned(),
                ..ServerError::default()
            });
            match explain(error, &read, filter, &condition) {
                Error::Syntax(problem) => (problem.message, problem.range.start),
                error => panic!("{error:?}"),
            }
        };
        let equal = filter.rfind('=').unwrap();
        let text = "no viable alternative at input '='";
        assert_eq!(
            explain(&format!("line 2:6 {text}")),
            (text.to_owned(), equal)
        );
        // Behind the emoji, which has two units.
        let end = filter.find('\n').unwrap();
        assert_eq!(explain("line 1:40 x").1, end);
        assert_eq!(explain("line 2:12 x").1, filter.len());
        assert_eq!(explain("line 9:9 x").1, filter.len());
    }

    #[test]
    fn a_refused_filter_has_a_proposal() {
        let place = Place::new(PlaceKind::Table, ["shop", "orders"]);
        let condition = read("a = 1").unwrap();
        let error = Error::Server(ServerError {
            message: "Cannot execute this query. Use ALLOW FILTERING".to_owned(),
            ..ServerError::default()
        });
        let error = explain(error, &Read::count(&place, &condition), "a = 1", &condition);
        assert!(
            error.to_string().contains("end of the condition"),
            "{error}"
        );
    }
}
