//! Suggests the words of CQL and the names of the server.

use std::{
    collections::{BTreeSet, HashMap},
    ops::Range,
    sync::{Arc, Mutex},
};

use super::{
    super::{
        cql,
        request::List,
        table::Table,
        tokens::{TokenKind, is_part},
    },
    script::Words,
    words::{FUNCTIONS, KEYWORDS, STATEMENTS},
};
use crate::{Candidate, CandidateKind, Data, Suggestions, connection::lock};

/// The largest number of candidates.
const MAX_CANDIDATES: usize = 200;
/// The words before the name of a table.
const BEFORE_TABLES: [&str; 9] = [
    "columnfamily",
    "desc",
    "describe",
    "from",
    "into",
    "on",
    "table",
    "truncate",
    "view",
];
/// The words before the name of a keyspace.
const BEFORE_KEYSPACES: [&str; 2] = ["keyspace", "schema"];

/// The names from the lists that the user opened.
#[derive(Debug, Default)]
pub(in crate::store::cassandra) struct Names(Mutex<HashMap<List, Vec<String>>>);

impl Names {
    /// Replaces the names of a list. Each row has one name.
    pub fn learn(&self, list: &List, rows: &[Vec<Data>]) {
        let names = rows.iter().filter_map(|row| row.first()?.as_text());
        let names = names.map(str::to_owned).collect();
        lock(&self.0).insert(list.clone(), names);
    }

    /// Returns the tables and the views of a keyspace, or the keyspaces.
    fn of(&self, keyspace: Option<&str>) -> BTreeSet<String> {
        let all = lock(&self.0);
        let lists = all
            .iter()
            .filter(|(list, _)| list.keyspace.as_deref() == keyspace);
        lists.flat_map(|(_, names)| names.iter().cloned()).collect()
    }
}

/// The names that the store knows.
pub(super) struct Known<'a> {
    pub names: &'a Names,
    /// The tables that the user opened, by their paths.
    pub tables: &'a HashMap<Vec<String>, Arc<Table>>,
    /// The keyspace for tables without a keyspace.
    pub keyspace: Option<&'a str>,
}

/// What the user can write at a position.
#[derive(Debug, PartialEq, Eq)]
enum Context {
    Nothing,
    Statement,
    Keyspaces,
    /// The tables of the keyspace, or the tables of the console and all keyspaces.
    Tables(Option<String>),
    /// The columns of a table, the functions, and the words of a statement.
    Expression,
}

impl Known<'_> {
    /// Suggests texts for the word at the position in bytes.
    pub fn suggest(&self, text: &str, offset: usize) -> Suggestions {
        let offset = text.floor_char_boundary(offset);
        let (range, context) = context(text, offset);
        let typed = text[range.start..offset].trim_start_matches('"');
        let mut search = Search {
            typed: typed.to_lowercase(),
            candidates: Vec::new(),
        };
        match context {
            Context::Nothing => {}
            Context::Statement => search.add_words(&STATEMENTS),
            Context::Keyspaces => self.add_keyspaces(&mut search),
            Context::Tables(Some(keyspace)) => self.add_tables(&mut search, &keyspace),
            Context::Tables(None) => {
                if let Some(keyspace) = self.keyspace {
                    self.add_tables(&mut search, keyspace);
                }
                self.add_keyspaces(&mut search);
            }
            Context::Expression => {
                self.add_columns(&mut search, text, offset);
                for function in FUNCTIONS {
                    search.add(function, function.to_owned(), CandidateKind::Function, "");
                }
                search.add_words(&KEYWORDS);
            }
        }
        Suggestions {
            range,
            candidates: search.finish(),
        }
    }

    fn add_keyspaces(&self, search: &mut Search) {
        for name in self.names.of(None) {
            search.add(&name, cql::name(&name), CandidateKind::Schema, "Keyspace");
        }
    }

    fn add_tables(&self, search: &mut Search, keyspace: &str) {
        for name in self.names.of(Some(keyspace)) {
            search.add(&name, cql::name(&name), CandidateKind::Table, keyspace);
        }
    }

    /// Adds the columns of the tables in the statement, or of all tables before the user
    /// wrote one.
    fn add_columns(&self, search: &mut Search, text: &str, offset: usize) {
        let named = tables_at(text, offset);
        let mut tables: Vec<_> = self
            .tables
            .iter()
            .filter(|(path, _)| {
                let is_named = |(keyspace, name): &(Option<String>, String)| {
                    let keyspace = keyspace.as_deref().or(self.keyspace);
                    path.last() == Some(name)
                        && keyspace.is_none_or(|keyspace| {
                            path.first().is_some_and(|first| first == keyspace)
                        })
                };
                named.is_empty() || named.iter().any(is_named)
            })
            .collect();
        tables.sort_by_key(|(path, _)| *path);
        let mut seen = BTreeSet::new();
        for (path, table) in tables {
            for column in &table.columns {
                if seen.insert(&column.name) {
                    let (label, insert) = (&column.name, cql::name(&column.name));
                    search.add(label, insert, CandidateKind::Column, &path.join("."));
                }
            }
        }
    }
}

