//! Suggests the words of Cypher and the names of a database.

use std::{
    collections::{BTreeSet, HashMap},
    ops::Range,
    sync::Mutex,
};

use super::words::{Kind, Token, is_word, quote, split};
use crate::{Candidate, CandidateKind, Suggestions, connection::lock};

/// The largest number of candidates.
const MAX_CANDIDATES: usize = 200;
/// The largest number of names of each kind that the store remembers for a database.
const MAX_NAMES: usize = 5_000;
/// The words that start or connect the parts of a statement.
const KEYWORDS: [&str; 68] = [
    "ALL",
    "AND",
    "ANY",
    "AS",
    "ASC",
    "BY",
    "CALL",
    "CASE",
    "COLLECT",
    "CONSTRAINT",
    "CONTAINS",
    "COUNT",
    "CREATE",
    "DATABASE",
    "DELETE",
    "DESC",
    "DETACH DELETE",
    "DISTINCT",
    "DROP",
    "ELSE",
    "END",
    "ENDS WITH",
    "EXISTS",
    "EXPLAIN",
    "FALSE",
    "FINISH",
    "FOR",
    "FOREACH",
    "IF NOT EXISTS",
    "IN",
    "IN TRANSACTIONS",
    "INDEX",
    "IS NOT NULL",
    "IS NULL",
    "LIMIT",
    "LOAD CSV",
    "MATCH",
    "MERGE",
    "NONE",
    "NOT",
    "NULL",
    "ON CREATE SET",
    "ON MATCH SET",
    "OPTIONAL MATCH",
    "OR",
    "ORDER BY",
    "PROFILE",
    "REMOVE",
    "REQUIRE",
    "RETURN",
    "SET",
    "SHORTEST",
    "SHOW CONSTRAINTS",
    "SHOW DATABASES",
    "SHOW INDEXES",
    "SHOW PROCEDURES",
    "SHOW TRANSACTIONS",
    "SINGLE",
    "SKIP",
    "STARTS WITH",
    "THEN",
    "TRUE",
    "UNION",
    "UNWIND",
    "WHEN",
    "WHERE",
    "WITH",
    "XOR",
];

/// The words before the block of a subquery.
const SUBQUERIES: [&str; 4] = ["call", "collect", "count", "exists"];

/// The names that the store read, for each database.
#[derive(Debug, Default)]
pub(super) struct Names(Mutex<HashMap<String, Known>>);

#[derive(Debug, Default)]
struct Known {
    labels: BTreeSet<String>,
    types: BTreeSet<String>,
    properties: BTreeSet<String>,
}

impl Names {
    /// Replaces the names of a database.
    pub fn add_all(
        &self,
        database: &str,
        labels: impl IntoIterator<Item = impl Into<String>>,
        types: impl IntoIterator<Item = impl Into<String>>,
        properties: impl IntoIterator<Item = impl Into<String>>,
    ) {
        let known = Known {
            labels: labels.into_iter().take(MAX_NAMES).map(Into::into).collect(),
            types: types.into_iter().take(MAX_NAMES).map(Into::into).collect(),
            properties: properties
                .into_iter()
                .take(MAX_NAMES)
                .map(Into::into)
                .collect(),
        };
        lock(&self.0).insert(database.to_owned(), known);
    }

    /// Adds the names of the properties of a node or a relationship.
    pub fn add_properties<'a>(&self, database: &str, names: impl Iterator<Item = &'a str>) {
        let mut all = lock(&self.0);
        let known = all.entry(database.to_owned()).or_default();
        for name in names {
            if known.properties.len() < MAX_NAMES && !known.properties.contains(name) {
                known.properties.insert(name.to_owned());
            }
        }
    }

    /// Suggests texts for the word at the position in bytes.
    pub fn suggest(&self, database: &str, text: &str, offset: usize) -> Suggestions {
        let offset = text.floor_char_boundary(offset);
        let (range, context) = context(text, offset);
        let typed = text[range.start..offset].trim_start_matches('`');
        let mut search = Search {
            typed: typed.to_lowercase(),
            candidates: Vec::new(),
        };
        let all = lock(&self.0);
        let empty = Known::default();
        let known = all.get(database).unwrap_or(&empty);
        match context {
            Context::Nothing => {}
            Context::Keywords => {
                for word in KEYWORDS {
                    search.add(word, word.to_owned(), CandidateKind::Keyword, "");
                }
            }
            Context::Properties => {
                search.add_names(&known.properties, CandidateKind::Column, "Property");
            }
            Context::Names { labels, types } => {
                if labels {
                    search.add_names(&known.labels, CandidateKind::Table, "Label");
                }
                if types {
                    search.add_names(&known.types, CandidateKind::Table, "Relationship");
                }
            }
        }
        Suggestions {
            range,
            candidates: search.finish(),
        }
    }
}

/// What the user can write at a position.
enum Context {
    Nothing,
    Keywords,
    Properties,
    Names { labels: bool, types: bool },
}

