//! Hides the passwords in a statement that the server refused.

use std::ops::Range;

use super::{MASK, after_operators, body_of, is_literal, replace, secrets};
use crate::{Dialect, TokenKind, code::Code, tokenize};

/// The words that start a statement about an account.
const VERBS: [&str; 4] = ["CREATE", "ALTER", "GRANT", "SET"];
/// The objects with a password.
const ACCOUNTS: [&str; 4] = ["USER", "ROLE", "LOGIN", "CREDENTIAL"];
/// The objects without a password. Their names can be equal to the words of an account.
const OTHER_OBJECTS: [&str; 6] = ["TABLE", "VIEW", "INDEX", "FUNCTION", "PROCEDURE", "TRIGGER"];
/// The number of words after the verb that can name the object, as in
/// `CREATE DATABASE SCOPED CREDENTIAL`.
const OBJECT_WORDS: usize = 3;
/// The words before a string that is not a secret.
const BEFORE_PLAIN_TEXT: [&str; 8] = [
    "USER",
    "ROLE",
    "LOGIN",
    "EXISTS",
    "FOR",
    "COMMENT",
    "ATTRIBUTE",
    "UNTIL",
];
/// The words that can follow `PASSWORD` or `BY` and are not a value.
const AFTER_SECRET_NAME: [&str; 14] = [
    "CURRENT", "DEFAULT", "EXPIRE", "FOR", "FROM", "HISTORY", "NEVER", "NULL", "OPTIONAL",
    "PASSWORD", "RANDOM", "REQUIRE", "REUSE", "TO",
];

/// Hides the secrets of a statement that the server refused. The statement can have a
/// mistake, for example `IDENTIFED BY 'secret'`, so the function hides more text than
/// [`mask_secrets`](crate::mask_secrets):
///
/// - The literals after a word that is similar to `PASSWORD` or `SECRET`.
/// - In a statement about an account, each literal that is not certain to be a name, and
///   a password without quotation marks.
///
/// ```
/// use yorozu_sql::{Dialect, mask_failed_statement};
///
/// let sql = "ALTER USER 'ann'@'%' IDENTIFED BY 'secret'";
/// let masked = mask_failed_statement(Dialect::MySql, sql);
/// assert_eq!(masked, "ALTER USER 'ann'@'%' IDENTIFED BY <hidden>");
/// ```
#[must_use]
pub fn mask_failed_statement(dialect: Dialect, sql: &str) -> String {
    replace(sql, &possible_secrets(dialect, sql), MASK)
}

/// Returns the positions of all text that can be a secret, in their order.
pub(super) fn possible_secrets(dialect: Dialect, sql: &str) -> Vec<Range<usize>> {
    let tokens = tokenize(dialect, sql);
    let code = Code::new(dialect, sql, tokens.iter());
    let mut found = secrets(dialect, sql);
    let mut start = 0;
    while start < code.len() {
        let is_end = |index: &usize| code.kind(*index) == Some(TokenKind::Separator);
        let end = (start..code.len()).find(is_end).unwrap_or(code.len());
        find_in_statement(&code, start..end, &mut found);
        start = end + 1;
    }
    for index in 0..code.len() {
        if let Some((start, body)) = body_of(&code, index) {
            let inner = possible_secrets(dialect, body).into_iter();
            found.extend(inner.map(|part| part.start + start..part.end + start));
        }
    }
    found.sort_by_key(|part| part.start);
    let mut merged: Vec<Range<usize>> = Vec::with_capacity(found.len());
    for part in found {
        match merged.last_mut() {
            Some(last) if part.start < last.end => last.end = last.end.max(part.end),
            _ => merged.push(part),
        }
    }
    merged
}

