//! Suggests the words of the console, and the names that the store read before.

use std::{
    collections::{BTreeMap, BTreeSet, HashSet},
    ops::Range,
    sync::Mutex,
};

use super::{
    super::{PlaceEntry, partiql},
    scan::{Command, Form, Kind, SOURCES, Script, State, Token, commands, is_word, name, scan},
    words::{FIELDS, FUNCTIONS, KEYWORDS, OPERATIONS, STARTS},
};
use crate::{Candidate, CandidateKind, Data, Suggestions, connection::lock};

/// The largest number of candidates.
const MAX_CANDIDATES: usize = 200;
/// The largest number of places, and of attributes for each table, that the store remembers.
const MAX_NAMES: usize = 5_000;
/// The largest number of items of an answer that the store examines for names.
const MAX_ITEMS: usize = 50;

/// The names that the store read.
#[derive(Debug, Default)]
pub(in super::super) struct Known(Mutex<Names>);

#[derive(Debug, Default)]
struct Names {
    /// The name of a table, or of a table and its index.
    places: Vec<Vec<String>>,
    /// The attributes of the items of each table.
    attributes: BTreeMap<String, BTreeSet<String>>,
}

/// What the user can write at a position.
#[derive(Debug)]
enum Context {
    Nothing,
    Start,
    /// The name of a table, and of an index if the statement can read one.
    Sources {
        has_indexes: bool,
    },
    /// The name of an index after the name of its table.
    Indexes {
        table: String,
    },
    /// A part of a statement about a table.
    Expression {
        table: Option<String>,
    },
    /// The name of a field in JSON.
    Field,
    /// The value of a field in JSON.
    Value {
        field: String,
    },
}

/// The word at the cursor.
struct Word {
    range: Range<usize>,
    /// Whether quotation marks of JSON already enclose the word.
    is_in_text: bool,
}

impl Known {
    /// Replaces the names of the tables and of the indexes.
    pub fn learn_places(&self, entries: &[PlaceEntry]) {
        let places = entries.iter().take(MAX_NAMES);
        lock(&self.0).places = places.map(|entry| entry.place.path.clone()).collect();
    }

    /// Adds the attributes of items.
    pub fn learn_items(&self, table: &str, items: &[Data]) {
        let mut names = lock(&self.0);
        let known = names.attributes.entry(table.to_owned()).or_default();
        let items = items.iter().take(MAX_ITEMS).filter_map(Data::fields);
        for (name, _) in items.flatten() {
            if known.len() < MAX_NAMES && !known.contains(name) {
                known.insert(name.clone());
            }
        }
    }

    /// Suggests texts for the position in bytes. `selected` is the table for a statement without
    /// a table, and `keys` returns the key of a table.
    pub fn suggest(
        &self,
        text: &str,
        offset: usize,
        selected: Option<&str>,
        keys: &dyn Fn(&str) -> Vec<String>,
    ) -> Suggestions {
        let offset = text.floor_char_boundary(offset);
        let (word, context) = context(text, offset);
        let typed = text[word.range.start..offset].trim_start_matches('"');
        let mut list = List::new(typed);
        let names = lock(&self.0);
        let quoted = |name: &str| match word.is_in_text {
            true => {
                let name = Data::text(name).to_text();
                name[1..name.len() - 1].to_owned()
            }
            false => Data::text(name).to_text(),
        };
        match context {
            Context::Nothing => {}
            Context::Start => {
                list.add_words(&STARTS, CandidateKind::Keyword);
                list.add_words(&OPERATIONS, CandidateKind::Function);
            }
            Context::Sources { has_indexes } => {
                for place in &names.places {
                    let detail = match place.len() {
                        1 => "Table",
                        _ if !has_indexes => continue,
                        _ => "Index",
                    };
                    let insert: Vec<String> =
                        place.iter().map(|name| partiql::name(name)).collect();
                    let label = place.join(".");
                    list.add(&label, insert.join("."), CandidateKind::Table, detail);
                }
            }
            Context::Indexes { table } => {
                for index in names.indexes().filter(|(owner, _)| **owner == table) {
                    let insert = partiql::name(index.1);
                    list.add(index.1, insert, CandidateKind::Table, "Index");
                }
            }
            Context::Expression { table } => {
                let table = table.as_deref().or(selected);
                for name in names.attributes(table, keys) {
                    let insert = partiql::name(&name);
                    list.add(&name, insert, CandidateKind::Column, "Attribute");
                }
                list.add_words(&KEYWORDS, CandidateKind::Keyword);
                list.add_words(&FUNCTIONS, CandidateKind::Function);
            }
            Context::Field => {
                for name in FIELDS {
                    list.add(name, quoted(name), CandidateKind::Keyword, "");
                }
            }
            Context::Value { field } => match field.as_str() {
                "TableName" => {
                    let tables = names.places.iter().filter(|place| place.len() == 1);
                    for name in tables.flatten() {
                        list.add(name, quoted(name), CandidateKind::Table, "Table");
                    }
                }
                "IndexName" => {
                    for (table, name) in names.indexes() {
                        list.add(name, quoted(name), CandidateKind::Table, table);
                    }
                }
                _ => {}
            },
        }
        Suggestions {
            range: word.range,
            candidates: list.finish(),
        }
    }
}

impl Names {
    /// Returns each index after its table.
    fn indexes(&self) -> impl Iterator<Item = (&String, &String)> {
        self.places.iter().filter_map(|place| match &place[..] {
            [table, index] => Some((table, index)),
            _ => None,
        })
    }

