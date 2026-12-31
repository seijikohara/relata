//! Suggests commands and the names of keys.

use std::{
    collections::{BTreeSet, HashMap},
    sync::{Mutex, OnceLock},
};

use redis::Value;

use super::{
    KeyName,
    commands::CommandTable,
    reply::{items, text},
    wire::{Wire, command, field},
    words::quote,
};
use crate::{Candidate, CandidateKind, Suggestions, connection::lock};

/// The largest number of candidates.
const MAX_CANDIDATES: usize = 200;
/// The largest number of names that the store remembers for each database.
const MAX_SEEN: usize = 5_000;

/// What the commands do, by their names in lower case. A part of a command has a name such
/// as `config|get`.
pub(super) type Descriptions = HashMap<String, String>;

/// Reads the descriptions of the commands. An old server has none.
pub(super) async fn describe(wire: &Wire, target: &OnceLock<Descriptions>) {
    if let Ok(answer) = wire.send(&command(["COMMAND", "DOCS"])).await {
        let mut descriptions = Descriptions::new();
        collect(answer, &mut descriptions);
        let _ = target.set(descriptions);
    }
}

fn collect(answer: Value, descriptions: &mut Descriptions) {
    let mut items = items(answer).into_iter();
    while let (Some(name), Some(details)) = (items.next(), items.next()) {
        let Some(name) = text(&name) else { continue };
        if let Some(summary) = field(&details, "summary").and_then(text) {
            descriptions.insert(name.to_ascii_lowercase(), summary);
        }
        if let Some(parts) = field(&details, "subcommands") {
            collect(parts.clone(), descriptions);
        }
    }
}

/// The names of the keys that the user saw.
#[derive(Debug, Default)]
pub(super) struct SeenKeys(Mutex<HashMap<u32, BTreeSet<KeyName>>>);

impl SeenKeys {
    /// Remembers names. New names replace the old ones after the limit.
    pub fn add<'a>(&self, database: u32, names: impl IntoIterator<Item = &'a KeyName>) {
        let mut seen = lock(&self.0);
        let seen = seen.entry(database).or_default();
        for name in names {
            if seen.len() >= MAX_SEEN {
                seen.clear();
            }
            seen.insert(name.clone());
        }
    }

    fn with<T>(
        &self,
        database: u32,
        work: impl FnOnce(&mut dyn Iterator<Item = &KeyName>) -> T,
    ) -> T {
        let seen = lock(&self.0);
        work(&mut seen.get(&database).into_iter().flatten())
    }
}

/// Suggests texts for the word at the position in bytes.
pub(super) fn suggest(
    script: &str,
    offset: usize,
    table: &CommandTable,
    descriptions: Option<&Descriptions>,
    seen: &SeenKeys,
    database: u32,
) -> Suggestions {
    let before = &script[..script.floor_char_boundary(offset)];
    let line_start = before.rfind('\n').map_or(0, |end| end + 1);
    let line = &before[line_start..];
    let word_start = line.rfind(char::is_whitespace).map_or(0, |space| {
        space + line[space..].chars().next().map_or(1, char::len_utf8)
    });
    let typed = &line[word_start..];
    let start = line_start + word_start;
    let rest = &script[before.len()..];
    let end = before.len() + rest.find(char::is_whitespace).unwrap_or(rest.len());
    let earlier: Vec<String> = line[..word_start]
        .split_whitespace()
        .map(str::to_ascii_lowercase)
        .collect();
    let mut found = Search {
        typed: typed.trim_start_matches(['"', '\'']).to_lowercase(),
        candidates: Vec::new(),
    };
    let describe = |name: &str| {
        let text = descriptions.and_then(|descriptions| descriptions.get(name));
        text.cloned().unwrap_or_default()
    };
    match earlier.as_slice() {
        // The line is a comment.
        [first, ..] if first.starts_with('#') => {}
        [] if typed.starts_with('#') => {}
        [] => {
            for name in table.names() {
                found.add(name.to_uppercase(), CandidateKind::Keyword, || {
                    describe(name)
                });
            }
        }
        [name] if !table.parts(name).is_empty() => {
            for part in table.parts(name) {
                found.add(part.to_uppercase(), CandidateKind::Keyword, || {
                    describe(&format!("{name}|{part}"))
                });
            }
        }
        _ => seen.with(database, |names| {
            for name in names {
                found.add(quote(&name.0), CandidateKind::Table, String::new);
            }
        }),
    }
    Suggestions {
        range: start..end,
        candidates: found.finish(),
    }
}

/// Collects the texts that contain the typed text.
struct Search {
    typed: String,
    /// The candidates, and whether they start with the typed text.
    candidates: Vec<(bool, Candidate)>,
}

impl Search {
    fn add(&mut self, text: String, kind: CandidateKind, detail: impl FnOnce() -> String) {
        let lower = text.to_lowercase();
        if !lower.contains(&self.typed) {
            return;
        }
        let is_start = lower.trim_start_matches('"').starts_with(&self.typed);
        let candidate = Candidate {
            label: text.clone(),
            insert: text,
            kind,
            detail: detail(),
        };
        self.candidates.push((is_start, candidate));
    }

    fn finish(mut self) -> Vec<Candidate> {
        // The order of the names stays in both groups.
        self.candidates.sort_by_key(|(is_start, _)| !is_start);
        self.candidates.truncate(MAX_CANDIDATES);
        let candidates = self.candidates.into_iter();
        candidates.map(|(_, candidate)| candidate).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn labels(script: &str, offset: usize) -> (std::ops::Range<usize>, Vec<String>) {
        let seen = SeenKeys::default();
        let names = ["user:1", "user 2", "old:user"].map(KeyName::new);
        seen.add(3, &names);
        let table = CommandTable::read(None);
        let answer = suggest(script, offset, &table, None, &seen, 3);
        let labels = answer.candidates.into_iter();
        (answer.range, labels.map(|item| item.label).collect())
    }

    #[test]
    fn the_first_word_is_a_command() {
        let (range, names) = labels("PING\nhge x", 7);
        assert_eq!(range, 5..8);
        assert_eq!(names, ["HGET", "HGETALL"]);
        assert_eq!(labels("CONFIG ", 7).1, ["GET", "HELP"]);
        assert_eq!(labels("# hge", 5).1, [""; 0]);
    }

    #[test]
    fn another_word_is_a_key() {
        let (range, names) = labels("GET us", 6);
        assert_eq!(range, 4..6);
        assert_eq!(names, ["\"user 2\"", "user:1", "old:user"]);
        // The position is in the middle of a character.
        assert_eq!(labels("GET 日", 5).0, 4..7);
    }

    #[test]
    fn the_descriptions_contain_the_parts() {
        let bulk = |text: &str| Value::BulkString(text.into());
        let part = Value::Map(vec![(bulk("summary"), bulk("Reads settings."))]);
        let details = Value::Map(vec![
            (bulk("summary"), bulk("A container.")),
            (
                bulk("subcommands"),
                Value::Map(vec![(bulk("config|get"), part)]),
            ),
        ]);
        let mut descriptions = Descriptions::new();
        collect(
            Value::Map(vec![(bulk("config"), details)]),
            &mut descriptions,
        );
        assert_eq!(descriptions["config"], "A container.");
        assert_eq!(descriptions["config|get"], "Reads settings.");
    }

    #[test]
    fn the_store_forgets_old_names() {
        let seen = SeenKeys::default();
        for number in 0..=MAX_SEEN {
            seen.add(0, [&KeyName::new(number.to_string())]);
        }
        assert_eq!(seen.with(0, |names| names.count()), 1);
    }
}
