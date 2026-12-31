//! Divides the text of the console into tokens and commands.
//!
//! The functions accept every text, also while the user types. They know the texts, the
//! comments, and the regular expressions of JavaScript, so a sign in such a part never
//! ends a command.

use std::ops::Range;

/// A part of the text.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Token {
    pub kind: TokenKind,
    /// The position in bytes.
    pub range: Range<usize>,
}

/// The kind of a [`Token`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum TokenKind {
    Comment,
    /// A text with its quotation marks. The last one can be missing at the end.
    Text,
    /// A regular expression such as `/^a/i`.
    Pattern,
    /// A name or a number.
    Word,
    Sign(char),
}

impl Token {
    /// Returns whether the token is a certain name.
    pub fn is_word(&self, text: &str, word: &str) -> bool {
        self.kind == TokenKind::Word && &text[self.range.clone()] == word
    }

    pub fn is_sign(&self, sign: char) -> bool {
        self.kind == TokenKind::Sign(sign)
    }

    /// Returns the content of a name, or of a text without its quotation marks. The
    /// function keeps the backslashes.
    pub fn content<'a>(&self, text: &'a str) -> &'a str {
        let part = &text[self.range.clone()];
        let mut characters = part.chars();
        match (self.kind, characters.next()) {
            (TokenKind::Text, Some(quote)) => {
                let content = characters.as_str();
                content.strip_suffix(quote).unwrap_or(content)
            }
            _ => part,
        }
    }
}

/// Returns whether a character belongs to a name.
pub(super) fn is_part_of_word(character: char) -> bool {
    character.is_alphanumeric() || matches!(character, '_' | '$')
}

/// Finds the tokens of a text. Spaces are between the tokens.
pub(super) fn tokens(text: &str) -> Vec<Token> {
    find_tokens(text, true)
}

/// Finds the tokens in the content of a comment. The content can be code or a sentence, so
/// it has no comments and no regular expressions, and `don't` starts no text.
pub(super) fn tokens_of_comment(text: &str) -> Vec<Token> {
    find_tokens(text, false)
}

fn find_tokens(text: &str, is_code: bool) -> Vec<Token> {
    let mut tokens: Vec<Token> = Vec::new();
    // A slash after a value is a division, and another slash starts a pattern.
    let mut is_after_value = false;
    let mut start = 0;
    while let Some(first) = text[start..].chars().next() {
        let rest = &text[start..];
        if first.is_whitespace() {
            start += first.len_utf8();
            continue;
        }
        let is_quote = matches!(first, '"' | '\'' | '`')
            && (is_code || !text[..start].ends_with(is_part_of_word));
        let (kind, length) = if is_code && rest.starts_with("//") {
            let length = rest.find('\n').unwrap_or(rest.len());
            (TokenKind::Comment, length)
        } else if let Some(comment) = rest.strip_prefix("/*").filter(|_| is_code) {
            let length = comment.find("*/").map_or(rest.len(), |end| end + 4);
            (TokenKind::Comment, length)
        } else if is_quote {
            (
                TokenKind::Text,
                text_length(rest, first).unwrap_or(rest.len()),
            )
        } else if is_part_of_word(first) {
            let length = rest.find(|character| !is_part_of_word(character));
            (TokenKind::Word, length.unwrap_or(rest.len()))
        } else {
            let pattern = match is_code && first == '/' && !is_after_value {
                true => pattern_length(rest),
                false => None,
            };
            match pattern {
                Some(length) => (TokenKind::Pattern, length),
                None => (TokenKind::Sign(first), first.len_utf8()),
            }
        };
        is_after_value = match kind {
            TokenKind::Comment => is_after_value,
            TokenKind::Sign(sign) => matches!(sign, ')' | ']' | '}'),
            _ => true,
        };
        let range = start..start + length;
        start = range.end;
        tokens.push(Token { kind, range });
    }
    tokens
}

/// Returns whether a text has no quotation mark at its end.
pub(super) fn is_open_text(text: &str) -> bool {
    let quote = text.chars().next();
    quote.is_none_or(|quote| text_length(text, quote).is_none())
}

/// Returns the length of the text at the start, with its quotation marks.
fn text_length(rest: &str, quote: char) -> Option<usize> {
    let mut is_escaped = false;
    let end = rest.char_indices().skip(1).find(|(_, character)| {
        let is_end = *character == quote && !is_escaped;
        is_escaped = *character == '\\' && !is_escaped;
        is_end
    });
    end.map(|(position, _)| position + quote.len_utf8())
}

/// Returns the length of the regular expression at the start. It ends in its line.
fn pattern_length(rest: &str) -> Option<usize> {
    let (mut is_escaped, mut is_in_class) = (false, false);
    for (position, character) in rest.char_indices().skip(1) {
        match character {
            '\n' => return None,
            _ if is_escaped => is_escaped = false,
            '\\' => is_escaped = true,
            '[' => is_in_class = true,
            ']' => is_in_class = false,
            '/' if !is_in_class => {
                let flags = &rest[position + 1..];
                let length = flags.find(|flag: char| !flag.is_ascii_lowercase());
                return Some(position + 1 + length.unwrap_or(flags.len()));
            }
            _ => {}
        }
    }
    None
}

