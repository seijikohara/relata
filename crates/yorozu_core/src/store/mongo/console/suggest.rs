//! Suggests names while the user types a command.

use super::{
    super::{
        access::{READING_STAGES, WRITING_STAGES},
        known::Known,
        names::{self, COLLECTION_OPERATIONS, DATABASE_OPERATIONS},
    },
    operators::{CONDITIONS, EXPRESSIONS, UPDATES},
    scan::{Token, TokenKind, commands, is_open_text, is_part_of_word, tokens},
};
use crate::{Candidate, CandidateKind, Data, Suggestions};

/// The largest number of candidates in an answer, as for SQL.
const MAX_CANDIDATES: usize = 200;
/// The operations after `find`.
const FIND_CHAIN: [&str; 11] = [
    "collation",
    "count",
    "explain",
    "hint",
    "limit",
    "maxTimeMS",
    "pretty",
    "projection",
    "skip",
    "sort",
    "toArray",
];
/// The operations after `aggregate`.
const AGGREGATE_CHAIN: [&str; 4] = ["explain", "maxTimeMS", "pretty", "toArray"];

/// The position of the cursor in a command.
#[derive(Debug, Default)]
struct Position<'a> {
    /// The name from `getSiblingDB`.
    database: Option<&'a str>,
    /// The parts of the name of the collection.
    collection: Vec<&'a str>,
    /// The operation, such as `find`.
    operation: Option<&'a str>,
    /// The function with the cursor in its values.
    function: Option<&'a str>,
}

/// Collects the candidates for the typed text.
struct List<'a> {
    typed: &'a str,
    candidates: Vec<(bool, Candidate)>,
}

impl List<'_> {
    /// Adds a candidate if it contains the typed text, in any case.
    fn add(&mut self, label: &str, insert: String, kind: CandidateKind) {
        let (name, typed) = (label.to_lowercase(), self.typed.to_lowercase());
        let is_new = !self
            .candidates
            .iter()
            .any(|(_, known)| known.label == label);
        if name.contains(&typed) && is_new {
            let candidate = Candidate {
                label: label.to_owned(),
                insert,
                kind,
                detail: String::new(),
            };
            // The names that start with the text come first.
            self.candidates.push((!name.starts_with(&typed), candidate));
        }
    }

    fn add_all<'b>(&mut self, names: impl IntoIterator<Item = &'b &'b str>, kind: CandidateKind) {
        for name in names {
            self.add(name, (*name).to_owned(), kind);
        }
    }
}

/// Suggests names for the position of the cursor in bytes. `selected` is the database for
/// a command without a database.
pub(super) fn suggest(
    text: &str,
    offset: usize,
    selected: Option<&str>,
    known: &Known,
) -> Suggestions {
    let offset = (0..=offset.min(text.len()))
        .rev()
        .find(|offset| text.is_char_boundary(*offset))
        .unwrap_or_default();
    let command = commands(text).into_iter().rev();
    let start = command
        .map(|command| command.start)
        .find(|start| *start <= offset)
        .unwrap_or_default();
    // A separator before the cursor starts a new command.
    let mut code = tokens(&text[start..offset]);
    for token in &mut code {
        token.range = token.range.start + start..token.range.end + start;
    }
    let last = code.last();
    let is_comment = last.is_some_and(|last| {
        let is_open = !text[last.range.clone()].ends_with("*/");
        last.kind == TokenKind::Comment && is_open && last.range.end == offset
    });
    if is_comment {
        return Suggestions {
            range: offset..offset,
            candidates: Vec::new(),
        };
    }
    code.retain(|token| token.kind != TokenKind::Comment);
    if let Some(end) = code.iter().rposition(|token| token.is_sign(';')) {
        code.drain(..=end);
    }
    // The word at the cursor, or the open text.
    let word = code.pop_if(|last| {
        let is_open_text = last.kind == TokenKind::Text && is_open_text(&text[last.range.clone()]);
        last.range.end == offset && (last.kind == TokenKind::Word || is_open_text)
    });
    let is_in_text = word
        .as_ref()
        .is_some_and(|word| word.kind == TokenKind::Text);
    let range = match &word {
        Some(word) => {
            word.range.start + usize::from(is_in_text)..word_end(text, offset, is_in_text)
        }
        None => offset..word_end(text, offset, false),
    };
    let mut list = List {
        typed: &text[range.start..offset],
        candidates: Vec::new(),
    };
    fill(&mut list, text, &code, is_in_text, selected, known);
    let mut candidates = list.candidates;
    candidates.sort_by_key(|(is_later, _)| *is_later);
    candidates.truncate(MAX_CANDIDATES);
    Suggestions {
        range,
        candidates: candidates
            .into_iter()
            .map(|(_, candidate)| candidate)
            .collect(),
    }
}

