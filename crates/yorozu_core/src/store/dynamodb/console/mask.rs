//! Hides the secrets in the text of the console.
//!
//! A command can contain temporary credentials of AWS, for example as the attributes of an item.
//! The secret can be far from its name, such as in the values of the placeholders. A command with
//! the name of a secret therefore keeps only the parts that are certainly no values: the words of
//! the language, the names, the placeholders, and the options of the API.

use std::ops::Range;

use serde_json::Value;

use super::{
    parse::parse,
    scan::{Form, Kind, Token, commands, tokens},
    words::{FIELDS, FUNCTIONS, KEYWORDS, STATEMENTS},
};
use crate::store::mask::MASK;

/// The names of the fields with a secret, in lower case. Temporary credentials of AWS use them.
const SECRETS: [&str; 2] = ["secretaccesskey", "sessiontoken"];
/// The fields of the API with values of the user. The values have names of their own, except after
/// a mistake.
const VALUES: [&str; 6] = [
    "ExclusiveStartKey",
    "ExpressionAttributeValues",
    "Item",
    "Key",
    "Keys",
    "Parameters",
];
/// The words before a name. Only expressions have the word `ADD`.
const BEFORE_NAMES: [&str; 13] = [
    "ADD", "AND", "BY", "DELETE", "FROM", "INTO", "NOT", "OR", "REMOVE", "SELECT", "SET", "UPDATE",
    "WHERE",
];
/// The functions that PartiQL does not have.
const EXPRESSION_FUNCTIONS: [&str; 3] =
    ["attribute_exists", "attribute_not_exists", "if_not_exists"];
/// The signs that end a value without quotation marks.
const ENDS: &str = ",;&()[]{}<>";

/// Returns the text of a command for the history. A command with the name of a secret loses its
/// comments, and a placeholder replaces each value.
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
    let text = without_comments(text, &command.tokens);
    match command.form {
        Form::Operation => mask_request(&text),
        Form::Statement | Form::Unknown => mask_expression(&text),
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
    All,
    /// The parts of an expression that are no values.
    Structure,
    Nothing,
}

impl Kept {
    fn of(field: &str) -> Self {
        let is_option = FIELDS.contains(&field) && !VALUES.contains(&field);
        if field == "Statement" || field.ends_with("Expression") {
            Self::Structure
        } else if is_option || field.starts_with('#') {
            // A placeholder with the sign `#` has the name of an attribute.
            Self::All
        } else {
            Self::Nothing
        }
    }
}

/// Hides the values in the body of an operation.
fn mask_request(text: &str) -> String {
    let commands = commands(text);
    // The first token is the name of the operation.
    let tokens = commands
        .first()
        .map_or(&[][..], |command| &command.tokens[1..]);
    let mut masked = Edited::new(text, 0);
    let (mut kept, mut open) = (Kept::Nothing, Vec::new());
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
                kept = field.map_or(Kept::Nothing, |field| Kept::of(&field));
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
                    (Kept::Structure, Ok(expression)) => {
                        let expression = Value::from(mask_expression(&expression));
                        masked.replace(range, &expression.to_string());
                    }
                    (Kept::Structure | Kept::Nothing, _) => masked.replace(range, MASK),
                }
            }
        }
        index = next;
    }
    masked.finish()
}

/// Hides the values of a statement or of an expression. Each word at another place than a name
/// counts as a value, because the user can forget the quotation marks.
fn mask_expression(text: &str) -> String {
    let text = without_comments(text, &tokens(text));
    let expression = Expression {
        tokens: tokens(&text),
        text: &text,
    };
    expression.mask()
}

/// What the next word of an expression is.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Next {
    /// The name of an attribute or of a table.
    Name,
    /// A value, except after a sign that continues the name before it.
    Path,
    Value,
}

/// An expression without comments.
struct Expression<'a> {
    text: &'a str,
    tokens: Vec<Token>,
}