/// Returns the keyspaces and the names of the tables in the statement at a position.
fn tables_at(text: &str, offset: usize) -> Vec<(Option<String>, String)> {
    let words = Words::new(text);
    let count = words.tokens.len();
    let is_end = |index: &usize| words.is_sign(*index, ";");
    let cursor = words
        .tokens
        .partition_point(|token| token.range.start < offset);
    let start = (0..cursor).rev().find(is_end).map_or(0, |end| end + 1);
    let end = (cursor..count).find(is_end).unwrap_or(count);
    let names = (start..end)
        .filter(|index| words.is_any(*index, &["from", "into", "update", "table", "on"]))
        .filter_map(|index| words.name(words.after_if(index + 1)));
    names.map(|name| (name.keyspace, name.name)).collect()
}

/// Returns the range of the word at the position, and what can stand there.
fn context(text: &str, offset: usize) -> (Range<usize>, Context) {
    let nothing = (offset..offset, Context::Nothing);
    let before = &text[..offset];
    let all = super::super::tokens::tokens(before);
    let mut start = offset;
    let mut is_word = false;
    if let Some(last) = all.last() {
        let part = &before[last.range.clone()];
        match last.kind {
            TokenKind::Word if last.range.end == offset => is_word = true,
            TokenKind::Open if part.starts_with('"') => is_word = true,
            TokenKind::Open => return nothing,
            TokenKind::Comment if last.range.end == offset && !part.starts_with("/*") => {
                return nothing;
            }
            _ => {}
        }
        if is_word {
            start = last.range.start;
        }
    }
    let rest = &text[offset..];
    let mut end = offset + rest.find(|next| !is_part(next)).unwrap_or(rest.len());
    if text[start..].starts_with('"') && text[end..].starts_with('"') {
        end += 1;
    }
    (start..end, context_after(&Words::new(&before[..start])))
}

/// Returns what can stand after complete words.
fn context_after(words: &Words<'_>) -> Context {
    let count = words.tokens.len();
    let Some(mut last) = count.checked_sub(1) else {
        return Context::Statement;
    };
    if words.is_sign(last, ";") || words.is(last, "batch") {
        return Context::Statement;
    }
    if words.is_sign(last, ".") {
        let owner = last.checked_sub(1);
        let owner = owner.and_then(|owner| words.identifier(owner));
        return owner.map_or(Context::Nothing, |owner| Context::Tables(Some(owner)));
    }
    if words.is(last, "exists") {
        while last > 0 && words.is_any(last, &["exists", "not", "if"]) {
            last -= 1;
        }
    }
    if words.is_any(last, &BEFORE_KEYSPACES) {
        return Context::Keyspaces;
    }
    // `UPDATE` is also a part of a batch.
    if words.is_any(last, &BEFORE_TABLES) || words.is(last, "update") {
        return Context::Tables(None);
    }
    Context::Expression
}

/// Collects the texts that contain the typed text.
struct Search {
    typed: String,
    /// The candidates, and whether they start with the typed text.
    candidates: Vec<(bool, Candidate)>,
}

impl Search {
    fn add(&mut self, label: &str, insert: String, kind: CandidateKind, detail: &str) {
        let lower = label.to_lowercase();
        if lower.contains(&self.typed) {
            let candidate = Candidate {
                label: label.to_owned(),
                insert,
                kind,
                detail: detail.to_owned(),
            };
            let is_start = lower.starts_with(&self.typed);
            self.candidates.push((is_start, candidate));
        }
    }

    fn add_words(&mut self, words: &[&str]) {
        for word in words {
            self.add(word, (*word).to_owned(), CandidateKind::Keyword, "");
        }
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
mod tests;