fn find_in_statement(code: &Code, statement: Range<usize>, found: &mut Vec<Range<usize>>) {
    let is_about_account = is_about_account(code, &statement);
    let mut has_account = false;
    for index in statement {
        has_account |= is_similar_to_identified(code.word(index));
        let has_name = is_similar_to_secret(code, index);
        let value = after_operators(code, index + 1);
        if has_name {
            let literals = (value..code.len()).take_while(|&index| is_literal(code, index));
            found.extend(literals.map(|index| code.tokens[index].range.clone()));
        }
        if !is_about_account {
            continue;
        }
        let announces = has_name || has_account && code.is_any(index, &["BY", "AS", "USING"]);
        if announces && is_bare_value(code, value) {
            let start = code.tokens[value].range.start;
            let is_end = |part: char| part.is_whitespace() || ";,)".contains(part);
            let length = code.text[start..].find(is_end);
            found.push(start..length.map_or(code.text.len(), |length| start + length));
        }
        if is_literal(code, index) && !is_plain_text(code, index) {
            let literal = code.tokens[index].range.clone();
            // In 'it's', the text after the literal belongs to the password. Nobody knows
            // its end.
            let next = code.text[literal.end..].chars().next();
            let is_broken = next.is_some_and(|next| !next.is_whitespace() && !";,)".contains(next));
            let end = if is_broken {
                code.text.len()
            } else {
                literal.end
            };
            found.push(literal.start..end);
        }
    }
}

/// Returns whether a statement creates or changes an account. The words can have a typing
/// mistake.
fn is_about_account(code: &Code, statement: &Range<usize>) -> bool {
    let start = statement.start;
    if !VERBS.iter().any(|verb| is_similar(code.word(start), verb)) {
        return false;
    }
    for index in statement.clone().skip(1).take(OBJECT_WORDS) {
        if code.is_any(index, &OTHER_OBJECTS) {
            return false;
        }
        let word = code.word(index);
        if ACCOUNTS.iter().any(|account| is_similar(word, account)) {
            return true;
        }
    }
    is_similar_to_secret(code, start + 1)
        || statement
            .clone()
            .any(|index| is_similar_to_identified(code.word(index)))
}

fn is_similar_to_identified(word: &str) -> bool {
    let start = word.get(..7).unwrap_or_default();
    start.eq_ignore_ascii_case("IDENTIF") || is_similar(word, "IDENTIFIED")
}

/// Returns whether a word is similar to `PASSWORD` or `SECRET`, or ends with such a word,
/// as in `OLD_PASWORD`.
fn is_similar_to_secret(code: &Code, index: usize) -> bool {
    if matches!(
        code.kind(index),
        None | Some(TokenKind::String | TokenKind::Operator)
    ) {
        return false;
    }
    let name = code.dialect.unquote_identifier(code.word(index));
    let last = name.rsplit('_').next().unwrap_or_default();
    ["PASSWORD", "SECRET"]
        .iter()
        .any(|word| is_similar(last, word))
}

/// Returns whether one typing mistake at most separates two words: a missing letter, an
/// additional one, a wrong one, or two letters in the wrong order.
fn is_similar(word: &str, known: &str) -> bool {
    let word = word.to_ascii_uppercase().into_bytes();
    let (mut word, mut known) = (word.as_slice(), known.as_bytes());
    while let ([first, word_rest @ ..], [other, known_rest @ ..]) = (word, known)
        && first == other
    {
        (word, known) = (word_rest, known_rest);
    }
    while let ([word_rest @ .., last], [known_rest @ .., other]) = (word, known)
        && last == other
    {
        (word, known) = (word_rest, known_rest);
    }
    match (word, known) {
        ([] | [_], [] | [_]) => true,
        ([a, b], [c, d]) => a == d && b == c,
        _ => false,
    }
}

/// Returns whether a string is a name or a comment, for example in `'ann'@'%'`.
fn is_plain_text(code: &Code, index: usize) -> bool {
    let is_after =
        |index: usize| code.is_any(index, &BEFORE_PLAIN_TEXT) || code.word(index).ends_with('@');
    index.checked_sub(1).is_some_and(is_after)
        || code.word(index + 1).starts_with('@')
        || is_similar_to_identified(code.word(index + 1))
}

