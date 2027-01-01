//! The commands that the servers understand. Each server knows only a few commands of its
//! product.

#[path = "console/cassandra.rs"]
mod cassandra;
#[path = "console/documents.rs"]
mod documents;
#[path = "console/graph.rs"]
mod graph;
#[path = "console/keys.rs"]
mod keys;

use std::ops::Range;

use yorozu_core::{
    Access, Candidate, CandidateKind, Command, Data, Error, Permit, Reply, Suggestions,
};

/// The largest number of documents or rows in one part of a result.
const BATCH: usize = 100;
/// The largest number of names in a suggestion.
const MAX_CANDIDATES: usize = 50;
/// Replaces a password.
const HIDDEN: &str = "<hidden>";
const QUOTES: [char; 3] = ['"', '\'', '`'];

/// Whether the end of a line also ends a command.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum LineEnd {
    /// The command continues only if the next line starts with a dot.
    Ends,
    Continues,
}

/// Finds the commands between the semicolons. Texts, comments, and brackets can contain
/// semicolons too.
fn split(text: &str, line_end: LineEnd) -> Vec<Range<usize>> {
    let mut commands = Vec::new();
    let mut command: Option<Range<usize>> = None;
    let (mut position, mut depth) = (0, 0_usize);
    while let Some(character) = text[position..].chars().next() {
        let rest = &text[position..];
        let mut length = character.len_utf8();
        if let Some(comment) = comment(rest) {
            position += comment;
            continue;
        }
        let ends_line =
            character == '\n' && line_end == LineEnd::Ends && !rest.trim_start().starts_with('.');
        if depth == 0 && (character == ';' || ends_line) {
            commands.extend(command.take());
        } else if !character.is_whitespace() {
            match character {
                '(' | '[' | '{' => depth += 1,
                ')' | ']' | '}' => depth = depth.saturating_sub(1),
                quote if QUOTES.contains(&quote) => length = quoted(rest),
                _ => {}
            }
            let start = command.map_or(position, |command| command.start);
            command = Some(start..position + length);
        }
        position += length;
    }
    commands.extend(command);
    commands
}

/// Returns the length of the comment at the start of a text.
fn comment(text: &str) -> Option<usize> {
    if text.starts_with("//") {
        return Some(text.find('\n').unwrap_or(text.len()));
    }
    let rest = text.strip_prefix("/*")?;
    Some(rest.find("*/").map_or(text.len(), |end| end + 4))
}

/// Returns the length of the text in quotation marks at the start of a text.
fn quoted(text: &str) -> usize {
    let mut characters = text.char_indices();
    let quote = characters.next().map(|(_, quote)| quote);
    while let Some((position, character)) = characters.next() {
        if character == '\\' {
            characters.next();
        } else if Some(character) == quote {
            return position + character.len_utf8();
        }
    }
    text.len()
}

/// Returns the commands of a selection. An empty selection is the position of the cursor.
fn select(
    text: &str,
    selection: Range<usize>,
    split: impl Fn(&str) -> Vec<Range<usize>>,
) -> Vec<Range<usize>> {
    if !selection.is_empty() {
        let selected = text.get(selection.clone()).unwrap_or_default();
        let commands = split(selected).into_iter();
        return commands
            .map(|range| selection.start + range.start..selection.start + range.end)
            .collect();
    }
    let commands = split(text);
    let before = commands
        .iter()
        .rfind(|range| range.start <= selection.start);
    before.or(commands.first()).cloned().into_iter().collect()
}

/// Creates a command from its position.
fn command(
    text: &str,
    range: Range<usize>,
    check: impl Fn(&str) -> (Access, Option<String>),
) -> Command {
    let text = &text[range.clone()];
    let (access, danger) = check(text);
    Command {
        range,
        text: text.to_owned(),
        access,
        danger,
    }
}

/// Refuses a command that can change something without the permission.
fn check_permit(command: &Command, permit: Option<Permit>) -> Result<(), Error> {
    if command.access == Access::Write && permit.is_none() {
        return Err(Error::Protected);
    }
    Ok(())
}

/// Divides a result into replies of a limited size.
fn replies<T>(mut items: Vec<T>, limit: usize, reply: impl Fn(Vec<T>) -> Reply) -> Vec<Reply> {
    let is_truncated = items.len() > limit;
    items.truncate(limit);
    let mut replies = Vec::new();
    while items.len() > BATCH {
        let rest = items.split_off(BATCH);
        replies.push(reply(std::mem::replace(&mut items, rest)));
    }
    // An empty result also needs a reply, because it has columns.
    replies.push(reply(items));
    if is_truncated {
        replies.push(Reply::Truncated);
    }
    replies
}

fn table(columns: Vec<String>, rows: Vec<Vec<Data>>, limit: usize) -> Vec<Reply> {
    let columns: std::sync::Arc<[String]> = columns.into();
    replies(rows, limit, |rows| Reply::Rows {
        columns: columns.clone(),
        rows,
    })
}

/// Returns the start of the word before the cursor.
fn word_start(text: &str, offset: usize, is_part: impl Fn(char) -> bool) -> usize {
    let before = &text[..text.floor_char_boundary(offset)];
    before.trim_end_matches(is_part).len()
}

/// Returns the names that contain the typed text. A name that starts with the text comes
/// first.
fn suggest(
    text: &str,
    range: Range<usize>,
    names: impl IntoIterator<Item = String>,
    kind: CandidateKind,
) -> Suggestions {
    let typed = text.get(range.clone()).unwrap_or_default().to_lowercase();
    let names = names.into_iter();
    let names = names.filter(|name| name.to_lowercase().contains(&typed));
    let mut names: Vec<String> = names.collect();
    names.sort_by_cached_key(|name| (!name.to_lowercase().starts_with(&typed), name.clone()));
    names.truncate(MAX_CANDIDATES);
    let candidates = names.into_iter().map(|name| Candidate {
        label: name.clone(),
        insert: name,
        kind,
        detail: String::new(),
    });
    Suggestions {
        range,
        candidates: candidates.collect(),
    }
}

/// Hides the texts in quotation marks that follow a word, such as `pwd: "secret"` or
/// `PASSWORD = 'secret'`.
fn mask_after(text: &str, word: &str) -> String {
    let lower = text.to_ascii_lowercase();
    let mut masked = String::with_capacity(text.len());
    let mut position = 0;
    while let Some(found) = lower[position..].find(word) {
        let end = position + found + word.len();
        // The word can have quotation marks too.
        let rest = text[end..].trim_start_matches(['"', '\'']);
        let rest =
            rest.trim_start_matches(|part: char| part.is_whitespace() || matches!(part, ':' | '='));
        let start = text.len() - rest.len();
        masked.push_str(&text[position..start]);
        position = start;
        if let Some(quote) = rest.chars().next().filter(|first| QUOTES.contains(first)) {
            masked.push_str(&format!("{quote}{HIDDEN}{quote}"));
            position += quoted(rest);
        }
    }
    masked.push_str(&text[position..]);
    masked
}