/// Finds the positions of the commands. A command ends at a semicolon, or before a line
/// that starts with `db.`, with `show`, or with `use`. The comments around a command do
/// not belong to it.
pub(super) fn commands(text: &str) -> Vec<Range<usize>> {
    let mut code = tokens(text);
    code.retain(|token| token.kind != TokenKind::Comment);
    let mut commands: Vec<Range<usize>> = Vec::new();
    let mut is_new = true;
    let mut depth = 0_usize;
    let mut previous = 0;
    for (index, token) in code.iter().enumerate() {
        let is_first_in_line = text[previous..token.range.start].contains('\n');
        previous = token.range.end;
        if is_first_in_line && starts_command(text, &code[index..]) {
            is_new = true;
        }
        if is_new {
            depth = 0;
        }
        match token.kind {
            TokenKind::Sign(';') if depth == 0 => {
                is_new = true;
                continue;
            }
            TokenKind::Sign('(' | '[' | '{') => depth += 1,
            TokenKind::Sign(')' | ']' | '}') => depth = depth.saturating_sub(1),
            _ => {}
        }
        match commands.last_mut().filter(|_| !is_new) {
            Some(command) => command.end = token.range.end,
            None => commands.push(token.range.clone()),
        }
        is_new = false;
    }
    commands
}

fn starts_command(text: &str, code: &[Token]) -> bool {
    let [first, second, ..] = code else {
        return false;
    };
    if first.is_word(text, "db") {
        return second.is_sign('.') || second.is_sign('[');
    }
    let is_statement = first.is_word(text, "show") || first.is_word(text, "use");
    let between = &text[first.range.end..second.range.start];
    is_statement && second.kind == TokenKind::Word && !between.contains('\n')
}

/// Finds the command at a position. The rest of the line after a command belongs to the
/// command, but a blank line belongs to no command.
pub(super) fn command_at(text: &str, offset: usize) -> Option<Range<usize>> {
    let commands = commands(text);
    let is_same_line = |range: Range<usize>| {
        text.get(range)
            .is_some_and(|between| !between.contains('\n'))
    };
    let next = commands.partition_point(|command| command.start <= offset);
    let before = next.checked_sub(1).map(|index| commands[index].clone());
    before
        .filter(|before| offset <= before.end || is_same_line(before.end..offset))
        .or_else(|| {
            let after = commands.get(next).cloned();
            after.filter(|after| is_same_line(offset..after.start))
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn split(text: &str) -> Vec<&str> {
        let commands = commands(text).into_iter();
        commands.map(|command| &text[command]).collect()
    }

    #[test]
    fn a_semicolon_or_a_new_line_separates_commands() {
        let text = "db.a.find(); db.b.find()\n  db.c\n    .find({ a: 1 })\n    .limit(5)\n\
             // The last ones: db.x.drop();\nshow dbs\nuse shop\ndb['d'].find();;\n";
        let expected = [
            "db.a.find()",
            "db.b.find()",
            "db.c\n    .find({ a: 1 })\n    .limit(5)",
            "show dbs",
            "use shop",
            "db['d'].find()",
        ];
        assert_eq!(split(text), expected);
        assert_eq!(split(" \n// nothing\n;"), Vec::<&str>::new());
    }

    #[test]
    fn a_text_or_a_comment_never_separates_commands() {
        for text in [
            "db.a.insertOne({ t: 'x;\\';\ndb.b.drop()\n' })",
            "db.a.insertOne({ t: `\ndb.b.drop();\n` })",
            "db.a.find({ t: /;\"[/;]\\/;/i, n: 4 / 2 })",
            "db.a.find({ /* \ndb.b.drop();\n */ a: 1 })",
            "db.a.find({ // x;\n show: 1, db: 2,\n show : 3 })",
        ] {
            assert_eq!(split(text), [text]);
        }
        // The next command is complete although the first one is not.
        assert_eq!(
            split("db.a.find({\ndb.b.find()"),
            ["db.a.find({", "db.b.find()"]
        );
        assert_eq!(
            split("db.a.find('x\ndb.b.drop()"),
            ["db.a.find('x\ndb.b.drop()"]
        );
    }

    #[test]
    fn the_cursor_selects_a_command() {
        let text = "  db.a.find(); // all\n\ndb.b.find()\n  .limit(1)";
        let at = |offset| command_at(text, offset).map(|command| &text[command]);
        assert_eq!(at(0), Some("db.a.find()"));
        assert_eq!(at(14), Some("db.a.find()"));
        assert_eq!(at(21), Some("db.a.find()"));
        assert_eq!(at(22), None);
        assert_eq!(at(23), Some("db.b.find()\n  .limit(1)"));
        assert_eq!(at(text.len()), Some("db.b.find()\n  .limit(1)"));
        assert_eq!(at(text.len() + 1), None);
    }
}
