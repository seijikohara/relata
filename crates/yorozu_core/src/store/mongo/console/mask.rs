//! Hides the passwords in the text of the console.

use std::ops::Range;

use super::scan::{Token, TokenKind, tokens, tokens_of_comment};

/// The same placeholder as in the SQL console. A text without quotation marks prevents
/// that a command from the history sets the placeholder as the password.
const MASK: &str = "<hidden>";
/// The field with the password of a user.
const PASSWORD_FIELD: &str = "pwd";
/// The functions with a password as the second value.
const PASSWORD_FUNCTIONS: [&str; 2] = ["auth", "changeUserPassword"];

/// Replaces each password with a placeholder.
pub(super) fn mask_secrets(text: &str) -> String {
    mask_addresses(&mask_values(text, &tokens(text)))
}

/// Hides the values of the password fields, also in comments.
fn mask_values(text: &str, all: &[Token]) -> String {
    let code: Vec<&Token> = all
        .iter()
        .filter(|token| token.kind != TokenKind::Comment)
        .collect();
    let mut parts: Vec<(Range<usize>, String)> = Vec::new();
    for comment in all.iter().filter(|token| token.kind == TokenKind::Comment) {
        // The start of a comment has two characters.
        let content = comment.range.start + 2..comment.range.end;
        let comment = &text[content.clone()];
        let masked = mask_values(comment, &tokens_of_comment(comment));
        parts.push((content, masked));
    }
    for (index, token) in code.iter().enumerate() {
        let is_name = matches!(token.kind, TokenKind::Word | TokenKind::Text);
        let has_sign = |sign| code.get(index + 1).is_some_and(|next| next.is_sign(sign));
        let content = token.content(text);
        let secret = if is_name && content == PASSWORD_FIELD && has_sign(':') {
            value(&code, index + 2)
        } else if PASSWORD_FUNCTIONS.contains(&content) && has_sign('(') {
            let first = value(&code, index + 2);
            first.and_then(|first| {
                let comma = code
                    .iter()
                    .position(|token| token.range.start >= first.end)?;
                code[comma].is_sign(',').then(|| value(&code, comma + 1))?
            })
        } else {
            None
        };
        if let Some(secret) = secret {
            parts.push((secret, MASK.to_owned()));
        }
    }
    parts.sort_by_key(|(range, _)| range.start);
    let mut masked = String::with_capacity(text.len());
    let mut end = 0;
    for (range, replacement) in parts {
        // A comment in a hidden value is a part of it.
        if range.start >= end {
            masked.push_str(&text[end..range.start]);
            masked.push_str(&replacement);
            end = range.end;
        }
    }
    masked.push_str(&text[end..]);
    masked
}

/// Returns the position of the value that starts at a token. The value can be an
/// expression, so it ends at the next comma or bracket of the outer level.
fn value(code: &[&Token], start: usize) -> Option<Range<usize>> {
    let mut depth = 0_usize;
    let mut value: Option<Range<usize>> = None;
    for token in code.get(start..)? {
        match token.kind {
            TokenKind::Sign(',' | ';' | ')' | ']' | '}') if depth == 0 => break,
            TokenKind::Sign('(' | '[' | '{') => depth += 1,
            TokenKind::Sign(')' | ']' | '}') => depth -= 1,
            _ => {}
        }
        let start = value.map_or(token.range.start, |value| value.start);
        value = Some(start..token.range.end);
    }
    value
}

/// Hides the password in each address, such as `mongodb://app:secret@localhost`.
fn mask_addresses(text: &str) -> String {
    const SCHEME_END: &str = "://";
    let mut masked = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(position) = rest.find(SCHEME_END) {
        let (before, after) = rest.split_at(position + SCHEME_END.len());
        masked.push_str(before);
        let end = after.find(|character: char| {
            character.is_whitespace() || matches!(character, '"' | '\'' | '`')
        });
        let (address, next) = after.split_at(end.unwrap_or(after.len()));
        rest = next;
        // A password can contain the sign @ although the standard forbids it.
        let user = address.rfind('@').map(|end| &address[..end]);
        match user.and_then(|user| Some((user, user.find(':')?))) {
            Some((user, colon)) => {
                masked.push_str(&address[..=colon]);
                masked.push_str(MASK);
                masked.push_str(&address[user.len()..]);
            }
            None => masked.push_str(address),
        }
    }
    masked.push_str(rest);
    masked
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_password_never_stays_in_the_text() {
        for (text, expected) in [
            (
                "db.runCommand({ createUser: 'a', pwd: 'x, \\' y', roles: [] })",
                "db.runCommand({ createUser: 'a', pwd: <hidden>, roles: [] })",
            ),
            (
                "db.updateUser('a', { \"pwd\" : `x` /* y */ + ['z', 1][0] })",
                "db.updateUser('a', { \"pwd\" : <hidden> })",
            ),
            (
                "db.changeUserPassword('a', 'x'); db.auth(\"b\", \"y\")",
                "db.changeUserPassword('a', <hidden>); db.auth(\"b\", <hidden>)",
            ),
            (
                "db.auth({ user: 'a', pwd: 'x' })",
                "db.auth({ user: 'a', pwd: <hidden> })",
            ),
            (
                "// { pwd: 'x' }\nshow dbs /* mongodb://a:x@b */",
                "// { pwd: <hidden> }\nshow dbs /* mongodb://a:<hidden>@b */",
            ),
            ("db.runCommand({ pwd: 'x", "db.runCommand({ pwd: <hidden>"),
            (
                "/* I don't / use // { pwd: 'x' } */ // db.auth('a', 'x') /",
                "/* I don't / use // { pwd: <hidden> } */ // db.auth('a', <hidden>) /",
            ),
            (
                "db.a.insertOne({ url: 'mongodb+srv://a:x@y/z@b.c:1/d', at: \"redis://:p@h\" })",
                "db.a.insertOne({ url: 'mongodb+srv://a:<hidden>@b.c:1/d', at: \
                 \"redis://:<hidden>@h\" })",
            ),
        ] {
            assert_eq!(mask_secrets(text), expected);
        }
    }

    #[test]
    fn other_values_stay() {
        for text in [
            "db.a.find({ url: 'https://a.b:80/c', mail: 'a@b.c' })",
            "db.a.find({ pwd2: 'x', b: \"pwd\" }) // http://a@b",
            "db.auth('a')",
            "db.runCommand({ pwd:",
        ] {
            assert_eq!(mask_secrets(text), text);
        }
        // A long line of signs does not exhaust the memory of the thread.
        let line = "/*".repeat(100_000);
        assert_eq!(mask_secrets(&line), line);
    }
}