/// Returns the range of the word at the position, and what can stand there.
fn context(text: &str, offset: usize) -> (Range<usize>, Context) {
    let before = &text[..offset];
    let split = split(before);
    let mut tokens = split.tokens.as_slice();
    let last_end = tokens.last().map_or(0, |token| token.range.end);
    let is_in_comment = before[last_end..]
        .rsplit(['\r', '\n'])
        .next()
        .is_some_and(|line| line.contains("//"));
    let mut start = offset;
    if let Some(last) = tokens.last() {
        let is_open_name = last.kind == Kind::Name && split.problem.is_some();
        if is_open_name || (last.kind == Kind::Word && last.range.end == offset) {
            start = last.range.start;
            tokens = &tokens[..tokens.len() - 1];
        } else if split.problem.is_some() {
            return (offset..offset, Context::Nothing);
        }
    }
    if is_in_comment {
        return (offset..offset, Context::Nothing);
    }
    let rest = &text[offset..];
    let mut end = offset + rest.find(|next| !is_word(next)).unwrap_or(rest.len());
    if text[start..].starts_with('`') && text[end..].starts_with('`') {
        end += 1;
    }
    (start..end, context_after(text, tokens))
}

fn context_after(text: &str, tokens: &[Token]) -> Context {
    let Some(last) = tokens.last() else {
        return Context::Keywords;
    };
    let is_in = innermost(text, tokens);
    match last.kind {
        Kind::Sign('.') => Context::Properties,
        Kind::Sign('{' | ',') if is_in == Some('{') => Context::Properties,
        // The value of a property.
        Kind::Sign(':') if is_in == Some('{') => Context::Nothing,
        Kind::Sign(':' | '|' | '&' | '!') => Context::Names {
            labels: is_in != Some('['),
            types: is_in != Some('('),
        },
        _ => Context::Keywords,
    }
}

/// Returns the last bracket without an end, or nothing in the block of a subquery.
fn innermost(text: &str, tokens: &[Token]) -> Option<char> {
    let mut closed = 0;
    for (index, token) in tokens.iter().enumerate().rev() {
        match token.kind {
            Kind::Sign(')' | ']' | '}') => closed += 1,
            Kind::Sign('(' | '[' | '{') if closed > 0 => closed -= 1,
            Kind::Sign(sign @ ('(' | '[' | '{')) => {
                // `CALL (n) { … }` has a list of variables before its block.
                let is_block = tokens[..index].last().is_some_and(|before| {
                    before.is_sign(')') || SUBQUERIES.iter().any(|word| before.is(text, word))
                });
                return (sign != '{' || !is_block).then_some(sign);
            }
            _ => {}
        }
    }
    None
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

    fn add_names(&mut self, names: &BTreeSet<String>, kind: CandidateKind, detail: &str) {
        for name in names {
            let starts_with_letter = name.starts_with(char::is_alphabetic);
            let insert = match starts_with_letter && name.chars().all(is_word) {
                true => name.clone(),
                false => quote(name),
            };
            self.add(name, insert, kind, detail);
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
mod tests {
    use super::*;

    fn labels(marked: &str) -> (String, Vec<String>) {
        let names = Names::default();
        names.add_all(
            "shop",
            ["Customer", "Big Order"],
            ["BOUGHT"],
            ["name", "total"],
        );
        names.add_properties("shop", ["name", "city"].into_iter());
        let offset = marked.find('^').unwrap();
        let text = marked.replace('^', "");
        let found = names.suggest("shop", &text, offset);
        let inserts = found.candidates.into_iter().map(|item| item.insert);
        (text[found.range].to_owned(), inserts.collect())
    }

    fn check(marked: &str, replaced: &str, expected: &[&str]) {
        let (range, found) = labels(marked);
        assert_eq!(
            (range.as_str(), found.as_slice()),
            (
                replaced,
                &*expected
                    .iter()
                    .map(|text| (*text).to_owned())
                    .collect::<Vec<_>>()
            ),
            "{marked}"
        );
    }

    #[test]
    fn a_place_in_a_statement_decides_the_names() {
        check("MATCH (n:^", "", &["`Big Order`", "Customer"]);
        check("MATCH (n:cust^om) RETURN n", "custom", &["Customer"]);
        check("MATCH (n:Customer|`big^", "`big", &["`Big Order`"]);
        check("MATCH ()-[r:^]->()", "", &["BOUGHT"]);
        check("MATCH (n) WHERE n.^", "", &["city", "name", "total"]);
        check("MATCH (n {na^: 1})", "na", &["name"]);
        check("RETURN n:^", "", &["`Big Order`", "Customer", "BOUGHT"]);
        check("MATCH (n) RETUR^", "RETUR", &["RETURN"]);
        // The braces of a subquery contain clauses.
        check("CALL (n) { RETUR^", "RETUR", &["RETURN"]);
        check("RETURN EXISTS { unwin^ }", "unwin", &["UNWIND"]);
    }

    #[test]
    fn a_text_and_a_comment_have_no_suggestions() {
        for text in [
            "RETURN 'mat^",
            "// mat^",
            "RETURN 1 /* mat^",
            "MATCH (n {a: 'x'}) // n.^",
        ] {
            assert!(labels(text).1.is_empty(), "{text}");
        }
        assert!(!labels("// a\nMAT^").1.is_empty());
    }
}
