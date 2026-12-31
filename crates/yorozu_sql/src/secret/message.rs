//! Hides the passwords in the answer of a server.

use std::ops::Range;

use super::{MASK, address::mask_addresses, failure::possible_secrets, replace};
use crate::Dialect;

/// The text in place of a secret, for a search in the visible part of a statement. No
/// message contains it.
const GAP: &str = "\0";
/// The shortest secret with its quotation marks has three bytes.
const MIN_QUOTED_LENGTH: usize = 3;

/// Hides the secrets of a statement in a message about the statement. All other text
/// stays the same, so the user still sees the place of the mistake.
///
/// A server repeats a part of the statement in a message, for example MySQL in
/// `near 'IDENTIFED BY 'secret'' at line 1`. The part can end inside of the secret.
/// The function also hides the password of each address in the message.
///
/// ```
/// use yorozu_sql::{Dialect, mask_message};
///
/// let sql = "ALTER ROLE ann PASWORD 'secret'";
/// let message = "syntax error at or near \"'secret'\"";
/// let masked = mask_message(Dialect::Postgres, sql, message);
/// assert_eq!(masked, "syntax error at or near \"<hidden>\"");
/// ```
#[must_use]
pub fn mask_message(dialect: Dialect, sql: &str, message: &str) -> String {
    let secrets = possible_secrets(dialect, sql);
    if secrets.is_empty() {
        return mask_addresses(message);
    }
    let visible = replace(sql, &secrets, GAP);
    let mut masked = match quotation(dialect, message) {
        Some(part) => {
            let text = mask_quotation(sql, &secrets, &visible, &message[part.clone()]);
            [&message[..part.start], &text, &message[part.end..]].concat()
        }
        None => message.to_owned(),
    };
    for secret in secrets {
        let secret = &sql[secret];
        if secret.len() >= MIN_QUOTED_LENGTH && !visible.contains(secret) {
            masked = replace_enclosed(&masked, secret);
        }
        for value in values(secret) {
            if !is_word_of(&visible, &value) {
                masked = replace_enclosed(&masked, &value);
            }
        }
    }
    mask_addresses(&masked)
}

/// Returns the position of the text that a server repeats from the statement.
fn quotation(dialect: Dialect, message: &str) -> Option<Range<usize>> {
    let (starts, end): (&[&str], &str) = match dialect {
        Dialect::MySql => (&["near '"], "' at line "),
        Dialect::Postgres => (&["near \""], "\""),
        Dialect::Sqlite => (&["near \"", "token: \""], "\""),
        // "Incorrect syntax near", "after the character string", and "that starts with"
        Dialect::SqlServer => (&["near '", "string '", "with '"], "'"),
    };
    let start = starts
        .iter()
        .filter_map(|start| Some(message.find(start)? + start.len()))
        .min()?;
    // The text can contain the same quotation mark.
    let length = message[start..].rfind(end)?;
    Some(start..start + length)
}

/// Hides the secrets in a part of the statement.
fn mask_quotation(sql: &str, secrets: &[Range<usize>], visible: &str, part: &str) -> String {
    if visible.contains(part) {
        return part.to_owned();
    }
    // The server can cut the text inside of a character.
    let known = part.trim_end_matches(char::REPLACEMENT_CHARACTER);
    let Some(start) = sql.find(known).filter(|_| !known.is_empty()) else {
        // The server changed the text, for example its quotation marks.
        return MASK.to_owned();
    };
    let end = start + known.len();
    let inside: Vec<Range<usize>> = secrets
        .iter()
        .map(|secret| secret.start.max(start)..secret.end.min(end))
        .filter(|secret| secret.start < secret.end)
        .map(|secret| secret.start - start..secret.end - start)
        .collect();
    replace(known, &inside, MASK)
}

/// Returns the forms of the value of a literal: as the user wrote it, and without the
/// characters that protect a quotation mark.
fn values(literal: &str) -> Vec<String> {
    let quote = literal.find(['\'', '"', '$', '`', '[']);
    let inner = match quote.map(|start| literal.split_at(start).1) {
        Some(text) if text.starts_with('$') => {
            let tag = text[1..].find('$').map_or("$", |end| &text[..end + 2]);
            let text = text.strip_prefix(tag).unwrap_or(text);
            text.strip_suffix(tag).unwrap_or(text)
        }
        Some(text) => {
            let mut rest = text.chars();
            let close = match rest.next() {
                Some('[') => ']',
                quote => quote.unwrap_or_default(),
            };
            rest.as_str().strip_suffix(close).unwrap_or(rest.as_str())
        }
        None => literal,
    };
    let mut values = vec![
        inner.to_owned(),
        inner.replace("''", "'").replace("\"\"", "\""),
        inner.replace("\\'", "'").replace("\\\"", "\""),
    ];
    values.dedup();
    values.retain(|value| !value.is_empty());
    values
}

