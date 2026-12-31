//! Suggests the operations of the server, and the names that the store read before.

use std::{
    collections::{BTreeMap, HashMap, HashSet},
    ops::Range,
    sync::Mutex,
};

use super::{
    super::{Place, PlaceEntry, PlaceKind, json, mapping, request::encode},
    scan::{Kind, METHODS, Request, Token, requests},
    words::{
        ELASTICSEARCH_OPERATIONS, INDEX_OPERATIONS, NAMES, OPEN_SEARCH_OPERATIONS,
        SERVER_OPERATIONS,
    },
};
use crate::{Candidate, CandidateKind, Data, Suggestions, connection::lock};

/// The largest number of candidates.
const MAX_CANDIDATES: usize = 200;
/// The largest number of places, and of fields for each place, that the store remembers.
const MAX_NAMES: usize = 5_000;
/// The largest number of documents of a page that the store examines for names.
const MAX_DOCUMENTS: usize = 50;

/// The names that the store read.
#[derive(Debug, Default)]
pub(in super::super) struct Known(Mutex<Names>);

#[derive(Debug, Default)]
struct Names {
    places: BTreeMap<String, PlaceKind>,
    /// The type of each field, for each place. A field of a document has no type.
    fields: HashMap<String, BTreeMap<String, String>>,
}

impl Known {
    /// Replaces the names of the indexes, the aliases, and the data streams.
    pub fn learn_places(&self, entries: &[PlaceEntry]) {
        let places = entries.iter().take(MAX_NAMES);
        lock(&self.0).places = places
            .map(|entry| (entry.place.name().to_owned(), entry.place.kind))
            .collect();
    }

    /// Replaces the fields of a place. `indexes` contains the mapping of each index.
    pub fn learn_mappings(&self, place: &Place, indexes: &Data) {
        let mut known = BTreeMap::new();
        for (_, index) in json::fields_at(indexes, &[]) {
            let Some(mapping) = index.get("mappings") else {
                continue;
            };
            for field in mapping::fields(mapping) {
                if known.len() < MAX_NAMES {
                    known.insert(field.name, field.kind.to_owned());
                }
            }
        }
        lock(&self.0).fields.insert(place.name().to_owned(), known);
    }

    /// Adds the fields of the results of a search.
    pub fn learn_documents(&self, place: &Place, hits: &[Data]) {
        let mut all = lock(&self.0);
        let known = all.fields.entry(place.name().to_owned()).or_default();
        for hit in hits.iter().take(MAX_DOCUMENTS) {
            if let Some(content) = hit.get("_source") {
                learn(known, content, "");
            }
        }
    }

    /// Suggests texts for the position in bytes. `selected` is the index for a body without an
    /// index in its path.
    pub fn suggest(&self, text: &str, offset: usize, selected: Option<&str>) -> Suggestions {
        let offset = text.floor_char_boundary(offset);
        let names = lock(&self.0);
        let requests = requests(&text[..offset]);
        let last = requests.last();
        let (range, list) = match last {
            Some(request) if request.path.end == offset && !request.path.is_empty() => {
                names.for_path(text, request.path.clone())
            }
            Some(request) if !is_new_line(text, request, offset) => {
                names.for_body(text, request, offset, selected)
            }
            _ => methods(text, offset),
        };
        let mut candidates = list.candidates;
        // The order of the names stays in both groups.
        candidates.sort_by_key(|(is_start, _)| !is_start);
        candidates.truncate(MAX_CANDIDATES);
        let candidates = candidates.into_iter();
        Suggestions {
            range,
            candidates: candidates.map(|(_, candidate)| candidate).collect(),
        }
    }
}

