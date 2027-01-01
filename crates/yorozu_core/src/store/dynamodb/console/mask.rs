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
    let rest = text[name_end..].trim_start_matches(is_quote).trim_start();
    let rest = rest.strip_prefix([':', '='])?.trim_start();
    let start = text.len() - rest.len();
    // A text in a text has a backslash before its quotation marks.
    let inner = rest.trim_start_matches('\\');
    let is_nested = inner.len() < rest.len();
    let quote = inner
        .chars()
        .next()
        .filter(|first| matches!(first, '"' | '\''));
    let Some(quote) = quote else {
        let is_end = |character: char| character.is_whitespace() || ",}]".contains(character);
        let length = rest.find(is_end).unwrap_or(rest.len());
        return (length > 0).then_some(start..start + length);
    };
    let content = text.len() - inner.len() + 1;
    let mut is_escaped = false;
    for (index, character) in text[content..].char_indices() {
        match character {
            _ if is_escaped => is_escaped = false,
            '\\' if !is_nested => is_escaped = true,
            _ if character == quote => return Some(start..content + index + 1),
            _ => {}
        }
    }
    Some(start..text.len())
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