/// Returns whether the visible part of the statement has the text as a word of its own.
fn is_word_of(visible: &str, text: &str) -> bool {
    let is_part = |part: Option<char>| part.is_some_and(|part| part.is_alphanumeric());
    visible.match_indices(text).any(|(start, _)| {
        let end = start + text.len();
        !is_part(visible[..start].chars().next_back()) && !is_part(visible[end..].chars().next())
    })
}

/// Hides a text between quotation marks, and in a list of values such as
/// `Failing row contains (7, secret)`. A short secret can be a part of another word, and
/// the other places are words of the server.
fn replace_enclosed(message: &str, text: &str) -> String {
    let opens = |before: &str| before.ends_with(['\'', '"', '`', '(']) || before.ends_with(", ");
    let closes = |after: &str| after.starts_with(['\'', '"', '`', ')', ',']);
    let found: Vec<Range<usize>> = message
        .match_indices(text)
        .map(|(start, _)| start..start + text.len())
        .filter(|part| opens(&message[..part.start]) && closes(&message[part.end..]))
        .collect();
    replace(message, &found, MASK)
}

#[cfg(test)]
mod tests {
    use super::*;
    use Dialect::{MySql, Postgres, SqlServer, Sqlite};

    fn check(dialect: Dialect, sql: &str, message: &str, expected: &str) {
        assert_eq!(mask_message(dialect, sql, message), expected, "{sql}");
    }

    /// The message of MySQL and MariaDB. They repeat at most 80 characters.
    fn near(sql: &str, start: &str) -> String {
        let rest = &sql[sql.find(start).unwrap()..];
        let part: String = rest.chars().take(80).collect();
        format!(
            "You have an error in your SQL syntax; check the manual that corresponds to your \
             MySQL server version for the right syntax to use near '{part}' at line 1"
        )
    }

    #[test]
    fn mysql_repeats_the_rest_of_the_statement() {
        for (sql, start, expected) in [
            (
                "ALTER USER a IDENTIFED BY 'pw'",
                "IDENTIFED",
                "near 'IDENTIFED BY <hidden>' at line 1",
            ),
            (
                "ALTER USER a IDENTIFIED BY 'p''w' REQIRE SSL",
                "REQIRE",
                "near 'REQIRE SSL' at line 1",
            ),
            (
                "ALTER USER a IDENTIFIED BU 'it\\'s' REQUIRE SSL",
                "BU",
                "near 'BU <hidden> REQUIRE SSL' at line 1",
            ),
            (
                "SET PASWORD FOR 'a'@'%' = 'p'",
                "FOR",
                "near 'FOR 'a'@'%' = <hidden>' at line 1",
            ),
            (
                "ALTER USER a IDENTIFIED BY 'it's' REQUIRE SSL",
                "s' REQUIRE",
                "near '<hidden>' at line 1",
            ),
            (
                "ALTER USER a IDENTIFIED BY secret",
                "secret",
                "near '<hidden>' at line 1",
            ),
        ] {
            let masked = mask_message(MySql, sql, &near(sql, start));
            assert!(masked.ends_with(expected), "{masked}");
        }
    }

    #[test]
    fn a_message_hides_the_password_of_an_address() {
        let sql = "SELECT load('https://app:s3cret@db/a') FRM t";
        check(
            Postgres,
            sql,
            "could not open \"https://app:s3cret@db/a\"",
            "could not open \"https://app:<hidden>@db/a\"",
        );
        // The server can cut the address before its end.
        let masked = mask_message(MySql, sql, "near 'https://app:s3c' at line 1");
        assert_eq!(masked, "near 'https://app:<hidden>' at line 1");
        // The server can know an address that the statement does not contain.
        check(
            Postgres,
            "SELECT 1",
            "cannot reach postgresql://app:s3cret@db",
            "cannot reach postgresql://app:<hidden>@db",
        );
    }

    #[test]
    fn the_end_of_the_message_can_be_inside_of_a_password() {
        let secret = "correct horse battery staple ".repeat(4);
        let sql = format!("ALTER USER a IDENTIFED BY '{secret}' REQUIRE SSL");
        let masked = mask_message(MySql, &sql, &near(&sql, "IDENTIFED"));
        assert!(
            masked.ends_with("near 'IDENTIFED BY <hidden>' at line 1"),
            "{masked}"
        );
        // The server cut a character with more than one byte.
        let sql = "ALTER USER a IDENTIFED BY 'ひみつ'";
        let message = "near 'IDENTIFED BY 'ひみ\u{fffd}\u{fffd}' at line 1";
        check(
            MySql,
            sql,
            message,
            "near 'IDENTIFED BY <hidden>' at line 1",
        );
    }

