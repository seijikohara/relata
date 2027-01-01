//! Writes the parts of a statement in PartiQL, and checks the condition of the user.

use std::ops::Range;

use super::{Place, failure, value::BINARY_SET};
use crate::{Data, Direction, Error, ServerError, SyntaxProblem};

/// The sign for a value that a statement cannot contain.
const PARAMETER: char = '?';
/// The brackets of a condition. The longer ones enclose a set.
const BRACKETS: [(&str, &str); 4] = [("<<", ">>"), ("(", ")"), ("[", "]"), ("{", "}")];

/// Writes a name between quotation marks.
pub(super) fn name(name: &str) -> String {
    format!("\"{}\"", name.replace('"', "\"\""))
}

/// Writes the name of a table, or of an index with its table.
pub(super) fn source(place: &Place) -> String {
    let names: Vec<String> = place.path.iter().map(|part| name(part)).collect();
    names.join(".")
}

/// Writes a value. The language has no form for a binary value, so a parameter replaces it.
pub(super) fn literal(data: &Data) -> String {
    match data {
        Data::Null => "NULL".to_owned(),
        Data::Bool(value) => if *value { "TRUE" } else { "FALSE" }.to_owned(),
        Data::Number(number) => number.clone(),
        Data::Text(text) => format!("'{}'", text.replace('\'', "''")),
        Data::Array(parts) => format!("[{}]", literals(parts)),
        Data::Object(fields) => {
            let fields = fields
                .iter()
                .map(|(name, value)| format!("'{}': {}", name.replace('\'', "''"), literal(value)));
            format!("{{{}}}", fields.collect::<Vec<_>>().join(", "))
        }
        Data::Typed(typed) => match typed.arguments.as_slice() {
            [Data::Array(parts)] if typed.name != BINARY_SET => format!("<<{}>>", literals(parts)),
            _ => PARAMETER.to_string(),
        },
        // No item contains a part of a graph.
        Data::Node(_) | Data::Relationship(_) | Data::Path(_) => PARAMETER.to_string(),
    }
}

fn literals(parts: &[Data]) -> String {
    let parts: Vec<String> = parts.iter().map(literal).collect();
    parts.join(", ")
}

/// Returns whether a statement contains a parameter outside of its texts and its names.
pub(super) fn has_parameter(statement: &str) -> bool {
    let mut quote = None;
    statement.chars().any(|character| {
        match quote {
            Some(end) if character == end => quote = None,
            None if matches!(character, '\'' | '"') => quote = Some(character),
            _ => {}
        }
        quote.is_none() && character == PARAMETER
    })
}

/// Writes the condition for an attribute. Without a value, the attribute must be missing.
pub(super) fn condition(attribute: &str, value: Option<&Data>) -> String {
    let attribute = name(attribute);
    match value {
        None => format!("{attribute} IS MISSING"),
        Some(Data::Null) => format!("{attribute} IS NULL"),
        Some(value) => format!("{attribute} = {}", literal(value)),
    }
}

/// A statement that reads the items of a condition.
#[derive(Debug)]
pub(super) struct Selection {
    pub text: String,
    /// The part of the text that the user wrote.
    condition: Range<usize>,
}

impl Selection {
    /// Explains why the server rejected the statement. A position in the statement becomes a
    /// position in `filter`, the text of the user. Another position explains nothing to the
    /// user, who does not see the statement.
    pub fn explain(&self, error: Error, filter: &str) -> Error {
        let Error::Server(error) = error else {
            return error;
        };
        let Some((line, column)) = failure::location(&error.message) else {
            return Error::Server(error);
        };
        let message = failure::without_location(&error.message);
        let position = failure::offset(&self.text, line, column);
        // The server finds a missing part at the end of the condition.
        let is_inside = (self.condition.start..=self.condition.end).contains(&position);
        if self.condition.is_empty() || !is_inside {
            return Error::Server(ServerError { message, ..error });
        }
        let spaces = filter.len() - filter.trim_start().len();
        let start = position - self.condition.start + spaces;
        let length = self.text[position..self.condition.end].chars().next();
        Error::Syntax(SyntaxProblem {
            message: message.trim_end_matches('.').to_owned(),
            range: start..start + length.map_or(0, char::len_utf8),
        })
    }
}