/// Adds the names of the values in an object, with points between the names.
fn learn(known: &mut BTreeMap<String, String>, value: &Data, path: &str) {
    let objects = match value {
        Data::Array(parts) => parts.as_slice(),
        value => std::slice::from_ref(value),
    };
    for object in objects {
        for (name, value) in json::fields_at(object, &[]) {
            if known.len() >= MAX_NAMES {
                return;
            }
            let name = match path {
                "" => name.clone(),
                path => format!("{path}.{name}"),
            };
            learn(known, value, &name);
            known.entry(name).or_default();
        }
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

    fn add_all(&mut self, words: &[&str], kind: CandidateKind) {
        for word in words {
            self.add(word, (*word).to_owned(), kind, "");
        }
    }
}

/// Returns whether the position is in the first word of a line after a complete body, so a
/// new request can start.
fn is_new_line(text: &str, request: &Request, offset: usize) -> bool {
    let line = text[..offset].rfind('\n').map_or(0, |end| end + 1);
    let mut depth = 0_i32;
    for token in &request.body {
        match token.kind {
            Kind::Sign('{' | '[') => depth += 1,
            Kind::Sign('}' | ']') => depth -= 1,
            _ => {}
        }
        if !token.is_closed {
            return false;
        }
    }
    depth <= 0
        && line > request.path.end
        && text[line..offset]
            .trim_start()
            .chars()
            .all(|character| character.is_ascii_alphabetic())
}

fn methods(text: &str, offset: usize) -> (Range<usize>, List) {
    let line = text[..offset].rfind('\n').map_or(0, |end| end + 1);
    let typed = text[line..offset].trim_start();
    if !typed
        .chars()
        .all(|character| character.is_ascii_alphabetic())
    {
        return (offset..offset, List::new(""));
    }
    let rest = &text[offset..];
    let end = rest.find(|character: char| !character.is_ascii_alphabetic());
    let mut list = List::new(typed);
    list.add_all(&METHODS, CandidateKind::Keyword);
    (
        offset - typed.len()..offset + end.unwrap_or(rest.len()),
        list,
    )
}

impl Names {
    /// Suggests indexes and operations. The path ends at the position of the cursor.
    fn for_path(&self, text: &str, path: Range<usize>) -> (Range<usize>, List) {
        let offset = path.end;
        let before = &text[path.clone()];
        if before.contains('?') {
            return (offset..offset, List::new(""));
        }
        let rest = &text[offset..];
        let end = rest
            .find(|character: char| character.is_whitespace() || matches!(character, '/' | '?'));
        let end = offset + end.unwrap_or(rest.len());
        let start = path.start + usize::from(before.starts_with('/'));
        let name = &text[start..offset];
        // An operation can have several parts, but the name of an index has one.
        let after_index = name
            .split_once('/')
            .filter(|(name, _)| !name.starts_with('_') || *name == "_all");
        if let Some((_, operation)) = after_index {
            let mut list = List::new(operation);
            list.add_all(&INDEX_OPERATIONS, CandidateKind::Function);
            return (offset - operation.len()..end, list);
        }
        let mut list = List::new(name);
        for (name, kind) in &self.places {
            list.add(name, encode(name), CandidateKind::Table, kind.name());
        }
        list.add_all(&SERVER_OPERATIONS, CandidateKind::Function);
        list.add_all(&ELASTICSEARCH_OPERATIONS, CandidateKind::Function);
        list.add_all(&OPEN_SEARCH_OPERATIONS, CandidateKind::Function);
        (start..end, list)
    }

    /// Suggests the names of a search and the fields.
    fn for_body(
        &self,
        text: &str,
        request: &Request,
        offset: usize,
        selected: Option<&str>,
    ) -> (Range<usize>, List) {
        let nothing = (offset..offset, List::new(""));
        let is_part = |character: char| {
            character.is_alphanumeric() || matches!(character, '_' | '.' | '@' | '-')
        };
        let mut tokens = request.body.as_slice();
        let open = tokens.last().filter(|token| !token.is_closed);
        let (start, is_in_text) = match open {
            Some(token) if token.kind == Kind::Text => (token.range.start + 1, true),
            Some(_) => return nothing,
            None => {
                let before = text[..offset].trim_end_matches(is_part);
                (before.len(), false)
            }
        };
        let line = text[..offset].rfind('\n').map_or(0, |end| end + 1);
        // A comment ends before the line break, and the last comment is not in the body.
        let last_end = tokens
            .last()
            .map_or(request.path.end, |last| last.range.end);
        let after = &text[last_end.max(line).min(offset)..offset];
        if after.contains("//") || after.contains('#') || text[last_end..offset].contains("/*") {
            return nothing;
        }
        let word_start = start - usize::from(is_in_text);
        let count = tokens.partition_point(|token| token.range.start < word_start);
        tokens = &tokens[..count];
        let is_value = match tokens.last().map(|token| token.kind) {
            Some(Kind::Sign('{')) => false,
            Some(Kind::Sign(':' | '[')) => true,
            Some(Kind::Sign(',')) => innermost(tokens) == Some('['),
            _ => return nothing,
        };
        let rest = &text[offset..];
        let end = offset + rest.find(|next| !is_part(next)).unwrap_or(rest.len());
        let mut list = List::new(&text[start..offset]);
        let quoted = |name: &str| {
            let name = Data::text(name).to_text();
            match is_in_text {
                true => name[1..name.len() - 1].to_owned(),
                false => name,
            }
        };
        for (name, kind) in self.fields_of(text, request, selected) {
            list.add(name, quoted(name), CandidateKind::Column, kind);
        }
        if !is_value {
            for name in NAMES {
                list.add(name, quoted(name), CandidateKind::Keyword, "");
            }
        }
        (start..end, list)
    }

    /// Returns the fields of the index in the path. Without a known index, all fields count.
    fn fields_of(
        &self,
        text: &str,
        request: &Request,
        selected: Option<&str>,
    ) -> BTreeMap<&str, &str> {
        let path = text[request.path.clone()].trim_start_matches('/');
        let name = path.split(['/', '?']).next().unwrap_or_default();
        let is_name = |known: &&String| encode(known) == name || known.as_str() == name;
        let known = self.fields.keys().find(is_name).map(String::as_str);
        let selected = known.or(selected.filter(|_| name.starts_with('_')));
        let fields = selected.and_then(|name| self.fields.get(name));
        let maps: Vec<_> = match fields {
            Some(fields) => vec![fields],
            None => self.fields.values().collect(),
        };
        let fields = maps.into_iter().flatten();
        fields
            .map(|(name, kind)| (name.as_str(), kind.as_str()))
            .collect()
    }
}

/// Returns the last bracket without an end.
fn innermost(tokens: &[Token]) -> Option<char> {
    let mut closed = 0;
    for token in tokens.iter().rev() {
        match token.kind {
            Kind::Sign('}' | ']') => closed += 1,
            Kind::Sign('{' | '[') if closed > 0 => closed -= 1,
            Kind::Sign(sign @ ('{' | '[')) => return Some(sign),
            _ => {}
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    fn known() -> Known {
        let known = Known::default();
        let entry = |kind, name: &str| PlaceEntry {
            place: Place::new(kind, [name]),
            count: None,
            is_system: false,
        };
        known.learn_places(&[
            entry(PlaceKind::Index, "orders"),
            entry(PlaceKind::Alias, "注文"),
            entry(PlaceKind::DataStream, "logs"),
        ]);
        let mapping = r#"{"orders": {"mappings": {"properties": {"title": {"type": "text",
            "fields": {"raw": {"type": "keyword"}}}, "total": {"type": "long"}}}}}"#;
        let orders = Place::new(PlaceKind::Index, ["orders"]);
        known.learn_mappings(&orders, &Data::parse(mapping).unwrap());
        let hit = r#"{"_source": {"message": "a", "host": [{"title_name": 1}]}}"#;
        let logs = Place::new(PlaceKind::DataStream, ["logs"]);
        known.learn_documents(&logs, &[Data::parse(hit).unwrap()]);
        known
    }

    /// Returns the replaced text, and the texts of the candidates. The sign ^ is the cursor.
    fn suggest(marked: &str) -> (String, Vec<String>) {
        let offset = marked.find('^').unwrap();
        let text = marked.replacen('^', "", 1);
        let found = known().suggest(&text, offset, None);
        let inserts = found.candidates.into_iter().map(|item| item.insert);
        (text[found.range].to_owned(), inserts.collect())
    }

    fn check(marked: &str, replaced: &str, expected: &[&str]) {
        let (range, found) = suggest(marked);
        assert_eq!(range, replaced, "{marked}");
        assert_eq!(found, expected, "{marked}");
    }

    #[test]
    fn a_line_starts_with_a_method() {
        check("p^", "p", &["POST", "PUT", "PATCH"]);
        check("GET /a\n\nde^L /b", "deL", &["DELETE"]);
        check("GET /a\n{}\nhe^", "he", &["HEAD"]);
        assert_eq!(suggest("^").1.len(), METHODS.len());
        assert!(suggest("# ge^").1.is_empty());
    }

    #[test]
    fn a_path_has_indexes_and_operations() {
        check("GET /ord^", "ord", &["orders"]);
        check("GET ord^ers/_search", "orders", &["orders"]);
        check("GET /注^", "注", &["%E6%B3%A8%E6%96%87"]);
        check("GET /_cat/ind^", "_cat/ind", &["_cat/indices"]);
        check(
            "GET /orders/_term^",
            "_term",
            &["_termvectors", "_terms_enum"],
        );
        check("GET /orders/_doc^/1", "_doc", &["_doc"]);
        check("GET /orders/_search?q^", "", &[]);
        assert!(suggest("GET /^").1.contains(&"_search".to_owned()));
    }

    #[test]
    fn a_body_has_words_and_fields() {
        check(
            "GET /orders/_search\n{\"query\": {\"match_ph^\"",
            "match_ph",
            &["match_phrase", "match_phrase_prefix"],
        );
        check("GET /orders/_search\n{hig^", "hig", &["\"highlight\""]);
        // The fields of the index in the path come first.
        check(
            "GET /orders/_search\n{\"sort\": [\"ti^tle\"]}",
            "title",
            &["title", "title.raw"],
        );
        check(
            "GET /logs/_search\n{\"query\": {\"term\": {\"title^",
            "title",
            &["host.title_name"],
        );
        check(
            "GET /_search\n{\"aggs\": {\"a\": {\"terms\": {\"field\": \"title^",
            "title",
            &["title", "title.raw", "host.title_name"],
        );
        check(
            "GET /orders/_search\n{\"a\": 1, \"tot^",
            "tot",
            &["total", "track_total_hits"],
        );
        check("GET /orders/_search\n{\"a\": [1, \"tot^", "tot", &["total"]);
    }

    #[test]
    fn some_places_have_no_suggestions() {
        for text in [
            "POST /_sql\n{\"query\": \"\"\"SELECT ti^",
            "GET /a\n{ // ti^",
            "GET /a\n{ /* ti^",
            "GET /a\n# ti^",
            "GET /a\n{\"a\" ti^",
            "GET /a\n{\"a\": \"b\" ^",
        ] {
            assert!(suggest(text).1.is_empty(), "{text}");
        }
    }
}
