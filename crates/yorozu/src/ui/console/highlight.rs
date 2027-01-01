//! The colors for the languages of the consoles.
//!
//! The highlighter of the library has no definition for Cypher, for the commands of Redis, for
//! the requests of a search engine, for PartiQL, and for the Cassandra Query Language. An editor cannot return to the highlighter of the
//! library after it got another one, so the module also has the colors for JavaScript.
//!
//! A short scan of the text finds the words, the texts, and the comments. The scan runs
//! again after every change, so the editor scans only the beginning of a very long text.

mod statements;

use std::{ops::Range, rc::Rc};

use gpui_kit::{
    Context, HighlightStyle, SharedString, Window,
    component::input::{
        FoldRange, HighlightStyleResolver, InputEdit, InputHighlighter, InputHighlighterFactory,
        Rope,
    },
};
use yorozu_core::StoreKind;

/// The languages of the highlighter.
pub(super) const CYPHER: &str = "cypher";
pub(super) const REDIS: &str = "redis";
pub(super) const JAVASCRIPT: &str = "javascript";
pub(in crate::ui) const SEARCH: &str = "search";
pub(in crate::ui) const PARTIQL: &str = "partiql";
pub(in crate::ui) const CQL: &str = "cql";

/// The largest text with colors in bytes. A scan of a longer text delays the next letter.
const SCAN_LIMIT: usize = 200_000;

/// The keywords of Cypher in upper case.
const KEYWORDS: &[&str] = &[
    "ALL",
    "AND",
    "ANY",
    "AS",
    "ASC",
    "ASCENDING",
    "BY",
    "CALL",
    "CASE",
    "CONSTRAINT",
    "CONTAINS",
    "CREATE",
    "CSV",
    "DELETE",
    "DESC",
    "DESCENDING",
    "DETACH",
    "DISTINCT",
    "DROP",
    "ELSE",
    "END",
    "ENDS",
    "EXISTS",
    "EXPLAIN",
    "FOR",
    "FOREACH",
    "FROM",
    "HEADERS",
    "IF",
    "IN",
    "INDEX",
    "IS",
    "LIMIT",
    "LOAD",
    "MATCH",
    "MERGE",
    "NONE",
    "NOT",
    "ON",
    "OPTIONAL",
    "OR",
    "ORDER",
    "PROFILE",
    "REMOVE",
    "REQUIRE",
    "RETURN",
    "SET",
    "SHOW",
    "SINGLE",
    "SKIP",
    "STARTS",
    "THEN",
    "UNION",
    "UNIQUE",
    "UNWIND",
    "USE",
    "USING",
    "WHEN",
    "WHERE",
    "WITH",
    "XOR",
    "YIELD",
];
const CONSTANTS: &[&str] = &["TRUE", "FALSE", "NULL"];
/// The keywords that the shell of MongoDB accepts or reports as not supported.
const SCRIPT_KEYWORDS: &[&str] = &[
    "const", "db", "else", "for", "function", "if", "let", "new", "return", "use", "var", "while",
];
const SCRIPT_CONSTANTS: &[&str] = &[
    "false",
    "Infinity",
    "MaxKey",
    "MinKey",
    "NaN",
    "null",
    "true",
    "undefined",
];

/// The methods that start a request of a search engine.
const METHODS: &[&str] = &["DELETE", "GET", "HEAD", "PATCH", "POST", "PUT"];
const JSON_CONSTANTS: &[&str] = &["false", "null", "true"];
/// The sign around a text that contains line breaks and quotation marks.
const LONG_QUOTE: &str = "\"\"\"";