    /// Returns the key and then the other attributes of a table. Without a known table, the
    /// attributes of all tables count.
    fn attributes(&self, table: Option<&str>, keys: &dyn Fn(&str) -> Vec<String>) -> Vec<String> {
        let mut names = table.map_or_else(Vec::new, keys);
        let known = table.and_then(|table| self.attributes.get(table));
        match known {
            Some(known) => names.extend(known.iter().cloned()),
            None if names.is_empty() => {
                let all: BTreeSet<&String> = self.attributes.values().flatten().collect();
                names.extend(all.into_iter().cloned());
            }
            None => {}
        }
        names
    }
}

/// Returns the word at the position, and what can stand there.
fn context(text: &str, offset: usize) -> (Word, Context) {
    let before = &text[..offset];
    let empty = || Word {
        range: offset..offset,
        is_in_text: false,
    };
    let Script {
        mut commands,
        last,
        state,
    } = scan(before);
    let command = commands.last_mut();
    let mut start = offset;
    let mut is_in_text = false;
    if let Some(last) = last {
        let is_at_cursor = last.range.end == offset;
        let is_json = matches!(state, State::Body(_));
        match last.kind {
            Kind::Comment if !last.is_closed || (is_at_cursor && last.is_line_comment(text)) => {
                return (empty(), Context::Nothing);
            }
            Kind::Word if is_at_cursor => start = last.range.start,
            Kind::Name if !last.is_closed => start = last.range.start,
            Kind::Text if !last.is_closed && is_json => {
                start = last.range.start + 1;
                is_in_text = true;
            }
            _ if !last.is_closed => return (empty(), Context::Nothing),
            _ => {}
        }
    }
    let rest = &text[offset..];
    let mut end = offset + rest.find(|next| !is_word(next)).unwrap_or(rest.len());
    if !is_in_text && text[start..].starts_with('"') && text[end..].starts_with('"') {
        end += 1;
    }
    let word = Word {
        range: start..end,
        is_in_text,
    };
    let Some(command) = command else {
        return (word, Context::Start);
    };
    // The word at the cursor is the last token, and it gives no context.
    let word_start = start - usize::from(is_in_text);
    command
        .tokens
        .retain(|token| token.kind != Kind::Comment && token.range.start < word_start);
    let Some(previous) = command.tokens.last() else {
        return (word, Context::Start);
    };
    let context = match state {
        State::Between => Context::Start,
        // The next command can start in the next line.
        State::Named if text[previous.range.end..offset].contains('\n') => Context::Start,
        State::Named => Context::Nothing,
        State::Body(_) => in_body(text, &command.tokens),
        State::Open if command.form == Form::Statement => in_statement(text, command),
        State::Open => Context::Nothing,
    };
    (word, context)
}

/// Returns what can follow the tokens of a statement.
fn in_statement(text: &str, command: &Command) -> Context {
    let tokens = command.tokens.as_slice();
    let is_source = |token: &Token| SOURCES.iter().any(|word| token.is(text, word));
    let [first, .., last] = tokens else {
        // The first word is also the only one.
        return match tokens {
            [first] if is_source(first) => Context::Sources { has_indexes: false },
            _ => expression(text, command),
        };
    };
    if is_source(last) {
        return Context::Sources {
            has_indexes: first.is(text, "SELECT"),
        };
    }
    if !last.is_sign('.') {
        return expression(text, command);
    }
    match tokens {
        [.., source, table, _] if is_source(source) => Context::Indexes {
            table: name(text, table).unwrap_or_default(),
        },
        // The names inside of an attribute are unknown.
        _ => Context::Nothing,
    }
}

/// Finds the table in the complete statement, because it can follow the cursor.
fn expression(text: &str, command: &Command) -> Context {
    let start = command.range().start;
    let complete = commands(text).into_iter();
    let mut complete = complete.filter(|complete| complete.range().start == start);
    Context::Expression {
        table: complete.next().and_then(|complete| complete.table(text)),
    }
}

/// Returns what can follow the tokens of a body.
fn in_body(text: &str, tokens: &[Token]) -> Context {
    let is_in_list = |tokens: &[Token]| {
        let mut closed = 0;
        let open = tokens.iter().rev().find(|token| match token.kind {
            Kind::Sign('}' | ']') => {
                closed += 1;
                false
            }
            Kind::Sign('{' | '[') if closed > 0 => {
                closed -= 1;
                false
            }
            Kind::Sign('{' | '[') => true,
            _ => false,
        });
        open.is_some_and(|open| open.is_sign('['))
    };
    match tokens {
        [.., last] if last.is_sign('{') => Context::Field,
        [.., last] if last.is_sign(',') && !is_in_list(tokens) => Context::Field,
        [.., field, last] if last.is_sign(':') => Context::Value {
            field: text[field.range.clone()].trim_matches('"').to_owned(),
        },
        _ => Context::Nothing,
    }
}

/// Collects the texts that contain the typed text.
struct List {
    typed: String,
    /// The candidates, and whether they start with the typed text.
    candidates: Vec<(bool, Candidate)>,
    /// The texts of the candidates. Each one appears once.
    known: HashSet<String>,
}

impl List {
    fn new(typed: &str) -> Self {
        Self {
            typed: typed.to_lowercase(),
            candidates: Vec::new(),
            known: HashSet::new(),
        }
    }

    fn add(&mut self, label: &str, insert: String, kind: CandidateKind, detail: &str) {
        let lower = label.to_lowercase();
        if lower.contains(&self.typed) && self.known.insert(insert.clone()) {
            let candidate = Candidate {
                label: label.to_owned(),
                insert,
                kind,
                detail: detail.to_owned(),
            };
            self.candidates
                .push((lower.starts_with(&self.typed), candidate));
        }
    }

    fn add_words(&mut self, words: &[&str], kind: CandidateKind) {
        for word in words {
            self.add(word, (*word).to_owned(), kind, "");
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