    #[test]
    fn mysql_names_a_value() {
        check(
            MySql,
            "CREATE USER a IDENTIFIED WITH 'pw'",
            "Plugin 'pw' is not loaded",
            "Plugin '<hidden>' is not loaded",
        );
        // The name of the account is no secret.
        check(
            MySql,
            "CREATE USER 'app'@'%' IDENTIFIED BY 'app'",
            "Operation CREATE USER failed for 'app'@'%'",
            "Operation CREATE USER failed for 'app'@'%'",
        );
    }

    #[test]
    fn postgres_repeats_one_word() {
        for (sql, message, expected) in [
            (
                "ALTER ROLE a PASWORD 'pw'",
                "unrecognized role option \"pasword\"",
                "unrecognized role option \"pasword\"",
            ),
            (
                "ALTER ROLE a PASSWORD = 'p''w'",
                "syntax error at or near \"=\"",
                "syntax error at or near \"=\"",
            ),
            (
                "ALTER ROLE a SET PASWORD 'p''w'",
                "syntax error at or near \"'p''w'\"",
                "syntax error at or near \"<hidden>\"",
            ),
            (
                "ALTER ROLE a PASSWORD \"pw\"",
                "syntax error at or near \"\"pw\"\"",
                "syntax error at or near \"<hidden>\"",
            ),
            (
                "ALTER ROLE a PASSWORD 'pw",
                "unterminated quoted string at or near \"'pw\"",
                "unterminated quoted string at or near \"<hidden>\"",
            ),
            // The server translates its messages.
            (
                "ALTER ROLE a SET PASWORD 'pw'",
                "\"'pw'\"またはその近辺で構文エラー",
                "\"<hidden>\"またはその近辺で構文エラー",
            ),
            (
                "UPDATE users SET password = 'pw', name = NULL",
                "Failing row contains (7, null, pw, pwd).",
                "Failing row contains (7, null, <hidden>, pwd).",
            ),
        ] {
            check(Postgres, sql, message, expected);
        }
    }

    #[test]
    fn sql_server_repeats_the_value() {
        for (sql, message, expected) in [
            (
                "CREATE LOGIN a WITH PASSWORD 'pw'",
                "Incorrect syntax near 'pw'.",
                "Incorrect syntax near '<hidden>'.",
            ),
            (
                "CREATE LOGIN a WITH PASWORD N'it''s'",
                "Incorrect syntax near 'it's'.",
                "Incorrect syntax near '<hidden>'.",
            ),
            (
                "CREATE LOGIN a WITH PASSWORD = 'pw; SELECT 1",
                "Unclosed quotation mark after the character string 'pw; SELECT 1'.",
                "Unclosed quotation mark after the character string '<hidden>'.",
            ),
            (
                "CREATE LOGIN a WITH PASWORD = 'pw'",
                "'PASWORD' is not a recognized CREATE LOGIN option.",
                "'PASWORD' is not a recognized CREATE LOGIN option.",
            ),
            (
                "CREATE LOGIN a WITH PASSWORD = 'pw' CHECK_POLICY = OFF",
                "Incorrect syntax near 'CHECK_POLICY'.",
                "Incorrect syntax near 'CHECK_POLICY'.",
            ),
        ] {
            check(SqlServer, sql, message, expected);
        }
    }

    #[test]
    fn sqlite_repeats_one_word() {
        for (sql, message, expected) in [
            (
                "UPDATE t SET pasword 'p'",
                "near \"'p'\": syntax error",
                "near \"<hidden>\": syntax error",
            ),
            (
                "UPDATE t SET password = 'pw",
                "unrecognized token: \"'pw\"",
                "unrecognized token: \"<hidden>\"",
            ),
            (
                "ALTER USER a IDENTIFED BY 'pw'",
                "near \"USER\": syntax error",
                "near \"USER\": syntax error",
            ),
        ] {
            check(Sqlite, sql, message, expected);
        }
    }

    #[test]
    fn a_short_secret_does_not_change_other_words() {
        let sql = "ALTER USER b IDENTIFED BY 'e'";
        let masked = mask_message(MySql, sql, &near(sql, "IDENTIFED"));
        assert!(masked.starts_with("You have an error in"), "{masked}");
        assert!(masked.ends_with("near 'IDENTIFED BY <hidden>' at line 1"));
        // The word of the server would tell that it is the password.
        let sql = "ALTER USER b IDENTIFED BY 'error'";
        let masked = mask_message(MySql, sql, &near(sql, "IDENTIFED"));
        assert!(masked.starts_with("You have an error in"), "{masked}");
    }

    #[test]
    fn a_message_without_a_secret_stays() {
        for (sql, message) in [
            (
                "SELECT 'x' FRM t",
                "near \"FRM\": syntax error near 'FRM t' at line 1",
            ),
            ("ALTER USER a IDENTIFED BY 'pw'", "Access denied"),
            ("ALTER USER a IDENTIFED BY ''", "near '' at line 1"),
        ] {
            for dialect in Dialect::ALL {
                check(dialect, sql, message, message);
            }
        }
    }
}