/// A part of the text with the name of its style.
type Token = (Range<usize>, &'static str);

/// Returns whether an editor needs the highlighters of the module for a text that it only shows.
/// The highlighter of the library knows JavaScript, and shows more parts of it.
pub(in crate::ui) fn is_own_language(kind: StoreKind) -> bool {
    matches!(
        kind,
        StoreKind::Search | StoreKind::DynamoDb | StoreKind::Cassandra
    )
}

/// Creates the highlighters of the editor.
pub(in crate::ui) fn factory() -> InputHighlighterFactory {
    Rc::new(|language| {
        let (language, scan): (_, fn(&str) -> Vec<Token>) = match language {
            CYPHER => (CYPHER, cypher),
            REDIS => (REDIS, redis),
            JAVASCRIPT => (JAVASCRIPT, javascript),
            SEARCH => (SEARCH, search),
            PARTIQL => (PARTIQL, statements::partiql),
            CQL => (CQL, statements::cql),
            _ => return None,
        };
        Some(Box::new(Highlighter {
            language,
            scan,
            tokens: Vec::new(),
        }))
    })
}

struct Highlighter {
    language: &'static str,
    scan: fn(&str) -> Vec<Token>,
    tokens: Vec<Token>,
}

impl InputHighlighter for Highlighter {
    fn language(&self) -> SharedString {
        self.language.into()
    }

    fn update(
        &mut self,
        _: Option<InputEdit>,
        text: &Rope,
        _: bool,
        _: &mut Window,
        _: &mut Context<gpui_kit::base::input::EditorState>,
    ) {
        let mut text = text.to_string();
        if text.len() > SCAN_LIMIT {
            text.truncate(text.floor_char_boundary(SCAN_LIMIT));
        }
        self.tokens = (self.scan)(&text);
    }

    fn styles(
        &self,
        range: &Range<usize>,
        resolver: &dyn HighlightStyleResolver,
    ) -> Vec<(Range<usize>, HighlightStyle)> {
        cover(&self.tokens, range)
            .into_iter()
            .map(|(part, name)| {
                let style = name.and_then(|name| resolver.style(name));
                (part, style.unwrap_or_default())
            })
            .collect()
    }

    fn fold_ranges(&self, _: &Rope) -> Vec<FoldRange> {
        Vec::new()
    }
}

/// Divides a range into parts with and without a style. The parts have no space between
/// them.
fn cover(tokens: &[Token], range: &Range<usize>) -> Vec<(Range<usize>, Option<&'static str>)> {
    let first = tokens.partition_point(|(token, _)| token.end <= range.start);
    let mut parts = Vec::new();
    let mut position = range.start;
    for (token, name) in &tokens[first..] {
        if token.start >= range.end {
            break;
        }
        let (start, end) = (token.start.max(range.start), token.end.min(range.end));
        if position < start {
            parts.push((position..start, None));
        }
        parts.push((start..end, Some(*name)));
        position = end;
    }
    if position < range.end {
        parts.push((position..range.end, None));
    }
    parts
}

/// Returns the length of the text in quotation marks at the start of a text.
fn quoted(text: &str, has_escapes: bool) -> usize {
    let mut characters = text.char_indices();
    let quote = characters.next().map(|(_, quote)| quote);
    while let Some((position, character)) = characters.next() {
        if character == '\\' && has_escapes {
            characters.next();
        } else if Some(character) == quote {
            return position + character.len_utf8();
        }
    }
    text.len()
}

/// Returns the length of the characters at the start of a text that belong together.
fn length(text: &str, is_part: impl Fn(char) -> bool) -> usize {
    text.find(|character| !is_part(character))
        .unwrap_or(text.len())
}

fn is_word(character: char) -> bool {
    character.is_alphanumeric() || character == '_'
}

fn cypher(text: &str) -> Vec<Token> {
    scan(text, cypher_word)
}

fn javascript(text: &str) -> Vec<Token> {
    scan(text, script_word)
}

/// Finds the parts of a language with the comments and the texts of C. `word` returns the
/// style of the word at a range.
fn scan(text: &str, word: fn(&str, Range<usize>) -> Option<&'static str>) -> Vec<Token> {
    let mut tokens: Vec<Token> = Vec::new();
    let mut position = 0;
    while let Some(first) = text[position..].chars().next() {
        let rest = &text[position..];
        let (size, name) = match first {
            '/' if rest.starts_with("//") => (length(rest, |part| part != '\n'), Some("comment")),
            '/' if rest.starts_with("/*") => {
                let end = rest[2..].find("*/").map(|end| end + 4);
                (end.unwrap_or(rest.len()), Some("comment"))
            }
            '"' | '\'' => (quoted(rest, true), Some("string")),
            // Backticks permit every character in a name.
            '`' => (quoted(rest, false), Some("property")),
            // A parameter of Cypher, or an operator of MongoDB.
            '$' => (1 + length(&rest[1..], is_word), Some("attribute")),
            digit if digit.is_ascii_digit() => {
                let is_number = |part: char| part.is_ascii_alphanumeric();
                (length(rest, is_number), Some("number"))
            }
            letter if is_word(letter) => {
                let size = length(rest, is_word);
                (size, word(text, position..position + size))
            }
            other => (other.len_utf8(), None),
        };
        if let Some(name) = name {
            tokens.push((position..position + size, name));
        }
        position += size;
    }
    tokens
}

/// Returns the last character before a position that is not a space.
fn before(text: &str, position: usize) -> Option<char> {
    text[..position].trim_end().chars().next_back()
}

/// Returns the style of a word of Cypher.
fn cypher_word(text: &str, range: Range<usize>) -> Option<&'static str> {
    // A name after a dot or a colon can be equal to a keyword.
    match before(text, range.start) {
        Some('.') => return Some("property"),
        Some(':' | '|') => return Some("type"),
        _ => {}
    }
    let word = text[range.clone()].to_ascii_uppercase();
    if CONSTANTS.contains(&word.as_str()) {
        Some("constant")
    } else if KEYWORDS.contains(&word.as_str()) {
        Some("keyword")
    } else if text[range.end..].trim_start().starts_with('(') {
        Some("function")
    } else {
        None
    }
}

