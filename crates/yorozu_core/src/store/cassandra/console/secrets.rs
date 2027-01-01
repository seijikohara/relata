//! Hides the passwords in statements and in the explanations of the server.

use std::{cmp::Reverse, ops::Range};

use yorozu_sql::mask_addresses;

use super::{
    super::tokens::{Token, TokenKind, tokens},
    script::Words,
};
use crate::store::mask::MASK;

const PASSWORD: &str = "password";
/// The words after the password in a statement for a role.
const PASSWORD_ENDS: [&str; 3] = ["and", "superuser", "nosuperuser"];

/// Returns the text for the history.
pub(super) fn mask(text: &str) -> String {
    let mut masked = String::with_capacity(text.len());
    let mut position = 0;
    for range in secrets(text) {
        masked.push_str(&text[position..range.start]);
        masked.push_str(MASK);
        position = range.end;
    }
    mask_addresses(&(masked + &text[position..]))
}

/// The passwords of a statement, to hide them in an explanation of the server.
pub(super) struct Secrets(Vec<String>);

impl Secrets {
    pub fn of(text: &str) -> Self {
        let mut values = Vec::new();
        for range in secrets(text) {
            let raw = &text[range];
            values.push(raw.to_owned());
            // The range can contain more words, for example after a mistake in `AND`.
            let parts = tokens(raw).into_iter().filter(|token| {
                let kinds = [TokenKind::Text, TokenKind::Name, TokenKind::Open];
                kinds.contains(&token.kind)
            });
            for part in parts {
                // The server writes a text without its quotation marks.
                let content = raw[part.range].trim_matches(['\'', '"', '$']);
                values.push(content.to_owned());
                values.push(content.replace("''", "'"));
            }
        }
        values.retain(|value| !value.is_empty());
        // A part of a longer value must not stay.
        values.sort_by_key(|value| Reverse(value.len()));
        Self(values)
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    pub fn hide(&self, explanation: &str) -> String {
        let values = self.0.iter();
        values.fold(explanation.to_owned(), |text, value| {
            text.replace(value, MASK)
        })
    }
}

/// Returns the positions of the passwords in their order, without overlaps.
///
/// A visible password is worse than a hidden text. So a comment, and a statement with a text
/// without an end, lose everything that can be a password.
fn secrets(text: &str) -> Vec<Range<usize>> {
    let words = Words::new(text);
    let mut found = Vec::new();
    let is_open = |token: &Token| token.kind == TokenKind::Open;
    if words.tokens.iter().any(is_open) {
        // A missing quotation mark changes the meaning of all later ones.
        found.extend(after_each_word(text, 0..text.len()));
    }
    let comments = tokens(text).into_iter();
    for comment in comments.filter(|token| token.is_comment(text)) {
        // A comment can contain an old statement.
        let is_closed = text[comment.range.clone()].ends_with("*/");
        let end = comment.range.end - if is_closed { "*/".len() } else { 0 };
        found.extend(after_each_word(text, comment.range.start..end));
    }
    found.extend(after_logins(&words));
    found.extend(after_names(&words));
    let mut start = 0;
    while start < words.tokens.len() {
        let end = (start..words.tokens.len()).find(|index| words.is_sign(*index, ";"));
        let end = end.unwrap_or(words.tokens.len());
        found.extend(of_role(&words, start..end));
        start = end + 1;
    }
    joined(found)
}

fn joined(mut ranges: Vec<Range<usize>>) -> Vec<Range<usize>> {
    ranges.sort_by_key(|range| range.start);
    let mut joined: Vec<Range<usize>> = Vec::new();
    for range in ranges {
        match joined.last_mut() {
            Some(last) if range.start < last.end => last.end = last.end.max(range.end),
            _ => joined.push(range),
        }
    }
    joined
}

/// Finds the value after each word `password` in a part without reliable quotation marks.
fn after_each_word(text: &str, part: Range<usize>) -> Vec<Range<usize>> {
    let lower = text[part.clone()].to_ascii_lowercase();
    let values = lower.match_indices(PASSWORD).filter_map(|(index, word)| {
        let rest = &text[part.start + index + word.len()..part.end];
        // The word can be a name between quotation marks.
        let rest = match rest.strip_prefix(['\'', '"']) {
            Some(after) if after.trim_start().starts_with(['=', ':']) => after,
            _ => rest,
        };
        let value = rest.trim_start();
        let has_sign = value.starts_with(['=', ':']);
        let value = value.trim_start_matches(['=', ':']).trim_start();
        let words = Words::new(value);
        let first = words.tokens.first()?;
        let is_value = has_sign || matches!(first.kind, TokenKind::Text | TokenKind::Open);
        let start = part.end - value.len();
        (is_value && !value.starts_with(MASK)).then(|| {
            let range = value_at(&words, 0);
            range.start + start..range.end + start
        })
    });
    values.collect()
}

/// Returns the range of a value. A quotation mark inside of a password splits it into several
/// tokens without space between them.
fn value_at(words: &Words<'_>, index: usize) -> Range<usize> {
    let mut range = words.tokens[index].range.clone();
    for token in &words.tokens[index + 1..] {
        if token.range.start != range.end || token.kind == TokenKind::Symbol {
            break;
        }
        range.end = token.range.end;
    }
    range
}

/// Finds the texts after a name such as `password`, and after the key `'password'` of a map.
fn after_names(words: &Words<'_>) -> Vec<Range<usize>> {
    let mut found = Vec::new();
    for (index, token) in words.tokens.iter().enumerate() {
        let can_be_name = match token.kind {
            TokenKind::Word | TokenKind::Name => true,
            TokenKind::Text => words.is_sign(index + 1, ":"),
            _ => false,
        };
        let name = &words.text[token.range.clone()];
        if !can_be_name || !name.to_ascii_lowercase().contains(PASSWORD) {
            continue;
        }
        let has_sign = words.is_sign(index + 1, "=") || words.is_sign(index + 1, ":");
        let value = index + 1 + usize::from(has_sign);
        let is_text = |token: &Token| matches!(token.kind, TokenKind::Text | TokenKind::Open);
        if words.tokens.get(value).is_some_and(is_text) {
            found.push(value_at(words, value));
        }
    }
    found
}

/// Finds the secrets of a statement for a role or a user. The word before the password can
/// have a mistake, so every text outside of braces counts.
fn of_role(words: &Words<'_>, statement: Range<usize>) -> Vec<Range<usize>> {
    let Range { start, end } = statement;
    let is_role =
        words.is_any(start, &["create", "alter"]) && words.is_any(start + 1, &["role", "user"]);
    if !is_role {
        return Vec::new();
    }
    let mut found = Vec::new();
    let mut depth = 0_usize;
    let mut index = words.after_if(start + 2) + 1;
    while index < end {
        if words.is(index, PASSWORD) {
            let value = index + 1 + usize::from(words.is_sign(index + 1, "="));
            let after = (value..end).find(|index| words.is_any(*index, &PASSWORD_ENDS));
            let after = after.unwrap_or(end);
            // The password can have no quotation marks.
            if value < after {
                found.push(words.tokens[value].range.start..words.tokens[after - 1].range.end);
            }
            index = after.max(index + 1);
            continue;
        }
        let token = &words.tokens[index];
        match token.kind {
            TokenKind::Symbol if words.is_sign(index, "{") => depth += 1,
            TokenKind::Symbol if words.is_sign(index, "}") => depth = depth.saturating_sub(1),
            TokenKind::Text | TokenKind::Name | TokenKind::Open if depth == 0 => {
                found.push(token.range.clone());
            }
            _ => {}
        }
        index += 1;
    }
    found
}

/// Finds the password after the command `LOGIN user` of cqlsh, which ends with its line.
fn after_logins(words: &Words<'_>) -> Vec<Range<usize>> {
    let text = words.text;
    let starts_line = |index: usize| {
        let Some(before) = index.checked_sub(1) else {
            return true;
        };
        let space = words.tokens[before].range.end..words.tokens[index].range.start;
        words.is_sign(before, ";") || text[space].contains('\n')
    };
    let logins = (0..words.tokens.len()).filter(|index| {
        words.is(*index, "login") && !words.is_sign(index + 1, "=") && starts_line(*index)
    });
    let passwords = logins.filter_map(|index| {
        let user = words.tokens.get(index + 1)?;
        let line = text[user.range.end..].split('\n').next()?;
        let value = line.trim_start();
        let start = user.range.end + line.len() - value.len();
        let value = value.trim_end();
        (!value.is_empty() && !value.starts_with(';')).then(|| start..start + value.len())
    });
    passwords.collect()
}

#[cfg(test)]
mod tests;
