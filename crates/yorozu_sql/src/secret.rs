//! Hides the passwords in SQL text.

mod address;
mod failure;
mod message;

use std::ops::Range;

pub use address::mask_addresses;
pub use failure::mask_failed_statement;
pub use message::mask_message;

use crate::{Dialect, TokenKind, code::Code, tokenize};
use address::{Quotes, passwords};

/// The text in place of a secret. No dialect accepts it as a value, so a stored
/// statement cannot set the mask as the new password.
const MASK: &str = "<hidden>";
/// The words before the secret of an account, after `IDENTIFIED`.
const BEFORE_ACCOUNT_SECRET: [&str; 3] = ["BY", "AS", "USING"];
/// The operators between a name and its value.
const BEFORE_VALUE: [&str; 3] = ["=", ":=", "("];

/// Replaces each password and each secret of the text with `<hidden>`. All other
/// text stays the same.
///
/// The function hides the literals after these words:
///
/// - `IDENTIFIED BY`, and `IDENTIFIED WITH` or `VIA` with `BY`, `AS`, or `USING`.
/// - `REPLACE` with the current password of an account.
/// - `SECRET`, and each name that ends with `PASSWORD`, such as `OLD_PASSWORD` or
///   the column `password`.
///
/// It also reads the body of a PostgreSQL function. It does not read a comment, or
/// a statement in another string. It cannot know the column of a value in `INSERT`.
///
/// In the complete text, the function also hides the password of each address, such as
/// `https://user:password@host`.
///
/// ```
/// use yorozu_sql::{Dialect, mask_secrets};
///
/// let sql = "CREATE ROLE editor PASSWORD 'secret' LOGIN";
/// let masked = mask_secrets(Dialect::Postgres, sql);
/// assert_eq!(masked, "CREATE ROLE editor PASSWORD <hidden> LOGIN");
/// ```
#[must_use]
pub fn mask_secrets(dialect: Dialect, sql: &str) -> String {
    let mut found = secrets(dialect, sql);
    found.extend(passwords(sql, Quotes::Doubled));
    replace(sql, &merged(found), MASK)
}

/// Orders the parts of a text, and joins the parts with a common character.
fn merged(mut parts: Vec<Range<usize>>) -> Vec<Range<usize>> {
    parts.sort_by_key(|part| part.start);
    let mut merged: Vec<Range<usize>> = Vec::with_capacity(parts.len());
    for part in parts {
        match merged.last_mut() {
            Some(last) if part.start < last.end => last.end = last.end.max(part.end),
            _ => merged.push(part),
        }
    }
    merged
}

/// Replaces the parts of a text. The parts are in their order.
fn replace(text: &str, parts: &[Range<usize>], mask: &str) -> String {
    let mut masked = String::with_capacity(text.len());
    let mut copied = 0;
    for part in parts {
        masked.push_str(&text[copied..part.start]);
        masked.push_str(mask);
        copied = part.end;
    }
    masked.push_str(&text[copied..]);
    masked
}

/// Returns the positions of the secrets, in their order.
fn secrets(dialect: Dialect, sql: &str) -> Vec<Range<usize>> {
    let tokens = tokenize(dialect, sql);
    let code = Code::new(dialect, sql, tokens.iter());
    let mut found = Vec::new();
    let mut has_account = false;
    let mut index = 0;
    while index < code.len() {
        if code.kind(index) == Some(TokenKind::Separator) {
            has_account = false;
        }
        has_account |=
            code.is(index, "IDENTIFIED") && code.is_any(index + 1, &["BY", "WITH", "VIA"]);
        if let Some((start, body)) = body_of(&code, index) {
            let inner = secrets(dialect, body).into_iter();
            found.extend(inner.map(|part| part.start + start..part.end + start));
        }
        let mut next = index + 1;
        if let Some(mut secret) = secret_after(&code, index, has_account) {
            // MySQL accepts the name of a character set before a string.
            let has_character_set = code.word(secret).starts_with('_')
                && code.kind(secret + 1) == Some(TokenKind::String);
            secret += usize::from(has_character_set);
            // PostgreSQL joins the strings of several lines.
            while is_literal(&code, secret) {
                found.push(code.tokens[secret].range.clone());
                secret += 1;
                next = secret;
            }
        }
        index = next;
    }
    found
}

