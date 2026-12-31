//! Reads the condition of the user.

use super::json;
use crate::{Data, SyntaxProblem};

/// Creates the query for a condition: JSON in the language of the server, or a text in the
/// language of Lucene. An empty text has no query.
pub(super) fn query(filter: &str) -> Result<Option<Data>, SyntaxProblem> {
    let text = filter.trim();
    if text.is_empty() {
        return Ok(None);
    }
    if text.starts_with('{') {
        let query = Data::parse(filter)?;
        return match json::problem(&query) {
            None => Ok(Some(query)),
            Some(message) => Err(SyntaxProblem {
                message,
                range: 0..filter.len(),
            }),
        };
    }
    check(filter)?;
    let rules = json::object([("query", Data::text(text))]);
    Ok(Some(json::object([("query_string", rules)])))
}

/// Checks the quotation marks and the brackets of a text for Lucene. The server checks the
/// rest.
fn check(text: &str) -> Result<(), SyntaxProblem> {
    let problem = |message: &str, position: usize| SyntaxProblem {
        message: message.to_owned(),
        range: position..position + 1,
    };
    let mut open = Vec::new();
    let mut characters = text.char_indices();
    while let Some((position, character)) = characters.next() {
        // The next character of the same kind ends the part. Every other one is a text.
        let (ends, message): (&[char], &str) = match character {
            '\\' => {
                characters.next();
                continue;
            }
            '(' => {
                open.push(position);
                continue;
            }
            ')' => {
                if open.pop().is_none() {
                    return Err(problem("The parenthesis has no start", position));
                }
                continue;
            }
            '"' => (&['"'], "The text has no quotation mark at its end"),
            '/' => (
                &['/'],
                "The regular expression has no slash at its end. Write \\/ for a slash",
            ),
            '[' | '{' => (&[']', '}'], "The range has no bracket at its end"),
            _ => continue,
        };
        let is_closed = loop {
            match characters.next() {
                Some((_, '\\')) => {
                    characters.next();
                }
                Some((_, character)) if ends.contains(&character) => break true,
                Some(_) => {}
                None => break false,
            }
        };
        if !is_closed {
            return Err(problem(message, position));
        }
    }
    match open.pop() {
        None => Ok(()),
        Some(position) => Err(problem("The parenthesis has no end", position)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_condition_has_two_languages() {
        assert_eq!(query("  \n"), Ok(None));
        let text = |filter| query(filter).unwrap().unwrap().to_text();
        assert_eq!(
            text(" status:open AND total:>100 "),
            r#"{"query_string": {"query": "status:open AND total:>100"}}"#
        );
        assert_eq!(
            text(" {term: {status: 'open'}}"),
            r#"{"term": {"status": "open"}}"#
        );
    }

    #[test]
    fn a_wrong_condition_has_a_position() {
        for (filter, part) in [
            ("{\"term\": }", "}"),
            ("a:(b OR (c)", "("),
            ("a:b) AND c", ")"),
            ("名前:\"b", "\""),
            ("path:/usr", "/"),
            ("total:[1 TO 5", "["),
        ] {
            let problem = query(filter).unwrap_err();
            assert_eq!(&filter[problem.range], part, "{}", problem.message);
        }
        assert!(query("{at: Date(\"2026-12-31\")}").is_err());
        assert!(query("{} {}").is_err());
    }

    #[test]
    fn the_signs_of_lucene_are_valid() {
        for filter in [
            "a:\"b) (\\\" c\" AND (d OR e)",
            "name:/joh?n(ath[oa]n/",
            "count:[1 TO 5} AND at:{* TO 2026-12-31]",
            "path:\\/usr\\/bin a\\(",
            "a:b\\",
            "total:>=10 -c:*",
        ] {
            assert!(query(filter).is_ok(), "{filter}");
        }
    }
}