/// Returns the style of a word of the MongoDB shell.
fn script_word(text: &str, range: Range<usize>) -> Option<&'static str> {
    let (word, rest) = (&text[range.clone()], text[range.end..].trim_start());
    if rest.starts_with('(') {
        Some("function")
    } else if rest.starts_with(':') || before(text, range.start) == Some('.') {
        Some("property")
    } else if SCRIPT_CONSTANTS.contains(&word) {
        Some("constant")
    } else if SCRIPT_KEYWORDS.contains(&word) {
        Some("keyword")
    } else {
        None
    }
}

fn redis(text: &str) -> Vec<Token> {
    let mut tokens: Vec<Token> = Vec::new();
    let mut start = 0;
    for line in text.split_inclusive('\n') {
        redis_line(line, start, &mut tokens);
        start += line.len();
    }
    tokens
}

/// Finds the parts of a command. The first word is the name of the command.
fn redis_line(line: &str, start: usize, tokens: &mut Vec<Token>) {
    let mut position = line.len() - line.trim_start().len();
    if line[position..].starts_with('#') {
        tokens.push((start + position..start + line.trim_end().len(), "comment"));
        return;
    }
    let mut is_command = true;
    while let Some(first) = line[position..].chars().next() {
        let rest = &line[position..];
        if first.is_whitespace() {
            position += first.len_utf8();
            continue;
        }
        let size = match first {
            '"' | '\'' => quoted(rest, true),
            _ => length(rest, |part| !part.is_whitespace()),
        };
        let name = match first {
            _ if is_command => Some("keyword"),
            '"' | '\'' => Some("string"),
            _ if rest[..size].parse::<f64>().is_ok() => Some("number"),
            _ => None,
        };
        is_command = false;
        if let Some(name) = name {
            tokens.push((start + position..start + position + size, name));
        }
        position += size;
    }
}

/// Finds the parts of the requests of a search engine: a line with a method and a path, and a
/// body with JSON and comments.
fn search(text: &str) -> Vec<Token> {
    let mut tokens: Vec<Token> = Vec::new();
    let mut position = 0;
    let mut is_line_start = true;
    while let Some(first) = text[position..].chars().next() {
        let rest = &text[position..];
        if first.is_whitespace() {
            is_line_start |= first == '\n';
            position += first.len_utf8();
            continue;
        }
        if std::mem::replace(&mut is_line_start, false)
            && let Some((method, path)) = request_line(rest)
        {
            tokens.push((position..position + method, "keyword"));
            if !path.is_empty() {
                tokens.push((position + path.start..position + path.end, "function"));
            }
            position += path.end;
            continue;
        }
        let line = length(rest, |part| part != '\n');
        let (size, name) = match first {
            '#' => (line, Some("comment")),
            '/' if rest.starts_with("//") => (line, Some("comment")),
            '/' if rest.starts_with("/*") => {
                let end = rest[2..].find("*/").map(|end| end + 4);
                (end.unwrap_or(rest.len()), Some("comment"))
            }
            '"' => {
                let size = match rest.strip_prefix(LONG_QUOTE) {
                    Some(content) => match content.find(LONG_QUOTE) {
                        Some(end) => end + LONG_QUOTE.len() * 2,
                        None => rest.len(),
                    },
                    // JSON has no line break in a text, so the next line starts again.
                    None => quoted(&rest[..line], true),
                };
                let is_name = rest[size..].trim_start().starts_with(':');
                (size, Some(if is_name { "property" } else { "string" }))
            }
            '-' | '0'..='9' => {
                let is_number = |part: char| part.is_ascii_alphanumeric() || "+-.".contains(part);
                (length(rest, is_number), Some("number"))
            }
            letter if is_word(letter) => {
                let size = length(rest, is_word);
                let is_constant = JSON_CONSTANTS.contains(&&rest[..size]);
                (size, is_constant.then_some("constant"))
            }
            other => (other.len_utf8(), None),
        };
        if let Some(name) = name {
            tokens.push((position..position + size, name));
        }
        position += size;
    }
    tokens
}

