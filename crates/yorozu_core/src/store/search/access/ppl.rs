//! Decides whether a query with PPL is certain to read.
//!
//! The commands come from the documentation of OpenSearch 3.10, and the signs from the grammar
//! of the server.

use std::fmt;

/// The commands that can train or store a model. Yorozu searches them in the whole query, also
/// in its texts, because older servers have no comments and could find another command.
const LEARNING: [&str; 3] = ["ad", "kmeans", "ml"];
/// The commands that only read, and the two forms of `search` without its name.
///
/// `rest` is missing, because the plugins of the server decide what it does.
const READING: [&str; 53] = [
    "addcoltotals",
    "addtotals",
    "append",
    "appendcol",
    "appendpipe",
    "bin",
    "chart",
    "convert",
    "dedup",
    "describe",
    "eval",
    "eventstats",
    "expand",
    EXPLAIN,
    "fieldformat",
    "fields",
    "fillnull",
    "flatten",
    "foreach",
    "graphlookup",
    "grok",
    "head",
    "index",
    JOIN,
    "lookup",
    "makeresults",
    "multisearch",
    "mvcombine",
    "mvexpand",
    "nomv",
    "parse",
    "patterns",
    "rare",
    "regex",
    "rename",
    "replace",
    "reverse",
    "rex",
    "search",
    "show",
    "sort",
    "source",
    "spath",
    "stats",
    "streamstats",
    "table",
    "timechart",
    "timewrap",
    "top",
    "transpose",
    "trendline",
    "union",
    "where",
];
const EXPLAIN: &str = "explain";
/// The words between `explain` and its query.
const MODES: [&str; 4] = ["cost", "extended", "simple", "standard"];
const JOIN: &str = "join";
/// The words in front of `join`.
const JOIN_TYPES: [&str; 8] = [
    "anti", "cross", "full", "inner", "left", "outer", "right", "semi",
];

/// Explains why a query is not certain to read.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum Problem {
    /// The query contains the name of a command that can change something.
    Learning(String),
    Unknown(String),
    Missing,
    Open,
}

impl fmt::Display for Problem {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Learning(word) => write!(
                formatter,
                "The query contains the word {word}. The command {} can train or store a model.",
                word.to_ascii_lowercase()
            ),
            Self::Unknown(name) => write!(
                formatter,
                "Yorozu does not know if the command {name} only reads."
            ),
            Self::Missing => formatter
                .write_str("A command is missing at the start, or after one of the signs | and [."),
            Self::Open => formatter.write_str("A text or a comment in the query has no end."),
        }
    }
}

/// What the next word is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Next {
    /// A part of the current command.
    Part,
    /// The first command of the query or of an inner query. The sign `|` can stand before it.
    First,
    /// The command after the sign `|`.
    Command,
    /// The mode or the query after `explain`.
    Explained,
    /// Another word before `join`, or `join`.
    Join,
}

/// Finds the first reason to treat a query as a change.
pub(super) fn problem(query: &str) -> Option<Problem> {
    let mut words = query.split(|character| !is_word(character));
    if let Some(word) = words.find(|word| contains(&LEARNING, word)) {
        return Some(Problem::Learning(word.to_owned()));
    }
    let mut next = Next::First;
    let mut rest = query;
    while let Some(first) = rest.chars().next() {
        let length = if first.is_whitespace() {
            first.len_utf8()
        } else if rest.starts_with("//") {
            line_length(rest)
        } else if let Some(comment) = rest.strip_prefix("/*") {
            match comment.find("*/") {
                Some(end) => end + "/**/".len(),
                None => return Some(Problem::Open),
            }
        } else if next != Next::Part {
            let word = &rest[..rest.find(|sign| !is_word(sign)).unwrap_or(rest.len())];
            next = match next {
                Next::First if first == '|' => Next::Command,
                _ if word.is_empty() => return Some(Problem::Missing),
                Next::Explained if contains(&MODES, word) => Next::First,
                Next::First | Next::Command | Next::Join if contains(&JOIN_TYPES, word) => {
                    Next::Join
                }
                Next::Join if !contains(&[JOIN], word) => {
                    return Some(Problem::Unknown(word.to_owned()));
                }
                _ if !contains(&READING, word) => return Some(Problem::Unknown(word.to_owned())),
                _ if contains(&[EXPLAIN], word) => Next::Explained,
                _ => Next::Part,
            };
            word.len().max(first.len_utf8())
        } else if matches!(first, '\'' | '"' | '`') {
            match text_length(rest, first) {
                Some(length) => length,
                None => return Some(Problem::Open),
            }
        } else {
            next = match first {
                '|' => Next::Command,
                '[' => Next::First,
                _ => Next::Part,
            };
            first.len_utf8()
        };
        rest = &rest[length..];
    }
    (next != Next::Part).then_some(Problem::Missing)
}

fn is_word(character: char) -> bool {
    character.is_alphanumeric() || character == '_'
}

fn contains(words: &[&str], word: &str) -> bool {
    words.iter().any(|other| word.eq_ignore_ascii_case(other))
}

/// Returns the length of a comment until the end of its line. The sign `\` at the end of a line
/// continues the comment.
fn line_length(comment: &str) -> usize {
    let mut is_continued = false;
    let end = comment.char_indices().find(|(_, character)| {
        let is_end = *character == '\r' || (*character == '\n' && !is_continued);
        is_continued = *character == '\\';
        is_end
    });
    end.map_or(comment.len(), |(end, _)| end)
}

/// Returns the length of a text with its quotation marks. Two marks in the text stand for one,
/// and the second one starts another text here.
fn text_length(text: &str, quote: char) -> Option<usize> {
    let mut is_escaped = false;
    for (index, character) in text.char_indices().skip(1) {
        match character {
            _ if is_escaped => is_escaped = false,
            '\\' => is_escaped = true,
            _ if character == quote => return Some(index + quote.len_utf8()),
            _ => {}
        }
    }
    None
}
