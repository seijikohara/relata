//! Hides the secrets in the text of the console.

use std::ops::Range;

use crate::store::mask::MASK;

/// The names of the fields with a secret. Temporary credentials of AWS use them.
const SECRETS: [&str; 2] = ["SecretAccessKey", "SessionToken"];

/// Replaces the value of each secret with a placeholder. The function does not read the
/// structure of the text, so it also finds a secret in a comment and in an incomplete body.
pub(super) fn mask_secrets(text: &str) -> String {
    let lower = text.to_ascii_lowercase();
    let mut masked = String::with_capacity(text.len());
    let mut end = 0;
    while let Some(name_end) = next_name(&lower, end) {
        masked.push_str(&text[end..name_end]);
        end = name_end;
        if let Some(value) = value(text, name_end) {
            masked.push_str(&text[name_end..value.start]);
            masked.push_str(MASK);
            end = value.end;
        }
    }
    masked.push_str(&text[end..]);
    masked
}

/// Returns the end of the next name of a secret.
fn next_name(lower: &str, start: usize) -> Option<usize> {
    let ends = SECRETS.iter().filter_map(|name| {
        let name = name.to_ascii_lowercase();
        Some(start + lower[start..].find(&name)? + name.len())
    });
    ends.min()
}

/// Returns the position of the value after a name.
fn value(text: &str, name_end: usize) -> Option<Range<usize>> {
    let is_quote = |character: char| matches!(character, '"' | '\'' | '\\');
    let rest = skip_space(text[name_end..].trim_start_matches(is_quote));
    let rest = skip_space(rest.strip_prefix([':', '='])?);
    let start = text.len() - rest.len();
    let length = match rest.chars().find(|character| *character != '\\') {
        Some('"' | '\'') => text_length(rest),
        Some('{' | '[' | '(' | '<') => group_length(rest),
        _ => rest.find(|character: char| character.is_whitespace() || ",}]".contains(character)),
    };
    // A value without an end continues until the end of the command.
    let length = length.unwrap_or(rest.len());
    (length > 0).then_some(start..start + length)
}

/// Returns the text after its spaces and its comments. A text in a text has a backslash and a
/// letter in place of the end of a line.
fn skip_space(text: &str) -> &str {
    let mut rest = text.trim_start();
    loop {
        let unescaped = rest.trim_start_matches('\\');
        let next = match comment_length(rest) {
            Some(length) => &rest[length..],
            None if unescaped.len() < rest.len() => match unescaped.strip_prefix(['n', 'r', 't']) {
                Some(next) => next,
                None => return rest,
            },
            None => return rest,
        };
        rest = next.trim_start();
    }
}

/// Returns the length of the comment at the start of a text.
fn comment_length(text: &str) -> Option<usize> {
    let (content, end) = match text.strip_prefix("--") {
        Some(content) => (content, "\n"),
        None => (text.strip_prefix("/*")?, "*/"),
    };
    let rest = content.split_once(end).map_or("", |(_, rest)| rest);
    Some(text.len() - rest.len())
}

/// Returns the length of the brackets at the start of a text with their content. Returns `None`
/// if the last bracket is missing.
fn group_length(text: &str) -> Option<usize> {
    let mut depth = 0_usize;
    let mut rest = text;
    while let Some(character) = rest.chars().next() {
        let length = if let Some(length) = comment_length(rest) {
            length
        } else if rest.trim_start_matches('\\').starts_with(['"', '\'']) {
            text_length(rest)?
        } else {
            match character {
                '{' | '[' | '(' | '<' => depth += 1,
                '}' | ']' | ')' | '>' => depth = depth.saturating_sub(1),
                _ => {}
            }
            character.len_utf8()
        };
        rest = &rest[length..];
        if depth == 0 {
            return Some(text.len() - rest.len());
        }
    }
    None
}