/// Returns the length of the method at the start of a text, and the range of the path. The
/// range is empty without a path.
fn request_line(text: &str) -> Option<(usize, Range<usize>)> {
    let line = &text[..length(text, |part| part != '\n')];
    let method = length(line, |part| !part.is_whitespace());
    let is_method = |name: &&str| name.eq_ignore_ascii_case(&line[..method]);
    METHODS.iter().find(|name| is_method(name))?;
    let start = method + length(&line[method..], char::is_whitespace);
    let size = match line[start..].starts_with('#') {
        true => 0,
        false => length(&line[start..], |part| !part.is_whitespace()),
    };
    Some((method, start..start + size))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parts(text: &str, tokens: &[Token]) -> Vec<(String, &'static str)> {
        let tokens = tokens.iter();
        tokens
            .map(|(range, name)| (text[range.clone()].to_owned(), *name))
            .collect()
    }

    #[test]
    fn cypher_has_keywords_labels_and_texts() {
        let text =
            "match (n:Order {id: 7}) // all; \"x\"\nWHERE n.set = \"a\\\"b\" RETURN count(n), $p";
        let tokens = cypher(text);
        let expected = [
            ("match", "keyword"),
            ("Order", "type"),
            ("7", "number"),
            ("// all; \"x\"", "comment"),
            ("WHERE", "keyword"),
            ("set", "property"),
            ("\"a\\\"b\"", "string"),
            ("RETURN", "keyword"),
            ("count", "function"),
            ("$p", "attribute"),
        ];
        let expected = expected.map(|(part, name)| (part.to_owned(), name));
        assert_eq!(parts(text, &tokens), expected);
    }

    #[test]
    fn the_shell_has_functions_fields_and_operators() {
        let text = "db.orders.find({ total: { $gt: 9 }, 'a': null }) /* x */";
        let expected = [
            ("db", "keyword"),
            ("orders", "property"),
            ("find", "function"),
            ("total", "property"),
            ("$gt", "attribute"),
            ("9", "number"),
            ("'a'", "string"),
            ("null", "constant"),
            ("/* x */", "comment"),
        ];
        let expected = expected.map(|(part, name)| (part.to_owned(), name));
        assert_eq!(parts(text, &javascript(text)), expected);
    }

    #[test]
    fn redis_has_a_command_at_the_start_of_a_line() {
        let text = "# all\n SET a \"b c\"\nEXPIRE get 60";
        let expected = [
            ("# all", "comment"),
            ("SET", "keyword"),
            ("\"b c\"", "string"),
            ("EXPIRE", "keyword"),
            ("60", "number"),
        ];
        let expected = expected.map(|(part, name)| (part.to_owned(), name));
        assert_eq!(parts(text, &redis(text)), expected);
    }

    #[test]
    fn a_request_has_a_method_a_path_and_json() {
        let text = "# all\nget /orders/_search?size=5 // x\n{\"query\": {\"a\": [-1.5e+3, true, \
                    \"GET /x\"]}}\n/* DELETE /b */\nPOST _sql\n{\"query\" : \"\"\"a \"b\"\nDELETE /c\n\"\"\"}\n\
                    HEAD # none";
        let expected = [
            ("# all", "comment"),
            ("get", "keyword"),
            ("/orders/_search?size=5", "function"),
            ("// x", "comment"),
            ("\"query\"", "property"),
            ("\"a\"", "property"),
            ("-1.5e+3", "number"),
            ("true", "constant"),
            ("\"GET /x\"", "string"),
            ("/* DELETE /b */", "comment"),
            ("POST", "keyword"),
            ("_sql", "function"),
            ("\"query\"", "property"),
            ("\"\"\"a \"b\"\nDELETE /c\n\"\"\"", "string"),
            ("HEAD", "keyword"),
            ("# none", "comment"),
        ];
        let expected = expected.map(|(part, name)| (part.to_owned(), name));
        assert_eq!(parts(text, &search(text)), expected);
    }

    #[test]
    fn a_text_of_json_ends_with_its_line() {
        let text = "{\"a\": \"b\n\"c\": 1}\nGET /";
        let expected = [
            ("\"a\"", "property"),
            ("\"b", "string"),
            ("\"c\"", "property"),
            ("1", "number"),
            ("GET", "keyword"),
            ("/", "function"),
        ];
        let expected = expected.map(|(part, name)| (part.to_owned(), name));
        assert_eq!(parts(text, &search(text)), expected);
    }

    #[test]
    fn a_text_without_an_end_does_not_stop_the_scan() {
        let texts = [
            "\"a",
            "/* a",
            "`あ",
            "'\\",
            "$",
            "あ é",
            "\"\"\"あ",
            "\"\\",
            "GET",
            "PUT あ",
            "-",
        ];
        for text in texts {
            for tokens in [cypher(text), javascript(text), redis(text), search(text)] {
                assert!(
                    tokens
                        .iter()
                        .all(|(range, _)| text.get(range.clone()).is_some())
                );
            }
        }
    }

    #[test]
    fn the_parts_cover_a_range() {
        let tokens = [(2..4, "keyword"), (6..8, "string")];
        let expected = [
            (3..4, Some("keyword")),
            (4..6, None),
            (6..7, Some("string")),
        ];
        assert_eq!(cover(&tokens, &(3..7)), expected);
        assert_eq!(cover(&tokens, &(9..12)), [(9..12, None)]);
        assert!(cover(&tokens, &(5..5)).is_empty());
    }
}