impl Expression<'_> {
    fn mask(&self) -> String {
        let mut masked = Edited::new(self.text, 0);
        // The open brackets, each with what follows the last one.
        let mut open: Vec<(char, Next)> = Vec::new();
        let (mut next, mut is_range) = (Next::Name, false);
        let mut index = 0;
        while let Some(token) = self.tokens.get(index) {
            let mut length = 1;
            let mut is_value = false;
            next = match token.kind {
                Kind::Sign(sign @ (':' | '#')) if self.is_placeholder(index, &open) => {
                    length = 2;
                    match sign {
                        '#' => Next::Path,
                        _ => Next::Value,
                    }
                }
                Kind::Sign('(') => {
                    open.push(('(', Next::Value));
                    let is_argument = index > 0 && self.is_function(index - 1);
                    match next == Next::Name || is_argument {
                        true => Next::Name,
                        false => Next::Value,
                    }
                }
                Kind::Sign('{') => {
                    open.push(('{', Next::Value));
                    Next::Name
                }
                // The position in a list, such as in `a[0]`.
                Kind::Sign('[') if next == Next::Path && self.is_attached(index) => {
                    open.push(('[', Next::Path));
                    Next::Name
                }
                Kind::Sign('[') => {
                    open.push(('[', Next::Value));
                    Next::Value
                }
                // The command comes from the history.
                Kind::Sign('<') if self.text[token.range.start..].starts_with(MASK) => {
                    length = tokens(MASK).len();
                    Next::Value
                }
                // A set starts with `<<`.
                Kind::Sign('<') if self.is_double(index) => {
                    length = 2;
                    open.push(('<', Next::Value));
                    Next::Value
                }
                Kind::Sign(')' | ']' | '}') => open.pop().map_or(Next::Value, |(_, next)| next),
                Kind::Sign('>') if self.is_double(index) => {
                    length = 2;
                    open.pop();
                    Next::Value
                }
                Kind::Sign(',') => match open.last() {
                    None | Some(('{', _)) => Next::Name,
                    Some(_) => Next::Value,
                },
                Kind::Sign('.') if next == Next::Path => Next::Name,
                Kind::Sign('+' | '-' | '/') if next != Next::Name => {
                    is_value = self.is_attached(index + 1) && self.is_word(index + 1);
                    Next::Value
                }
                Kind::Sign(_) => Next::Value,
                Kind::Word if self.is_keyword(index) => {
                    let is = |keyword| token.is(self.text, keyword);
                    // The second value of `BETWEEN` follows `AND`.
                    let is_second = is_range && is("AND");
                    is_range = is("BETWEEN") || (is_range && !is_second);
                    match !is_second && BEFORE_NAMES.into_iter().any(is) {
                        true => Next::Name,
                        false => Next::Value,
                    }
                }
                Kind::Word if self.is_function(index) => Next::Value,
                // The name of a field in an object.
                Kind::Text if next == Next::Name && self.is_sign(index + 1, ':') => Next::Value,
                Kind::Word | Kind::Name if self.is_name(index, next) => Next::Path,
                _ => {
                    is_value = true;
                    Next::Value
                }
            };
            if is_value {
                length = self.value_length(index);
                let last = &self.tokens[index + length - 1];
                masked.replace(token.range.start..last.range.end, MASK);
            }
            index += length;
        }
        masked.finish()
    }

    fn word(&self, index: usize) -> &str {
        &self.text[self.tokens[index].range.clone()]
    }

    fn is_word(&self, index: usize) -> bool {
        let token = self.tokens.get(index);
        token.is_some_and(|token| token.kind == Kind::Word)
    }

    fn is_sign(&self, index: usize, sign: char) -> bool {
        let token = self.tokens.get(index);
        token.is_some_and(|token| token.is_sign(sign))
    }

    /// Returns whether a token follows another one without a space.
    fn is_attached(&self, index: usize) -> bool {
        let before = index
            .checked_sub(1)
            .and_then(|index| self.tokens.get(index));
        let pair = before.zip(self.tokens.get(index));
        pair.is_some_and(|(before, token)| before.range.end == token.range.start)
    }

    /// Returns whether a sign follows the same one without a space.
    fn is_double(&self, index: usize) -> bool {
        self.is_attached(index + 1) && self.tokens[index].kind == self.tokens[index + 1].kind
    }

    /// Returns whether a token is a sign inside of a value without quotation marks.
    fn is_inside(&self, index: usize) -> bool {
        let token = self.tokens.get(index);
        let is_part =
            |token: &Token| matches!(token.kind, Kind::Sign(sign) if !ENDS.contains(sign));
        self.is_attached(index) && token.is_some_and(is_part)
    }

    /// Returns whether a token is a word of the language. A value can start with the same
    /// letters, such as `set/a+b`.
    fn is_keyword(&self, index: usize) -> bool {
        let words = KEYWORDS.iter().flat_map(|words| words.split(' '));
        let mut words = words.chain(STATEMENTS).chain(BEFORE_NAMES);
        let token = &self.tokens[index];
        !self.is_inside(index + 1) && words.any(|word| token.is(self.text, word))
    }

    fn is_function(&self, index: usize) -> bool {
        let mut functions = FUNCTIONS.into_iter().chain(EXPRESSION_FUNCTIONS);
        let token = &self.tokens[index];
        self.is_sign(index + 1, '(') && functions.any(|function| token.is(self.text, function))
    }

    /// Returns whether a sign starts a placeholder, such as `:a` or `#a`. The same sign can
    /// separate the name of a field from its value.
    fn is_placeholder(&self, index: usize, open: &[(char, Next)]) -> bool {
        let before = index.checked_sub(1).map(|index| self.tokens[index].kind);
        let is_in_object = matches!(open.last(), Some(('{', _)));
        let can_start = match before {
            None | Some(Kind::Sign(_)) => true,
            Some(_) => !is_in_object && !self.is_attached(index),
        };
        can_start && self.is_attached(index + 1) && self.is_word(index + 1)
    }

    /// Returns whether a word or a text between quotation marks is a name. The name of a secret
    /// is no value at every place.
    fn is_name(&self, index: usize, next: Next) -> bool {
        let word = self.word(index);
        // A name without its last quotation mark contains the next parts of the expression.
        let is_complete = self.tokens[index].is_closed && !word.contains(['\'', '=']);
        let name = word.trim_matches('"').to_ascii_lowercase();
        is_complete && (next == Next::Name || SECRETS.contains(&name.as_str()))
    }

    /// Returns the number of the tokens in a value. A value without quotation marks can contain
    /// signs, such as `a/b+c=`.
    fn value_length(&self, index: usize) -> usize {
        let is_quoted = matches!(self.tokens[index].kind, Kind::Text | Kind::Name);
        let is_sign =
            |index: usize| matches!(self.tokens.get(index).map(|t| t.kind), Some(Kind::Sign(_)));
        let is_part = |index: &usize| match is_sign(*index) {
            true => !is_quoted && self.is_inside(*index),
            false => self.is_attached(*index),
        };
        1 + (index + 1..).take_while(is_part).count()
    }
}

#[cfg(test)]
mod tests;