/// Returns the index where a secret can start, if the word at the index announces
/// one.
fn secret_after(code: &Code, index: usize, has_account: bool) -> Option<usize> {
    let mut next = index + 1;
    if has_account && code.is_any(index, &BEFORE_ACCOUNT_SECRET) || code.is(index, "REPLACE") {
        return Some(next);
    }
    if !is_secret_name(code, index) {
        return None;
    }
    let has_owner = index > 0 && code.is(index - 1, "SET") && code.is(next, "FOR");
    if has_owner {
        // "SET PASSWORD FOR 'a'@'b' = 'c'"
        next = (next..code.len())
            .take_while(|&index| code.kind(index) != Some(TokenKind::Separator))
            .find(|&index| code.is_operator(index, "=") || code.is_operator(index, ":="))?;
    }
    Some(after_operators(code, next))
}

/// Returns the index after the operators between a name and its value.
fn after_operators(code: &Code, start: usize) -> usize {
    let is_before_value = |index: &usize| {
        let mut operators = BEFORE_VALUE.iter();
        operators.any(|operator| code.is_operator(*index, operator))
    };
    let count = (start..code.len()).take_while(is_before_value).count();
    start + count
}

fn is_secret_name(code: &Code, index: usize) -> bool {
    if matches!(code.kind(index), None | Some(TokenKind::String)) {
        return false;
    }
    let name = code.dialect.unquote_identifier(code.word(index));
    let name = name.to_ascii_uppercase();
    name == "SECRET" || name.ends_with("PASSWORD")
}

/// Reports whether the token is a string, or the bytes of a hash such as `0x0200`.
fn is_literal(code: &Code, index: usize) -> bool {
    match code.kind(index) {
        Some(TokenKind::String) => true,
        Some(TokenKind::Number) => code.word(index).to_ascii_lowercase().starts_with("0x"),
        // SQL Server accepts a string in double quotes with one of its settings. A name
        // of a column can have the name of its table before it.
        Some(_) => {
            code.dialect == Dialect::SqlServer
                && code.word(index).starts_with('"')
                && !code.is_operator(index + 1, ".")
        }
        None => false,
    }
}

