//! Hides the passwords in Cypher.

use std::ops::Range;

use yorozu_sql::mask_addresses;

use super::words::{Kind, decode, split};

/// Replaces a password.
const HIDDEN: &str = "<hidden>";
/// The signs of a comment.
const COMMENT_SIGNS: [&str; 3] = ["//", "/*", "*/"];

/// Returns the text without passwords. The comments can contain old statements, so they
/// lose their passwords too.
///
/// The version of Cypher decides whether a code such as `\u0027` can end a text, so both
/// forms of the text lose their passwords.
pub(super) fn mask(text: &str) -> String {
    let masked = mask_form(text).unwrap_or_else(|| text.to_owned());
    mask_form(&decode(&masked)).unwrap_or(masked)
}

/// Returns the text without its passwords, or nothing if it has none.
fn mask_form(text: &str) -> Option<String> {
    let mut masked = String::with_capacity(text.len());
    let mut position = 0;
    for range in secrets(text) {
        masked.push_str(&text[position..range.start]);
        masked.push_str(HIDDEN);
        position = range.end;
    }
    let masked = mask_addresses(&(masked + &text[position..]));
    (masked != text).then_some(masked)
}

/// Returns the positions of the passwords.
fn secrets(text: &str) -> Vec<Range<usize>> {
    let mut found = Vec::new();
    let mut position = 0;
    let mut is_secret = false;
    for token in split(text).tokens {
        found.extend(secrets_of_comments(text, position..token.range.start));
        position = token.range.end;
        match token.kind {
            // A comment without an end.
            Kind::Sign('/') if token.range.len() > 1 => {
                found.extend(secrets_of_comments(text, token.range));
            }
            Kind::Text if is_secret => found.push(token.range),
            _ => {
                // `SET PASSWORD FROM 'a' TO 'b'` has two passwords, and a property has a
                // sign before its value.
                let continues = [":", "=", "from", "to"]
                    .iter()
                    .any(|word| text[token.range.clone()].eq_ignore_ascii_case(word));
                let is_name = token.kind == Kind::Name
                    && text[token.range.clone()].eq_ignore_ascii_case("`password`");
                is_secret = is_name || token.is(text, "password") || (is_secret && continues);
            }
        }
    }
    found.extend(secrets_of_comments(text, position..text.len()));
    found
}

fn secrets_of_comments(text: &str, range: Range<usize>) -> Vec<Range<usize>> {
    let part = &text[range.clone()];
    if !COMMENT_SIGNS.iter().any(|sign| part.contains(sign)) {
        return Vec::new();
    }
    // Spaces keep the positions.
    let part = COMMENT_SIGNS
        .iter()
        .fold(part.to_owned(), |part, sign| part.replace(sign, "  "));
    let found = secrets(&part).into_iter();
    found
        .map(|secret| secret.start + range.start..secret.end + range.start)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_password_disappears() {
        for (text, masked) in [
            (
                "CREATE USER ann SET PLAINTEXT PASSWORD 'it\\'s' CHANGE NOT REQUIRED",
                "CREATE USER ann SET PLAINTEXT PASSWORD <hidden> CHANGE NOT REQUIRED",
            ),
            (
                "ALTER CURRENT USER SET PASSWORD FROM \"old\" TO 'new'; RETURN 'x'",
                "ALTER CURRENT USER SET PASSWORD FROM <hidden> TO <hidden>; RETURN 'x'",
            ),
            (
                "ALTER USER ann SET AUTH 'native' { set password 'a' SET PASSWORD CHANGE REQUIRED }",
                "ALTER USER ann SET AUTH 'native' { set password <hidden> SET PASSWORD CHANGE REQUIRED }",
            ),
            (
                "CREATE ALIAS a FOR DATABASE b AT 'neo4j+s://x' USER u PASSWORD 'p' DRIVER {}",
                "CREATE ALIAS a FOR DATABASE b AT 'neo4j+s://x' USER u PASSWORD <hidden> DRIVER {}",
            ),
            (
                "// CREATE USER a SET PASSWORD 'old'\nRETURN 1",
                "// CREATE USER a SET PASSWORD <hidden>\nRETURN 1",
            ),
            // The user did not finish the text.
            (
                "CREATE USER ann SET PASSWORD 'abc; RETURN 1",
                "CREATE USER ann SET PASSWORD <hidden>",
            ),
            // The server reads the codes before it looks for texts.
            (
                "CREATE USER ann SET PASSWOR\\u0044 \\u0027abc'",
                "CREATE USER ann SET PASSWORD <hidden>",
            ),
            (
                "CREATE USER ann SET PASSWORD $pw",
                "CREATE USER ann SET PASSWORD $pw",
            ),
            (
                "MATCH (n {password: 'x'}) RETURN 'y'",
                "MATCH (n {password: <hidden>}) RETURN 'y'",
            ),
            (
                "SET n.password = 'x', n.a = 'b'",
                "SET n.password = <hidden>, n.a = 'b'",
            ),
            (
                "SET n.`Password` = 'x', n.`a` = 'b'",
                "SET n.`Password` = <hidden>, n.`a` = 'b'",
            ),
            (
                "CREATE (n {`password`: \"x\", `passwords`: 'y'})",
                "CREATE (n {`password`: <hidden>, `passwords`: 'y'})",
            ),
            (
                "SET n.`passw\\u006Frd` = 'x'",
                "SET n.`password` = <hidden>",
            ),
            // Some versions do not replace the codes before they look for texts.
            (
                "SET n.password = '\\u0027secret'",
                "SET n.password = <hidden>",
            ),
        ] {
            assert_eq!(mask(text), masked, "{text}");
        }
    }

    #[test]
    fn the_password_of_an_address_disappears() {
        for (text, masked) in [
            (
                "LOAD CSV FROM 'https://app:pw@host/a.csv' AS row RETURN row",
                "LOAD CSV FROM 'https://app:<hidden>@host/a.csv' AS row RETURN row",
            ),
            (
                "// https://app:p@w@host\nCREATE (n {password: 'x', url: \"ftp://:pw@host\"})",
                "// https://app:<hidden>@host\nCREATE (n {password: <hidden>, url: \"ftp://:<hidden>@host\"})",
            ),
            // The server reads the codes before it looks for texts.
            (
                "LOAD CSV FROM 'https:\\u002f/app\\u003apw@host' AS row RETURN row",
                "LOAD CSV FROM 'https://app:<hidden>@host' AS row RETURN row",
            ),
        ] {
            assert_eq!(mask(text), masked, "{text}");
            assert_eq!(mask(masked), masked);
        }
        for text in [
            "LOAD CSV FROM 'https://host:80/a.csv' AS row RETURN 'a:b@c'",
            "LOAD CSV FROM 'https://app@host/a.csv' AS row RETURN row.\\u0061",
        ] {
            assert_eq!(mask(text), text);
        }
    }
}