/// Returns whether a token is a password without quotation marks.
fn is_bare_value(code: &Code, index: usize) -> bool {
    match code.kind(index) {
        Some(TokenKind::Operator) => !["(", ")", ",", "=", "."].contains(&code.word(index)),
        Some(TokenKind::Keyword) => false,
        Some(TokenKind::Identifier) => !code.is_any(index, &AFTER_SECRET_NAME),
        Some(TokenKind::QuotedIdentifier | TokenKind::Number | TokenKind::Parameter) => true,
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use Dialect::{MySql, Postgres, SqlServer, Sqlite};

    /// Checks that the function hides the parts between the marks, and keeps all other text.
    fn check(dialect: Dialect, marked: &str) {
        let parts: Vec<&str> = marked.split('¦').collect();
        let mut expected = String::new();
        for (index, part) in parts.iter().enumerate() {
            expected.push_str(if index % 2 == 0 { part } else { MASK });
        }
        let masked = mask_failed_statement(dialect, &parts.concat());
        assert_eq!(masked, expected, "{dialect:?}");
    }

    #[test]
    fn a_word_with_one_mistake_is_similar() {
        for word in [
            "password",
            "PASWORD",
            "PASSSWORD",
            "PASSWROD",
            "PASSWERD",
            "ASSWORD",
        ] {
            assert!(is_similar(word, "PASSWORD"), "{word}");
        }
        for word in ["", "PASSPORT", "KEYWORD", "PASS", "WORD"] {
            assert!(!is_similar(word, "PASSWORD"), "{word}");
        }
    }

    #[test]
    fn a_mistake_does_not_show_a_password() {
        for marked in [
            "ALTER USER a IDENTIFED BY ¦'secret'¦",
            "ALTER USER 'a'@'%' IDENTIFIED BU ¦'secret'¦",
            "ALTER USER 'a'@localhost IDENTIFIED ¦'secret'¦ COMMENT 'by me'",
            "ALTR USER a IDENTIFIED WITH ¦'secret'¦",
            "CREATE USR IF NOT EXISTS 'a' IDENTIFY BY ¦'secret'¦, 'b' IDENTIFIED BY ¦'two'¦",
            "ALTER USER a IDENTIFIED BY ¦'new'¦ REPLCE ¦'old'¦",
            "GRANT ALL ON *.* TO 'a'@'%' IDENTIFID BY ¦'secret'¦",
            "SET PASWORD = ¦'secret'¦",
            "SET PASSWORD FOR 'a'@'%' ¦'secret'¦",
            "ALTER USER a IDENTIFIED BY ¦secret¦",
            "ALTER USER a IDENTIFIED BY ¦p@ss!word¦ REQUIRE SSL",
            "ALTER USER a IDENTIFIED BY ¦'it's secret' REQUIRE SSL¦",
            "SELECT 'x'; ALTER USER a IDENTIFED BY ¦'secret'¦; SELECT 'y'",
        ] {
            check(MySql, marked);
        }
        for marked in [
            "ALTER ROLE a PASWORD ¦'secret'¦ VALID UNTIL '2027-01-01'",
            "ALTER ROLE a WITH PASSWORD ¦\"secret\"¦",
            "ALTER ROLE a PASSWORD ¦secret¦",
            "CREATE ROL a LOGIN PASS ¦'secret'¦",
            "DO $a$ BEGIN ALTER ROLE a PASWORD ¦'secret'¦; END $a$",
        ] {
            check(Postgres, marked);
        }
        for marked in [
            "CREATE LOGIN a WITH PASWORD = ¦'secret'¦, DEFAULT_DATABASE = [b]",
            "CREATE LOGIN a WITH PASSWORD ¦N'secret'¦",
            "ALTER LOGIN a WITH PASSWORD = ¦'new'¦ OLD_PASWORD = ¦'old'¦",
            "CREATE CREDENTIAL c WITH IDENTITY = ¦'a'¦, SECRT = ¦'secret'¦",
        ] {
            check(SqlServer, marked);
        }
        check(Sqlite, "UPDATE t SET name = 'a', pasword = ¦'secret'¦");
    }

    #[test]
    fn other_statements_keep_their_text() {
        for sql in [
            "SELECT user, 'x' FROM users WERE name = 'a'",
            "CREATE TABLE users (password text DEFAULT 'a', kind text CHECK (kind IN ('b')))",
            "INSERT INTO passport VALUES ('a')",
            "UPDATE t SET passport = 'x' WHERE identifier = 'y'",
            "SET NAMES 'utf8mb4'",
            "SELECT 'it's'",
            "ALTER USER a PASSWORD EXPIRE",
            "CREATE USER 'a' COMMENT 'x'",
            "",
        ] {
            for dialect in Dialect::ALL {
                check(dialect, sql);
            }
        }
        check(MySql, "ALTER USER a IDENTIFIED BY RANDOM PASSWORD");
        check(Postgres, "ALTER ROLE a PASSWORD NULL VALID UNTIL 'x'");
    }
}
