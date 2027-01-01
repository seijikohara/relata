//! Hides the secrets in the text of the console.
//!
//! A command can contain temporary credentials of AWS, for example as the attributes of an item.
//! The secret can be far from its name, such as in the values of the placeholders. A mistake can
//! also put the secret at the place of a name. A command with the name of a secret therefore keeps
//! only known parts: the signs, the words of the language, the options of the API, and the table.

use std::ops::Range;

use serde_json::Value;

use super::{
    parse::parse,
    scan::{Form, Kind, SOURCES, Token, commands, name, tokens},
    words::{FIELDS, FUNCTIONS, KEYWORDS, OPERATIONS, STATEMENTS},
};
use crate::store::mask::MASK;

/// The names of the fields with a secret, in lower case. Temporary credentials of AWS use them.
const SECRETS: [&str; 2] = ["secretaccesskey", "sessiontoken"];
/// The fields of the API with names or values of the user.
const VALUES: [&str; 7] = [
    "ExclusiveStartKey",
    "ExpressionAttributeNames",
    "ExpressionAttributeValues",
    "Item",
    "Key",
    "Keys",
    "Parameters",
];
/// The types of the values in the API.
const TYPES: [&str; 10] = ["B", "BOOL", "BS", "L", "M", "N", "NS", "NULL", "S", "SS"];
/// The words of an expression that PartiQL does not have.
const EXPRESSION_WORDS: [&str; 4] = [
    "ADD",
    "attribute_exists",
    "attribute_not_exists",
    "if_not_exists",
];

/// Returns the text of a command for the history. A command with the name of a secret loses its
/// comments, and a placeholder replaces each unknown part.
pub(super) fn mask_secrets(text: &str) -> String {
    let lower = text.to_ascii_lowercase();
    if !SECRETS.iter().any(|name| lower.contains(name)) {
        return text.to_owned();
    }
    let commands = commands(text);
    // The parser refuses a second command, and a text or a comment without an end.
    let Some(command) = commands.first().filter(|_| parse(text).is_ok()) else {
        return MASK.to_owned();
    };
    match command.form {
        Form::Operation => {
            // The parser accepts an unknown name, because the server can know a newer operation.
            let name = &command.tokens[0];
            if !OPERATIONS.iter().any(|known| name.is(text, known)) {
                return MASK.to_owned();
            }
            mask_request(&without_comments(text, &command.tokens))
        }
        Form::Statement | Form::Unknown => mask_words(&text[command.range()], true),
    }
}

/// Returns the text of the tokens with a space in place of each comment.
fn without_comments(text: &str, tokens: &[Token]) -> String {
    let (Some(first), Some(last)) = (tokens.first(), tokens.last()) else {
        return String::new();
    };
    let mut plain = Edited::new(&text[..last.range.end], first.range.start);
    for token in tokens.iter().filter(|token| token.kind == Kind::Comment) {
        plain.replace(token.range.clone(), " ");
    }
    plain.finish()
}

/// A text with other contents at some places.
struct Edited<'a> {
    text: &'a str,
    result: String,
    /// The end of the part that the result has.
    end: usize,
}

impl<'a> Edited<'a> {
    fn new(text: &'a str, start: usize) -> Self {
        Self {
            text,
            result: String::with_capacity(text.len()),
            end: start,
        }
    }

    fn replace(&mut self, range: Range<usize>, content: &str) {
        self.result.push_str(&self.text[self.end..range.start]);
        self.result.push_str(content);
        self.end = range.end;
    }

    fn finish(mut self) -> String {
        self.result.push_str(&self.text[self.end..]);
        self.result
    }
}

/// What the history keeps from the value of a field.
#[derive(Clone, Copy)]
enum Kept {
    /// The options of the API.
    All,
    /// The known words of a statement or of an expression.
    Words {
        has_table: bool,
    },
    Nothing,
}

impl Kept {
    /// Returns what the history keeps from a field of an object. An attribute of the user can have
    /// the name of an option, so only an object of the API has options.
    fn of(field: &str, object: Self) -> Self {
        match object {
            Self::All if field == "Statement" || field.ends_with("Expression") => Self::Words {
                has_table: field == "Statement",
            },
            Self::All if FIELDS.contains(&field) && !VALUES.contains(&field) => Self::All,
            _ => Self::Nothing,
        }
    }
}