fn word_end(text: &str, offset: usize, is_in_text: bool) -> usize {
    let rest = &text[offset..];
    let is_part = |character| is_part_of_word(character) || (is_in_text && character == '.');
    let length = rest.find(|character| !is_part(character));
    offset + length.unwrap_or(rest.len())
}

/// Adds the candidates that fit after the tokens.
fn fill(
    list: &mut List<'_>,
    text: &str,
    code: &[Token],
    is_in_text: bool,
    selected: Option<&str>,
    known: &Known,
) {
    let Some(first) = code.first() else {
        if !is_in_text {
            list.add_all(
                &["db", "show collections", "show dbs"],
                CandidateKind::Keyword,
            );
        }
        return;
    };
    if first.is_word(text, "show") && code.len() == 1 {
        return list.add_all(&["collections", "dbs"], CandidateKind::Keyword);
    }
    if !first.is_word(text, "db") {
        return;
    }
    let position = position(text, &code[1..]);
    let database = position.database.or(selected).unwrap_or_default();
    let collection = position.collection.join(".");
    let is_after = |sign| code.last().is_some_and(|last| last.is_sign(sign));
    let Some(function) = position.function else {
        if !is_after('.') || is_in_text {
            return;
        }
        match position.operation {
            Some("find") => list.add_all(&FIND_CHAIN, CandidateKind::Function),
            Some("aggregate") => list.add_all(&AGGREGATE_CHAIN, CandidateKind::Function),
            Some(_) => {}
            None if collection.is_empty() => {
                add_collections(list, &known.collections(database), false);
                list.add_all(&DATABASE_OPERATIONS, CandidateKind::Function);
            }
            None => list.add_all(&COLLECTION_OPERATIONS, CandidateKind::Function),
        }
        return;
    };
    match function {
        "getCollection" if is_in_text => {
            add_collections(list, &known.collections(database), true);
        }
        "getCollection" | "getSiblingDB" => {}
        _ if collection.is_empty() => {}
        _ => {
            let is_name = is_in_text || is_after('{') || is_after(',');
            let fields = known.fields(database, &collection);
            if is_name && !list.typed.starts_with('$') {
                for field in fields.iter() {
                    list.add(field, field_name(field, is_in_text), CandidateKind::Column);
                }
            }
            if is_name || !list.typed.is_empty() {
                add_operators(list, position.operation.unwrap_or_default());
            }
            // An expression names a field with the sign $ in a text.
            if is_in_text && list.typed.starts_with('$') {
                for field in fields.iter() {
                    let name = format!("${field}");
                    list.add(&name, field_name(&name, true), CandidateKind::Column);
                }
            }
        }
    }
}

/// Finds the target and the function at the end of the tokens after `db`.
fn position<'a>(text: &'a str, code: &[Token]) -> Position<'a> {
    let mut position = Position::default();
    // The functions with open parentheses. An object or a list has no name.
    let mut open: Vec<Option<&str>> = Vec::new();
    for (index, token) in code.iter().enumerate() {
        let previous = index.checked_sub(1).map(|index| &code[index]);
        let next = code.get(index + 1);
        let content = token.content(text);
        match token.kind {
            TokenKind::Sign('(') => {
                let name = previous.filter(|previous| previous.kind == TokenKind::Word);
                open.push(name.map(|name| name.content(text)));
            }
            TokenKind::Sign('[' | '{') => open.push(None),
            TokenKind::Sign(')' | ']' | '}') => drop(open.pop()),
            TokenKind::Text if position.operation.is_none() => match open.last() {
                Some(Some("getSiblingDB")) => position.database = Some(content),
                Some(Some("getCollection") | None) => position.collection.push(content),
                _ => {}
            },
            TokenKind::Word if open.is_empty() && position.operation.is_none() => {
                let is_call = next.is_some_and(|next| next.is_sign('('));
                match content {
                    "getSiblingDB" | "getCollection" if is_call => {}
                    _ if is_call => position.operation = Some(content),
                    _ => position.collection.push(content),
                }
            }
            _ => {}
        }
    }
    position.function = open.into_iter().flatten().next();
    position
}

fn add_collections(list: &mut List<'_>, names: &[String], is_in_text: bool) {
    for name in names {
        let expression = names::collection(name);
        let insert = match expression.strip_prefix("db.") {
            _ if is_in_text => escaped(name),
            Some(expression) => expression.to_owned(),
            None => expression,
        };
        list.add(name, insert, CandidateKind::Table);
    }
}

/// Writes the name of a field. A path needs quotation marks.
fn field_name(name: &str, is_in_text: bool) -> String {
    let is_plain = name.chars().all(is_part_of_word)
        && !name.starts_with(|character: char| character.is_ascii_digit());
    match (is_in_text, is_plain) {
        (true, _) => escaped(name),
        (false, true) => name.to_owned(),
        (false, false) => Data::text(name).to_text(),
    }
}

