//! Hides the secrets in the text of the console.

use std::ops::Range;

use crate::store::mask::MASK;

/// The names of the fields with a secret, in lower case. Temporary credentials of AWS use them.
const SECRETS: [&str; 2] = ["secretaccesskey", "sessiontoken"];
/// The names of the fields with the values of placeholders, in lower case. In a request with a
/// name of a secret, each of them can be the secret.
const REFERENCED: [&str; 2] = ["expressionattributevalues", "parameters"];
/// The signs between a name and its value. A longer sign comes before its own start.
const SIGNS: [&str; 8] = ["<>", "<=", ">=", "!=", "<", ">", "=", ":"];

/// Replaces the value of each secret with a placeholder. The function does not read the
/// structure of the text, so it also finds a secret in a comment and in an incomplete body.
pub(super) fn mask_secrets(text: &str) -> String {
    let lower = text.to_ascii_lowercase();
    if !SECRETS.iter().any(|name| lower.contains(name)) {
        return text.to_owned();
    }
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

/// Returns the end of the next name whose value can be a secret.
fn next_name(lower: &str, start: usize) -> Option<usize> {
    let names = SECRETS.iter().chain(&REFERENCED);
    let ends = names.filter_map(|name| Some(start + lower[start..].find(name)? + name.len()));
    ends.min()
}

/// Returns the position of the value after a name. Both values of `BETWEEN` count as one.
fn value(text: &str, name_end: usize) -> Option<Range<usize>> {
    let is_quote = |character: char| matches!(character, '"' | '\'' | '\\');
    let rest = skip_space(text[name_end..].trim_start_matches(is_quote));
    let (rest, is_range) = skip_operator(rest)?;
    let start = text.len() - rest.len();
    let mut end = start + value_length(rest);
    if is_range && let Some(second) = skip_word(&text[end..], "and") {
        end = text.len() - second.len() + value_length(second);
    }
    (start < end).then_some(start..end)
}

/// Returns the text after the operator between a name and its value, and whether the operator has
/// two values.
fn skip_operator(text: &str) -> Option<(&str, bool)> {
    if let Some(rest) = SIGNS.iter().find_map(|sign| text.strip_prefix(sign)) {
        return Some((skip_space(rest), false));
    }
    if let Some(rest) = text.strip_prefix(',') {
        // The next argument of a function. Another list has names or JSON after the comma.
        let rest = skip_space(rest);
        return rest.starts_with(['\'', '[', '<']).then_some((rest, false));
    }
    let text = skip_word(text, "not").unwrap_or(text);
    if let Some(rest) = skip_word(text, "between") {
        return Some((rest, true));
    }
    let rest = skip_word(text, "in")?;
    rest.starts_with(['(', '[', '<']).then_some((rest, false))
}

/// Returns the text after a word. Returns `None` if the text starts with another word.
fn skip_word<'a>(text: &'a str, word: &str) -> Option<&'a str> {
    let text = skip_space(text);
    let (start, rest) = text.split_at_checked(word.len())?;
    let is_longer = rest.starts_with(|character: char| character.is_alphanumeric());
    let is_word = start.eq_ignore_ascii_case(word) && !is_longer;
    is_word.then(|| skip_space(rest))
}

/// Returns the length of the value at the start of a text. A value without an end continues until
/// the end of the command.
fn value_length(text: &str) -> usize {
    let length = match text.chars().find(|character| *character != '\\') {
        Some('"' | '\'') => text_length(text),
        Some('{' | '[' | '(' | '<') => group_length(text),
        _ => word_length(text),
    };
    length.unwrap_or(text.len())
}