/// Hides the values of the user, and their names, in the body of an operation.
fn mask_request(text: &str) -> String {
    let commands = commands(text);
    // The first token is the name of the operation.
    let tokens = commands
        .first()
        .map_or(&[][..], |command| &command.tokens[1..]);
    let mut masked = Edited::new(text, 0);
    // The body is an object of the API.
    let (mut kept, mut open) = (Kept::All, Vec::new());
    let mut index = 0;
    while let Some(token) = tokens.get(index) {
        let mut next = index + 1;
        match token.kind {
            Kind::Sign('{' | '[') => open.push(kept),
            Kind::Sign('}' | ']') => drop(open.pop()),
            // The parts of a list belong to the field of the list.
            Kind::Sign(',') => kept = open.last().copied().unwrap_or(Kept::Nothing),
            Kind::Sign(':') => {}
            Kind::Text if tokens.get(next).is_some_and(|next| next.is_sign(':')) => {
                let field = serde_json::from_str::<String>(&text[token.range.clone()]);
                let field = field.unwrap_or_default();
                kept = Kept::of(&field, open.last().copied().unwrap_or(Kept::Nothing));
                let mut known = FIELDS.into_iter().chain(TYPES);
                if !is_secret(&field) && !known.any(|known| known == field) {
                    masked.replace(token.range.clone(), MASK);
                }
            }
            _ => {
                // A number can have several tokens.
                let is_end = |token: &Token| matches!(token.kind, Kind::Sign(',' | ']' | '}'));
                next += tokens[next..]
                    .iter()
                    .take_while(|next| !is_end(next))
                    .count();
                let range = token.range.start..tokens[next - 1].range.end;
                match (kept, serde_json::from_str::<String>(&text[range.clone()])) {
                    (Kept::All, _) => {}
                    (Kept::Words { has_table }, Ok(words)) => {
                        let words = Value::from(mask_words(&words, has_table));
                        masked.replace(range, &words.to_string());
                    }
                    (Kept::Words { .. } | Kept::Nothing, _) => masked.replace(range, MASK),
                }
            }
        }
        index = next;
    }
    masked.finish()
}

/// Hides the unknown words of a statement or of an expression, with their quotation marks. The
/// comments disappear.
fn mask_words(text: &str, has_table: bool) -> String {
    let tokens = tokens(text);
    let table = has_table.then(|| find_table(text, &tokens)).flatten();
    let mut masked = Edited::new(text, 0);
    let mut mask_end = 0;
    for (index, token) in tokens.iter().enumerate() {
        let range = token.range.clone();
        // The command comes from the history.
        if text[range.start..].starts_with(MASK) {
            mask_end = range.start + MASK.len();
        }
        match token.kind {
            Kind::Comment => masked.replace(range, " "),
            Kind::Sign(_) => {}
            _ if range.start < mask_end
                || table == Some(index)
                || is_known(text, &tokens, index) => {}
            _ => masked.replace(range, MASK),
        }
    }
    masked.finish()
}

/// Returns the position of the table in a statement. A comment before the table is not certain,
/// because a comment with a wrong end can hide the table. The server accepts only some signs in
/// the name. Another sign is there after a mistake, such as a quotation mark at the wrong place.
fn find_table(text: &str, tokens: &[Token]) -> Option<usize> {
    let is_source = |token: &Token| SOURCES.iter().any(|word| token.is(text, word));
    let table = tokens.iter().position(is_source)? + 1;
    let name = name(text, tokens.get(table)?)?;
    let is_plain = |sign: char| sign.is_ascii_alphanumeric() || "_-.".contains(sign);
    name.chars().all(is_plain).then_some(table)
}

/// Returns whether a token is the name of a secret or a word of the language.
fn is_known(text: &str, tokens: &[Token], index: usize) -> bool {
    let token = &tokens[index];
    let Range { start, end } = token.range;
    if is_secret(text[start..end].trim_matches(['"', '\''])) {
        return true;
    }
    // A secret is a text in Base64. Without quotation marks, it can contain the same letters
    // between its signs.
    let is_part = tokens[index.saturating_sub(1)..]
        .iter()
        .take(3)
        .filter(|other| other.range.end == start || other.range.start == end)
        .any(|other| matches!(other.kind, Kind::Sign('+' | '/' | '=')));
    let words = KEYWORDS.iter().flat_map(|words| words.split(' '));
    let mut words = words
        .chain(STATEMENTS)
        .chain(FUNCTIONS)
        .chain(EXPRESSION_WORDS);
    !is_part && words.any(|word| token.is(text, word))
}

/// Returns whether a name is the one of a secret.
fn is_secret(name: &str) -> bool {
    SECRETS
        .iter()
        .any(|secret| name.eq_ignore_ascii_case(secret))
}

#[cfg(test)]
mod tests;