/// Writes the content of a text without its quotation marks. Both marks get a backslash,
/// because the user can type each of them.
fn escaped(name: &str) -> String {
    let text = Data::text(name).to_text();
    text[1..text.len() - 1].replace('\'', "\\'")
}

fn add_operators(list: &mut List<'_>, operation: &str) {
    let kind = CandidateKind::Keyword;
    match operation {
        "aggregate" => {
            list.add_all(&READING_STAGES, kind);
            list.add_all(&WRITING_STAGES, kind);
            list.add_all(&CONDITIONS, kind);
            list.add_all(&EXPRESSIONS, kind);
        }
        "updateOne" | "updateMany" | "findOneAndUpdate" | "bulkWrite" => {
            list.add_all(&UPDATES, kind);
            list.add_all(&CONDITIONS, kind);
        }
        "insertOne" | "insertMany" => {}
        _ => list.add_all(&CONDITIONS, kind),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::{Place, PlaceKind};

    fn known() -> Known {
        let known = Known::default();
        let names = ["orders", "order-items", "users"].map(str::to_owned);
        known.learn_collections("shop", names.into_iter());
        let place = Place::new(PlaceKind::Collection, ["shop", "orders"]);
        known.learn_fields(&place, ["_id", "status", "items[].price"].into_iter());
        known
    }

    /// Suggests for the position of the sign `|`. Returns the replaced text and the texts
    /// of the candidates.
    fn suggestions(text: &str) -> (String, Vec<String>) {
        let offset = text.find('|').unwrap();
        let text = text.replace('|', "");
        let found = suggest(&text, offset, Some("shop"), &known());
        let inserts = found
            .candidates
            .into_iter()
            .map(|candidate| candidate.insert);
        (text[found.range].to_owned(), inserts.collect())
    }

    #[test]
    fn a_name_follows_a_point() {
        let (word, names) = suggestions("db.|");
        assert_eq!(word, "");
        assert_eq!(
            names[..3],
            ["orders", "getCollection(\"order-items\")", "users"]
        );
        assert!(names.contains(&"runCommand".to_owned()));
        let (word, names) = suggestions("db.a.drop();\ndb.or|d.find()");
        assert_eq!((word.as_str(), names[0].as_str()), ("ord", "orders"));
        let (_, names) = suggestions("db.orders.find|");
        assert_eq!(names[..2], ["find", "findOne"]);
        let (_, names) = suggestions("db.getCollection('x').ins|");
        assert_eq!(names, ["insertMany", "insertOne"]);
        let (_, names) = suggestions("db.orders.find({ a: 1 }).so|");
        assert_eq!(names, ["sort"]);
        let (_, names) = suggestions("db.getSiblingDB('crm').or|");
        assert_eq!(names, Vec::<String>::new());
        assert_eq!(
            suggestions("db.getCollection(\"us|\")"),
            ("us".into(), vec!["users".into()])
        );
    }

    #[test]
    fn a_condition_has_fields_and_operators() {
        let (_, names) = suggestions("db.orders.find({ |");
        assert_eq!(names[..4], ["_id", "status", "\"items.price\"", "$all"]);
        let (word, names) = suggestions("db.orders.find({ status: 1, 'items.pr|i': 1 })");
        assert_eq!(
            (word.as_str(), names),
            ("items.pri", vec!["items.price".to_owned()])
        );
        let (_, names) = suggestions("db.orders.find({ status: { $n| } })");
        assert_eq!(names[..2], ["$ne", "$near"]);
        let (_, names) = suggestions("db.orders.updateOne({}, { $se|");
        assert_eq!(names, ["$set", "$setOnInsert"]);
        let (_, names) = suggestions("db.orders.aggregate([{ $group: { _id: \"$st|\" } }])");
        assert_eq!(names.last().unwrap(), "$status");
        let (_, names) = suggestions("db.orders.aggregate([{ $ma|");
        assert_eq!(names[0], "$match");
        assert_eq!(
            suggestions("db.orders.find({ status: |").1,
            Vec::<String>::new()
        );
    }

    #[test]
    fn other_positions_have_few_suggestions() {
        assert_eq!(suggestions("|").1, ["db", "show collections", "show dbs"]);
        assert_eq!(suggestions("db.a.find(); d|").1, ["db", "show dbs"]);
        assert_eq!(suggestions("db|.orders").1, ["db", "show dbs"]);
        assert_eq!(suggestions("show |").1, ["collections", "dbs"]);
        for text in ["// db.|", "/* db.|", "x.|", "db.orders.find('x') |"] {
            let names = suggestions(text).1;
            assert_eq!(names, Vec::<String>::new(), "{text}");
        }
        // The position can be wrong for a moment, because the text changes at any time.
        let found = suggest("é", 1, None, &known());
        assert_eq!(found.range, 0..2);
        suggest("db.", 90, None, &known());
    }
}