/// Writes the statement that reads the items of a condition. Without an attribute, the result
/// has the complete items.
pub(super) fn select(
    place: &Place,
    attribute: Option<&str>,
    filter: &str,
    sort: &[(String, Direction)],
) -> Selection {
    let attribute = attribute.map_or_else(|| "*".to_owned(), name);
    let mut text = format!("SELECT {attribute} FROM {}", source(place));
    let filter = filter.trim();
    if !filter.is_empty() {
        text.push_str(" WHERE ");
        text.push_str(filter);
    }
    let condition = text.len() - filter.len()..text.len();
    let order: Vec<String> = sort
        .iter()
        .map(|(attribute, direction)| match direction {
            Direction::Ascending => name(attribute),
            Direction::Descending => format!("{} DESC", name(attribute)),
        })
        .collect();
    if !order.is_empty() {
        text.push_str(" ORDER BY ");
        text.push_str(&order.join(", "));
    }
    Selection { text, condition }
}

/// Checks the quotation marks and the brackets of a condition. The server checks the rest.
///
/// A semicolon or a comment could hide the end of the statement, so the condition cannot
/// contain them.
pub(super) fn check(text: &str) -> Result<(), SyntaxProblem> {
    let problem = |message: String, start: usize, length: usize| SyntaxProblem {
        message,
        range: start..start + length,
    };
    let mut open: Vec<(usize, &str, &str)> = Vec::new();
    let mut position = 0;
    while let Some(first) = text[position..].chars().next() {
        let rest = &text[position..];
        if matches!(first, '\'' | '"') {
            // Two quotation marks inside of a text stand for one. They end the text and start
            // the next one, so they need no rule.
            let Some(end) = rest[1..].find(first) else {
                let message = "The text has no quotation mark at its end";
                return Err(problem(message.to_owned(), position, 1));
            };
            position += end + 2;
            continue;
        }
        if first == ';' {
            let message = "A condition is a part of one statement. Remove the semicolon";
            return Err(problem(message.to_owned(), position, 1));
        }
        if rest.starts_with("--") || rest.starts_with("/*") {
            let message = "A condition cannot contain a comment";
            return Err(problem(message.to_owned(), position, 2));
        }
        if let Some((start, end)) = BRACKETS.iter().find(|(start, _)| rest.starts_with(start)) {
            open.push((position, start, end));
            position += start.len();
            continue;
        }
        // Two signs such as `a >> b` have a meaning only after the start of a set.
        let expected = open.last().map(|(_, _, end)| *end);
        if let Some((_, end)) = BRACKETS.iter().find(|(_, end)| rest.starts_with(end)) {
            if expected != Some(*end) {
                let message = match expected {
                    Some(expected) => format!("{expected} is missing before {end}"),
                    None => format!("{end} has no start"),
                };
                return Err(problem(message, position, end.len()));
            }
            open.pop();
            position += end.len();
            continue;
        }
        position += first.len_utf8();
    }
    match open.pop() {
        Some((position, start, end)) => Err(problem(
            format!("{start} has no {end}"),
            position,
            start.len(),
        )),
        None => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::PlaceKind;

    #[test]
    fn a_value_has_the_form_of_the_documentation() {
        let value = Data::parse(
            r#"{"it's": ["it's", 1.50, true, false, null], "s": StringSet(["a", "b'"]),
                "n": NumberSet([1, 2]), "b": Binary("AA=="), "bs": [BinarySet(["AA=="])]}"#,
        )
        .unwrap();
        assert_eq!(
            literal(&value),
            "{'it''s': ['it''s', 1.50, TRUE, FALSE, NULL], 's': <<'a', 'b'''>>, 'n': <<1, 2>>, \
             'b': ?, 'bs': [?]}"
        );
        assert!(has_parameter(&literal(&value)));
        assert!(!has_parameter("\"a?\" = 'it''s ?'"));
    }

    #[test]
    fn a_condition_describes_one_attribute() {
        assert_eq!(condition("a\"b", None), r#""a""b" IS MISSING"#);
        assert_eq!(condition("a", Some(&Data::Null)), r#""a" IS NULL"#);
        assert_eq!(condition("a", Some(&Data::text("x"))), r#""a" = 'x'"#);
    }

    #[test]
    fn a_statement_reads_a_table_or_an_index() {
        let table = Place::new(PlaceKind::Table, ["my.orders"]);
        let index = Place::new(PlaceKind::SecondaryIndex, ["orders", "by-status"]);
        assert_eq!(
            select(&table, None, " ", &[]).text,
            r#"SELECT * FROM "my.orders""#
        );
        let sort = [
            ("a".to_owned(), Direction::Descending),
            ("b".to_owned(), Direction::Ascending),
        ];
        assert_eq!(
            select(&index, None, " \"id\" = '1'\n", &sort).text,
            r#"SELECT * FROM "orders"."by-status" WHERE "id" = '1' ORDER BY "a" DESC, "b""#
        );
        assert_eq!(
            select(&table, Some("id"), "total > 1", &[]).text,
            r#"SELECT "id" FROM "my.orders" WHERE total > 1"#
        );
    }

    #[test]
    fn a_position_of_the_server_belongs_to_the_text_of_the_user() {
        let table = Place::new(PlaceKind::Table, ["注文"]);
        let sort = [("b".to_owned(), Direction::Ascending)];
        let explain = |filter: &str, sort: &[(String, Direction)], line, column| {
            let error = Error::Server(ServerError {
                code: "ValidationException".to_owned(),
                message: format!("Unexpected word at line {line}, column {column}."),
                ..ServerError::default()
            });
            match select(&table, None, filter, sort).explain(error, filter) {
                Error::Syntax(problem) => {
                    assert_eq!(problem.message, "Unexpected word");
                    Some(problem.range)
                }
                Error::Server(error) => {
                    assert_eq!(error.message, "Unexpected word.");
                    None
                }
                error => panic!("{error:?}"),
            }
        };
        // The condition starts after the 25 characters of `SELECT * FROM "注文" WHERE `.
        assert_eq!(explain("a = = 1", &[], 1, 30), Some(4..5));
        assert_eq!(explain("  a = = 1", &[], 1, 30), Some(6..7));
        assert_eq!(explain("a = 1\nAND = 2", &[], 2, 5), Some(10..11));
        assert_eq!(explain("a =", &[], 1, 29), Some(3..3));
        assert_eq!(explain("a = ", &[], 1, 29), Some(3..3));
        for (filter, sort, column) in [
            ("a = 1", &[][..], 15),
            ("a = 1", &sort, 32),
            (" ", &sort, 20),
            ("", &[], 19),
        ] {
            assert_eq!(explain(filter, sort, 1, column), None, "{filter} {column}");
        }
    }

    #[test]
    fn a_complete_condition_passes() {
        for text in [
            "",
            "\"id\" = '42'",
            "a = 'it''s; -- /* (' AND \"b\"\"(\" > 1",
            "a IN [1, 2] AND (b = {'c': <<1, 2>>} OR NOT contains(d, 'x'))",
            "a < 1 AND b > 2 AND c <> 3 AND d >= -1",
            "注文 = '品'",
        ] {
            assert_eq!(check(text), Ok(()), "{text}");
        }
    }

    #[test]
    fn a_part_without_its_end_has_a_position() {
        for (text, start, part) in [
            ("a = 'x", 4, "quotation mark"),
            ("a = 'it's'", 9, "quotation mark"),
            ("\"a = 1", 0, "quotation mark"),
            ("(a = 1", 0, "( has no )"),
            ("a = 1)", 5, ") has no start"),
            ("a IN [1, 2)", 10, "] is missing"),
            ("a = <<1, 2", 4, "<< has no >>"),
            ("a = {'b': 1", 4, "{ has no }"),
            ("a = 1; DELETE FROM b", 5, "semicolon"),
            ("a = 1 -- b", 6, "comment"),
            ("品 = 1 /* b */", 8, "comment"),
        ] {
            let problem = check(text).unwrap_err();
            assert_eq!(problem.range.start, start, "{text}: {problem}");
            assert!(problem.message.contains(part), "{text}: {problem}");
        }
    }
}