/// Returns the length of a text with its quotation marks. Returns `None` if the last quotation
/// mark is missing.
///
/// A JSON text in another one has a backslash before its quotation marks. A third text has three
/// of them, because each text doubles the backslashes and adds one.
fn text_length(text: &str) -> Option<usize> {
    let bytes = text.as_bytes();
    let level = bytes.iter().take_while(|byte| **byte == b'\\').count();
    let quote = *bytes.get(level)?;
    let mut backslashes = 0;
    let mut index = level + 1;
    while let Some(&byte) = bytes.get(index) {
        index += 1;
        if byte == b'\\' {
            backslashes += 1;
            continue;
        }
        let run = std::mem::take(&mut backslashes);
        // PartiQL gives no meaning to a backslash, and JSON has no single quotation marks.
        let is_mark = match (quote, level) {
            (b'\'', 0) => true,
            // An odd number of backslashes belongs to the text and makes the mark a part of it.
            _ => run >= level && (run - level).is_multiple_of(2 * (level + 1)),
        };
        if byte != quote || !is_mark {
            continue;
        }
        // PartiQL writes two quotation marks for one in a text.
        if level == 0 && bytes.get(index) == Some(&quote) {
            index += 1;
            continue;
        }
        return Some(index);
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_secret_never_stays_in_the_text() {
        for (text, expected) in [
            (
                r#"X {"AccessKeyId": "A", "SecretAccessKey": "a\"b/+=", "SessionToken" : "c"}"#,
                r#"X {"AccessKeyId": "A", "SecretAccessKey": <hidden>, "SessionToken" : <hidden>}"#,
            ),
            (
                "-- SessionToken: abc\nListTables",
                "-- SessionToken: <hidden>\nListTables",
            ),
            (
                "SELECT * FROM a WHERE b = {'secretaccesskey': 'abc'}",
                "SELECT * FROM a WHERE b = {'secretaccesskey': <hidden>}",
            ),
            (
                r#"PutItem {"a": {"S": "{\"SessionToken\": \"abc\", \"b\": 1}"}}"#,
                r#"PutItem {"a": {"S": "{\"SessionToken\": <hidden>, \"b\": 1}"}}"#,
            ),
            // The text has no end.
            (
                "X {\"SecretAccessKey\": \"abc",
                "X {\"SecretAccessKey\": <hidden>",
            ),
            ("SecretAccessKey=abc}", "SecretAccessKey=<hidden>}"),
        ] {
            assert_eq!(mask_secrets(text), expected);
        }
    }

    #[test]
    fn a_value_ends_with_its_last_bracket() {
        for (text, expected) in [
            (
                r#"X {"SecretAccessKey": {"S": "REAL"}, "b": {"S": "c"}}"#,
                r#"X {"SecretAccessKey": <hidden>, "b": {"S": "c"}}"#,
            ),
            (
                r#"{"SessionToken" : [ {"S": "a]b"}, "{" ], "b": 1}"#,
                r#"{"SessionToken" : <hidden>, "b": 1}"#,
            ),
            (
                r#"{"SessionToken": {"S": "a\"}REAL"}, "b": 1}"#,
                r#"{"SessionToken": <hidden>, "b": 1}"#,
            ),
            (
                r#"{"SessionToken": {"S": "a\\"}, "b": "}"}"#,
                r#"{"SessionToken": <hidden>, "b": "}"}"#,
            ),
            // A text in a text.
            (
                r#"{"S": "{\"SessionToken\":\n {\"S\": \"a\\\"}REAL\"}, \"b\": 1}"}"#,
                r#"{"S": "{\"SessionToken\":\n <hidden>, \"b\": 1}"}"#,
            ),
            (
                "{'SessionToken': {'S': 'a''}REAL'}, 'b': 1}",
                "{'SessionToken': <hidden>, 'b': 1}",
            ),
            (
                "{'SessionToken': <<'a', '>REAL'>>, 'b': 1}",
                "{'SessionToken': <hidden>, 'b': 1}",
            ),
            (
                "{\"SessionToken\": /* a */ {\"S\": /* it's } */ -- }\n \"REAL\"}, \"b\": 1}",
                "{\"SessionToken\": /* a */ <hidden>, \"b\": 1}",
            ),
            // The value has no end.
            (
                r#"X {"SessionToken": {"S": "REAL"#,
                r#"X {"SessionToken": <hidden>"#,
            ),
            (
                r#"X {"SessionToken": [{"S": "é"}, "b""#,
                r#"X {"SessionToken": <hidden>"#,
            ),
        ] {
            assert_eq!(mask_secrets(text), expected, "{text}");
        }
    }

    #[test]
    fn a_text_can_contain_its_quotation_mark() {
        for (text, expected) in [
            (
                "UPDATE a SET \"SecretAccessKey\" = 'ab''REAL' WHERE id = '1'",
                "UPDATE a SET \"SecretAccessKey\" = <hidden> WHERE id = '1'",
            ),
            (
                "{'SecretAccessKey': '''REAL''', 'b': ''}",
                "{'SecretAccessKey': <hidden>, 'b': ''}",
            ),
            // PartiQL gives no meaning to a backslash.
            (
                r"{'SecretAccessKey': 'a\''REAL', 'b': 1}",
                "{'SecretAccessKey': <hidden>, 'b': 1}",
            ),
            (
                r"{'SecretAccessKey': 'a\', 'b': 1}",
                "{'SecretAccessKey': <hidden>, 'b': 1}",
            ),
            (
                r#"{"SecretAccessKey": "", "b": "c"}"#,
                r#"{"SecretAccessKey": <hidden>, "b": "c"}"#,
            ),
            (
                r#"{"S": "{\"SecretAccessKey\": \"a\\\"REAL\", \"b\": \"\"}"}"#,
                r#"{"S": "{\"SecretAccessKey\": <hidden>, \"b\": \"\"}"}"#,
            ),
        ] {
            assert_eq!(mask_secrets(text), expected, "{text}");
        }
    }

    #[test]
    fn other_values_stay() {
        for text in [
            "",
            "SELECT \"SessionToken\" FROM \"a\" WHERE \"id\" = '1'",
            r#"Query {"TableName": "a", "ExclusiveStartKey": {"id": {"S": "b"}}}"#,
            "{\"SessionToken\": ",
            "{\"SessionToken\":}",
        ] {
            assert_eq!(mask_secrets(text), text);
        }
    }
}