/// Returns the position and the body of a PostgreSQL string such as `$do$ … $do$`.
fn body_of<'a>(code: &Code<'a>, index: usize) -> Option<(usize, &'a str)> {
    if code.kind(index) != Some(TokenKind::String) {
        return None;
    }
    let text = code.word(index);
    let end = text.strip_prefix('$')?.find('$')? + 2;
    let (tag, rest) = text.split_at(end);
    let start = code.tokens[index].range.start + end;
    Some((start, rest.strip_suffix(tag).unwrap_or(rest)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use Dialect::{MySql, Postgres, SqlServer, Sqlite};

    /// The mark around each secret of a test. No dialect has it.
    const MARK: char = '¦';

    /// Checks that the function hides the marked parts, and keeps all other text.
    fn check(dialects: &[Dialect], marked: &str) {
        let parts: Vec<&str> = marked.split(MARK).collect();
        let sql = parts.concat();
        let expected: String = parts
            .iter()
            .enumerate()
            .map(|(index, part)| if index % 2 == 0 { part } else { MASK })
            .collect();
        for &dialect in dialects {
            assert_eq!(mask_secrets(dialect, &sql), expected, "{dialect:?}: {sql}");
            assert_eq!(mask_secrets(dialect, &expected), expected, "{dialect:?}");
        }
    }

    #[test]
    fn the_password_of_an_account_is_hidden() {
        for marked in [
            "CREATE USER 'a'@'%' IDENTIFIED BY ¦'secret'¦",
            "create user a identified by ¦\"se'cret\"¦ comment 'by me'",
            "CREATE USER a IDENTIFIED /* BY 'x' */ BY -- now\n ¦'it''s \\' secret'¦;",
            "CREATE USER a IDENTIFIED WITH caching_sha2_password BY ¦'secret'¦ REQUIRE SSL",
            "CREATE USER a IDENTIFIED WITH 'mysql_native_password' AS ¦'*0123'¦",
            "CREATE USER a IDENTIFIED WITH caching_sha2_password AS ¦0x2441¦",
            "CREATE USER a IDENTIFIED BY ¦'one'¦, b IDENTIFIED BY ¦'two'¦ ATTRIBUTE '{}'",
            "CREATE USER a IDENTIFIED WITH x BY ¦'one'¦ AND IDENTIFIED WITH y BY ¦'two'¦",
            "ALTER USER a IDENTIFIED BY ¦'new'¦ REPLACE ¦'old'¦ RETAIN CURRENT PASSWORD",
            "GRANT ALL ON *.* TO a IDENTIFIED BY PASSWORD ¦'*0123'¦",
            "CREATE USER a IDENTIFIED VIA ed25519 USING ¦'one'¦ OR x USING PASSWORD(¦'two'¦)",
            "/*!50706 CREATE USER a IDENTIFIED BY ¦'secret'¦ */",
            "SET PASSWORD = ¦'secret'¦",
            "SET PASSWORD FOR 'a'@'localhost' = ¦'new'¦ REPLACE ¦'old'¦",
            "SET PASSWORD FOR 'a'@'%' = PASSWORD(¦'secret'¦)",
            "SET PASSWORD FOR a@b := ¦'secret'¦",
            "CREATE USER a IDENTIFIED BY _utf8¦'secret'¦",
            "SET PASSWORD = _binary ¦'secret'¦",
            "CHANGE REPLICATION SOURCE TO SOURCE_USER='a', SOURCE_PASSWORD=¦'secret'¦",
        ] {
            check(&[MySql], marked);
        }
    }

    #[test]
    fn the_password_of_a_role_is_hidden() {
        for marked in [
            "CREATE ROLE a LOGIN PASSWORD ¦'secret'¦ VALID UNTIL '2027-01-01'",
            "ALTER ROLE a WITH ENCRYPTED PASSWORD ¦E'se\\'cret'¦",
            "ALTER ROLE a PASSWORD ¦$$secret$$¦",
            "ALTER ROLE a PASSWORD ¦'one'¦\n¦'two'¦",
            "CREATE USER MAPPING FOR a SERVER s OPTIONS (user 'b', password ¦'secret'¦)",
            "CREATE USER MAPPING FOR a SERVER s OPTIONS (user 'b', \"password\" ¦'secret'¦)",
            "DO $do$ BEGIN CREATE ROLE a PASSWORD ¦'secret'¦; END $do$ LANGUAGE plpgsql",
        ] {
            check(&[Postgres], marked);
        }
    }

    #[test]
    fn the_secrets_of_sql_server_are_hidden() {
        for marked in [
            "CREATE LOGIN a WITH PASSWORD = ¦N'secret'¦ MUST_CHANGE, DEFAULT_DATABASE = [b]",
            "CREATE LOGIN a WITH PASSWORD = ¦0x0200AB¦ HASHED, SID = 0x01",
            "ALTER LOGIN a WITH PASSWORD = ¦'new'¦ OLD_PASSWORD = ¦'old'¦",
            "CREATE LOGIN a WITH PASSWORD = ¦\"secret\"¦, CHECK_POLICY = OFF",
            "CREATE CREDENTIAL c WITH IDENTITY = 'a', SECRET = ¦'secret'¦",
            "CREATE DATABASE SCOPED CREDENTIAL c WITH IDENTITY = 'a', SECRET=¦'secret'¦",
            "CREATE MASTER KEY ENCRYPTION BY PASSWORD = ¦'secret'¦",
            "OPEN SYMMETRIC KEY k DECRYPTION BY CERTIFICATE c WITH PASSWORD = ¦'secret'¦",
        ] {
            check(&[SqlServer], marked);
        }
    }

    #[test]
    fn the_value_of_a_password_column_is_hidden() {
        check(
            &Dialect::ALL,
            "UPDATE users SET name = 'a', password = ¦'secret'¦ WHERE id = 1",
        );
        check(&[SqlServer, Sqlite], "UPDATE t SET [password] = ¦'secret'¦");
        check(&[MySql], "UPDATE t SET `password` = ¦'secret'¦");
    }

    #[test]
    fn a_password_without_an_end_is_hidden() {
        check(&Dialect::ALL, "ALTER ROLE a PASSWORD ¦'secret¦");
        check(&[MySql], "CREATE USER a IDENTIFIED BY ¦'secret; SELECT 1¦");
        check(&[Postgres], "ALTER ROLE a PASSWORD ¦$a$secret$$¦");
        // An app also stores a statement that the user still types.
        for sql in [
            "ALTER ROLE a PASSWORD 'secret'",
            "ALTER ROLE a PASSWORD $a$secret$a$",
            "UPDATE t SET \"password\" = 'secret'",
            "DO $a$ ALTER ROLE a PASSWORD 'secret' $a$",
        ] {
            for end in 0..=sql.len() {
                let masked = mask_secrets(Postgres, &sql[..end]);
                assert!(!masked.contains("sec"), "{masked}");
            }
        }
    }

    #[test]
    fn the_password_of_an_address_is_hidden() {
        for marked in [
            "SELECT * FROM dblink('postgresql://app:¦s3cret¦@db/shop', 'SELECT 1')",
            "INSERT INTO hooks VALUES (1, 'https://a:¦x¦@b/c'), (2, 'https://d:¦y¦@e')",
            "SELECT 1 -- copied from https://a:¦x¦@b",
            "UPDATE t SET password = ¦'https://a:x@b'¦, url = 'https://a:¦x¦@b'",
            "SELECT 'https://a:¦it''s¦@b', 'c@d'",
        ] {
            check(&Dialect::ALL, marked);
            let parts: Vec<&str> = marked.split(MARK).collect();
            for dialect in Dialect::ALL {
                let masked = mask_failed_statement(dialect, &parts.concat());
                assert_eq!(masked, mask_secrets(dialect, &parts.concat()));
            }
        }
        check(
            &[Postgres],
            "DO $$ BEGIN PERFORM f('https://a:¦x¦@b', password => 'y'); END $$",
        );
    }

    #[test]
    fn other_text_does_not_change() {
        for sql in [
            "",
            "SELECT 1 AS 'one' -- a password 'x'",
            "SELECT password, 'x' FROM users WHERE name = 'a' ORDER BY 'b'",
            "SELECT password FROM users FOR UPDATE",
            "SELECT REPLACE('a', 'b', 'c')",
            "SELECT 'the password' 'b'",
            "SELECT identified AS 'x' FROM t",
            "SELECT 'https://a@b', 'https://a:80/b', 'c@d', 'e:f@g'",
            "  UPDATE t\n\tSET a = 'ü' ;\r\n",
        ] {
            check(&Dialect::ALL, sql);
        }
        check(
            &[MySql],
            "CREATE USER a IDENTIFIED BY ¦'x'¦; SELECT 1 AS 'one'",
        );
        check(
            &[MySql],
            "SET PASSWORD FOR a TO RANDOM; UPDATE t SET b = 'x'",
        );
        check(&[MySql], "ALTER USER a PASSWORD EXPIRE COMMENT 'x'");
        check(
            &[SqlServer],
            "SELECT 1 FROM a JOIN b ON a.password = \"b\".\"password\"",
        );
        check(&[Postgres], "ALTER ROLE a PASSWORD NULL VALID UNTIL 'x'");
        check(
            &[Postgres],
            "CREATE FUNCTION f() AS $$ SELECT password $$ LANGUAGE sql",
        );
    }

    #[test]
    fn a_hidden_password_is_no_valid_value() {
        // A statement of the history must not set the mask as the new password.
        for dialect in Dialect::ALL {
            let masked = mask_secrets(dialect, "SET PASSWORD = 'secret'");
            let tokens = crate::tokenize(dialect, &masked);
            let is_value = |token: &crate::Token| token.kind == crate::TokenKind::String;
            assert!(!tokens.iter().any(is_value), "{dialect:?}: {masked}");
        }
    }
}