/// Returns the length of a word without quotation marks. The arguments of a function belong to
/// the word. Returns `None` if the text has no end for the word.
fn word_length(text: &str) -> Option<usize> {
    // The quotation mark after a placeholder ends the expression.
    let marks = if text.starts_with([':', '?']) {
        "\"'\\"
    } else {
        ""
    };
    let end = text.find(|character: char| {
        character.is_whitespace() || ",}](".contains(character) || marks.contains(character)
    })?;
    let rest = skip_space(&text[end..]);
    if !rest.starts_with('(') {
        return Some(end);
    }
    Some(text.len() - rest.len() + group_length(rest)?)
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
    let parts = match text.strip_prefix("--") {
        // A statement in JSON has a backslash and a letter in place of the end of a line.
        Some(content) => content
            .split_once('\n')
            .or_else(|| content.split_once("\\n")),
        None => text.strip_prefix("/*")?.split_once("*/"),
    };
    Some(text.len() - parts.map_or(0, |(_, rest)| rest.len()))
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
    use serde_json::Value;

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
    fn a_comparison_contains_the_secret() {
        const START: &str = "SELECT * FROM a WHERE ";
        for (condition, expected) in [
            ("\"SessionToken\" <> 'REAL'", "\"SessionToken\" <> <hidden>"),
            ("\"SessionToken\"!='REAL'", "\"SessionToken\"!=<hidden>"),
            (
                "\"SessionToken\" <= 'REAL' OR b < 'c'",
                "\"SessionToken\" <= <hidden> OR b < 'c'",
            ),
            (
                "\"SessionToken\" >= 'REAL' AND \"SessionToken\" < 'REAL'",
                "\"SessionToken\" >= <hidden> AND \"SessionToken\" < <hidden>",
            ),
            (
                "\"SessionToken\" IN ['REAL', 'RE]AL'] AND b = 'c'",
                "\"SessionToken\" IN <hidden> AND b = 'c'",
            ),
            (
                "SessionToken not in('REAL') AND b = 'c'",
                "SessionToken not in<hidden> AND b = 'c'",
            ),
            (
                "SessionToken BETWEEN 'REAL' -- AND\n AND 'REAL' AND b = 'c'",
                "SessionToken BETWEEN <hidden> AND b = 'c'",
            ),
            (
                "SessionToken between ? and 'REAL'",
                "SessionToken between <hidden>",
            ),
            (
                "begins_with(\"SessionToken\", 'REAL') AND b = 'c'",
                "begins_with(\"SessionToken\", <hidden>) AND b = 'c'",
            ),
            // The value has no end.
            (
                "SessionToken BETWEEN 'REAL' AND 'REAL",
                "SessionToken BETWEEN <hidden>",
            ),
        ] {
            let text = format!("{START}{condition}");
            assert_eq!(mask_secrets(&text), format!("{START}{expected}"));
            // A statement can be a text in a request.
            let text = format!("X {{\"Statement\": {}}}", Value::from(text));
            let masked = mask_secrets(&text);
            assert!(
                masked.contains(MASK) && !masked.contains("REAL"),
                "{masked}"
            );
        }
    }

    #[test]
    fn a_function_contains_the_secret() {
        for (text, expected) in [
            (
                "UPDATE a SET \"SessionToken\" = list_append(\"SessionToken\", ['REAL']) WHERE b = 'c'",
                "UPDATE a SET \"SessionToken\" = <hidden> WHERE b = 'c'",
            ),
            (
                "UPDATE a SET \"SessionToken\" = set_add (\"b\", <<'REAL'>>) WHERE b = 'c'",
                "UPDATE a SET \"SessionToken\" = <hidden> WHERE b = 'c'",
            ),
            (
                "UPDATE a SET b = list_append(\"SessionToken\", ['REAL']) WHERE b = 'c'",
                "UPDATE a SET b = list_append(\"SessionToken\", <hidden>) WHERE b = 'c'",
            ),
        ] {
            assert_eq!(mask_secrets(text), expected, "{text}");
        }
    }

    #[test]
    fn the_values_of_the_placeholders_can_be_secrets() {
        for (text, expected) in [
            (
                r#"UpdateItem {"UpdateExpression": "SET SessionToken = :a", "ExpressionAttributeValues": {":a": {"S": "REAL"}}, "TableName": "b"}"#,
                r#"UpdateItem {"UpdateExpression": "SET SessionToken = <hidden>", "ExpressionAttributeValues": <hidden>, "TableName": "b"}"#,
            ),
            (
                r##"Query {"ExpressionAttributeValues": {":a": {"S": "REAL"}}, "ExpressionAttributeNames": {"#a": "SecretAccessKey"}}"##,
                r##"Query {"ExpressionAttributeValues": <hidden>, "ExpressionAttributeNames": {"#a": "SecretAccessKey"}}"##,
            ),
            (
                r#"ExecuteStatement {"Statement": "INSERT INTO a VALUE {'SecretAccessKey': ?}", "Parameters": [{"S": "REAL"}], "Limit": 1}"#,
                r#"ExecuteStatement {"Statement": "INSERT INTO a VALUE {'SecretAccessKey': <hidden>}", "Parameters": <hidden>, "Limit": 1}"#,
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
            r#"{"AttributesToGet": ["SessionToken", "id"], "TableName": "a"}"#,
            "-- The SessionToken in the table\nSELECT \"SessionToken\", b FROM a",
            r#"ExecuteStatement {"Statement": "SELECT * FROM a WHERE b = ?", "Parameters": [{"S": "c"}]}"#,
            r#"Query {"ExpressionAttributeValues": {":a": {"S": "b"}}}"#,
        ] {
            assert_eq!(mask_secrets(text), text);
        }
    }
}
