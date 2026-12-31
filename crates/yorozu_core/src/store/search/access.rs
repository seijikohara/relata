//! Decides whether a request is certain to read.
//!
//! The server has no mode that only reads, so the rules of this file are the protection of
//! a connection. They examine the message that the server receives, not the text of the user.
//! A request is a change unless a rule accepts it.

mod ppl;

use std::borrow::Cow;

use hyper::Method;
use serde::de::IgnoredAny;

use super::{product::Release, request::Message};
use crate::{Access, Data, Error, Fields};

/// The largest number of times that a path can be encoded.
const MAX_ROUNDS: usize = 4;
/// The names of actions that the server also performs with `GET`.
const ACTIONS: [&str; 7] = [
    "_cache",
    "_close",
    "_flush",
    "_forcemerge",
    "_open",
    "_refresh",
    "_upgrade",
];
/// The words of the requests with `GET` that create a token, send a message, or load an index
/// into the memory of the server.
const HIDDEN_ACTIONS: [[&str; 2]; 3] = [
    ["_security", "enroll"],
    ["_notifications", "test"],
    ["_knn", "warmup"],
];
const SQL: &str = "_sql";
/// The paths that run a statement with SQL.
const SQL_PATHS: [&str; 2] = ["/_sql", "/_plugins/_sql"];
/// The parameters that do not contain a statement.
const SQL_PARAMETERS: [&str; 6] = [
    "error_trace",
    "filter_path",
    "format",
    "human",
    "pretty",
    "sanitize",
];
/// The first words of the statements that read.
const SQL_READING: [&str; 4] = ["select", "show", "describe", "explain"];
/// The words that a statement after `EXPLAIN` cannot contain.
const SQL_CHANGES: [&str; 9] = [
    "alter", "create", "delete", "drop", "insert", "merge", "replace", "truncate", "update",
];

/// The explanation for a statement that a protected connection refuses.
const SQL_REFUSAL: &str = "The connection is protected, so it accepts only a statement that is \
                           certain to read. Write one statement that starts with SELECT, SHOW, \
                           DESCRIBE, or EXPLAIN. Remove a comment, a bracket, or WITH before the \
                           first word. To run another statement, allow changes.";
const PPL: &str = "_ppl";
/// The path that runs a query with PPL.
const PPL_PATH: &str = "/_plugins/_ppl";
/// The words in the paths of the requests that can leave their result on the server.
const KEEPING_PATHS: [&str; 4] = ["_eql", PPL, "_query", SQL];
/// The options that leave a result on the server. Some of them do it only together with a slow
/// request, so their value does not decide.
const KEEPING_OPTIONS: [&str; 2] = ["keep_on_completion", "wait_for_completion_timeout"];
/// The parameter that replaces the body.
const BODY_PARAMETER: &str = "source";
/// The name of the operation that returns the next page of a search.
const SCROLL: &str = "scroll";

/// Where the name of an index stands before an operation.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Index {
    Missing,
    Optional,
    Needed,
}

/// Whether the identifier of a document or of a template follows an operation.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Id {
    Missing,
    Optional,
    Needed,
}

/// The servers that know an operation.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Servers {
    All,
    /// Elasticsearch, from the major and the minor number of a version.
    Elasticsearch(u32, u32),
    /// Every supported version of Elasticsearch.
    AnyElasticsearch,
    OpenSearch,
}

/// The operations that only read with `POST`. Some of them keep a state of the server for
/// the next page, but they change no data.
///
/// Elasticsearch 7 reads the path of an unknown operation as `/<index>/<type>/<id>` of a
/// document, and can create the index. So each operation names the servers that know it.
const READING: [(&str, Index, Id, Servers); 21] = [
    ("_analyze", Index::Optional, Id::Missing, Servers::All),
    ("_count", Index::Optional, Id::Missing, Servers::All),
    (
        "_eql/search",
        Index::Needed,
        Id::Missing,
        Servers::AnyElasticsearch,
    ),
    ("_explain", Index::Needed, Id::Needed, Servers::All),
    ("_field_caps", Index::Optional, Id::Missing, Servers::All),
    ("_mget", Index::Optional, Id::Missing, Servers::All),
    ("_msearch", Index::Optional, Id::Missing, Servers::All),
    (
        "_msearch/template",
        Index::Optional,
        Id::Missing,
        Servers::All,
    ),
    ("_mtermvectors", Index::Optional, Id::Missing, Servers::All),
    (
        "_pit",
        Index::Needed,
        Id::Missing,
        Servers::AnyElasticsearch,
    ),
    (
        "_query",
        Index::Missing,
        Id::Missing,
        Servers::Elasticsearch(8, 11),
    ),
    ("_rank_eval", Index::Optional, Id::Missing, Servers::All),
    (
        "_render/template",
        Index::Missing,
        Id::Optional,
        Servers::All,
    ),
    ("_search", Index::Optional, Id::Missing, Servers::All),
    (
        "_search/point_in_time",
        Index::Needed,
        Id::Missing,
        Servers::OpenSearch,
    ),
    ("_search/scroll", Index::Missing, Id::Missing, Servers::All),
    (
        "_search/template",
        Index::Optional,
        Id::Missing,
        Servers::All,
    ),
    ("_search_shards", Index::Optional, Id::Missing, Servers::All),
    ("_termvectors", Index::Needed, Id::Optional, Servers::All),
    (
        "_terms_enum",
        Index::Needed,
        Id::Missing,
        Servers::Elasticsearch(7, 14),
    ),
    (
        "_validate/query",
        Index::Optional,
        Id::Missing,
        Servers::All,
    ),
];

/// Returns what a message does on a server. A message that is not certain to read is a change.
pub(super) fn rate(message: &Message, release: Release) -> Access {
    let (path, parameters) = split(&message.path);
    let is_reading = forms(path).is_some_and(|forms| {
        let can_keep = KEEPING_PATHS.iter().any(|word| has_word(&forms, word));
        !forms.iter().any(|form| has_folder(form))
            && !(can_keep && keeps_result(message, parameters))
            && match message.method {
                Method::GET | Method::HEAD if has_word(&forms, SQL) => {
                    SQL_PATHS.contains(&path) && reads_sql(message, parameters)
                }
                // The server has only a request with POST.
                Method::GET | Method::HEAD if has_word(&forms, PPL) => false,
                Method::GET | Method::HEAD => reads_with_get(path, &forms),
                Method::POST if SQL_PATHS.contains(&path) => reads_sql(message, parameters),
                Method::POST if path == PPL_PATH => release.is_open_search() && reads_ppl(message),
                Method::POST => reads_with_post(path, release),
                _ => false,
            }
    });
    match is_reading {
        true => Access::Read,
        false => Access::Write,
    }
}

/// Explains why a protected connection refuses a message.
pub(super) fn refusal(message: &Message) -> Error {
    let (path, _) = split(&message.path);
    let statement = message.body.as_deref().and_then(statement);
    let Some(statement) = statement else {
        return Error::Protected;
    };
    if SQL_PATHS.contains(&path) && !is_query(&statement) {
        return Error::NotPossible(SQL_REFUSAL.to_owned());
    }
    match ppl::problem(&statement).filter(|_| path == PPL_PATH) {
        Some(problem) => Error::NotPossible(format!(
            "The connection is protected, so it accepts only a PPL query that is certain to read. \
             {problem} To run the query, allow changes."
        )),
        None => Error::Protected,
    }
}

/// Returns whether a message that reads gives the same answer a second time. The server
/// moves to the next page with each request of a scroll, so a second request loses a page.
pub(super) fn is_repeatable(message: &Message) -> bool {
    let (path, _) = split(&message.path);
    forms(path).is_some_and(|forms| !has_word(&forms, SCROLL))
}

/// Returns whether a message runs a statement with SQL or PPL.
pub(super) fn is_statement(message: &Message) -> bool {
    let (path, _) = split(&message.path);
    forms(path).is_some_and(|forms| has_word(&forms, SQL) || has_word(&forms, PPL))
}

/// Separates the path from the parameters.
pub(super) fn split(path: &str) -> (&str, &str) {
    path.split_once('?').unwrap_or((path, ""))
}

/// Returns the position of the first `%` that does not start a code such as `%2F`.
pub(super) fn wrong_code(text: &str) -> Option<usize> {
    let mut signs = text.match_indices('%').map(|(position, _)| position);
    signs.find(|position| code(&text.as_bytes()[*position..]).is_none())
}

/// Reads the code at the start of a text.
fn code(text: &[u8]) -> Option<u8> {
    let [b'%', first, second, ..] = text else {
        return None;
    };
    let digit = |byte: u8| char::from(byte).to_digit(16);
    u8::try_from(digit(*first)? * 16 + digit(*second)?).ok()
}

/// Replaces the codes such as `%2F` once, as the server does it. A wrong code stays.
pub(super) fn decode(text: &str) -> Cow<'_, str> {
    if !text.contains('%') {
        return Cow::Borrowed(text);
    }
    let mut bytes = Vec::with_capacity(text.len());
    let mut rest = text.as_bytes();
    while let Some(first) = rest.first() {
        let (byte, length) = code(rest).map_or((*first, 1), |byte| (byte, "%00".len()));
        bytes.push(byte);
        rest = &rest[length..];
    }
    Cow::Owned(String::from_utf8_lossy(&bytes).into_owned())
}

/// Returns a text in every form that a server between Yorozu and the database could create
/// from it. Returns `None` if the text has a wrong code, or too many layers of codes.
pub(super) fn forms(text: &str) -> Option<Vec<String>> {
    if wrong_code(text).is_some() {
        return None;
    }
    let mut forms = vec![text.to_owned()];
    for _ in 0..=MAX_ROUNDS {
        let last = forms.last()?;
        let next = decode(last).into_owned();
        if next == *last {
            return Some(forms);
        }
        forms.push(next);
    }
    None
}

/// Returns the parts of a path. Some servers also accept other signs between them.
fn pieces(form: &str) -> impl Iterator<Item = &str> {
    form.split(['/', '\\', ';', '?', '#'])
}

/// Returns whether a form of a path contains the name of a folder that leads to another path.
pub(super) fn has_folder(form: &str) -> bool {
    form.to_ascii_lowercase().contains("%2e")
        || pieces(form).any(|piece| matches!(piece.trim(), "." | ".."))
}

/// Returns whether a form of a path contains a word, in any case.
fn has_word(forms: &[String], word: &str) -> bool {
    let is_word = |character: char| character.is_ascii_alphanumeric() || character == '_';
    forms.iter().any(|form| {
        form.split(|character| !is_word(character))
            .any(|part| part.eq_ignore_ascii_case(word))
    })
}

fn reads_with_get(path: &str, forms: &[String]) -> bool {
    let Some(rest) = path.strip_prefix('/') else {
        return false;
    };
    // The server ignores a slash at the end. Other empty parts can lead to another path.
    let rest = rest.strip_suffix('/').unwrap_or(rest);
    let is_regular = path == "/" || rest.split('/').all(|part| !part.is_empty());
    is_regular
        && !ACTIONS.iter().any(|action| has_word(forms, action))
        && !HIDDEN_ACTIONS
            .iter()
            .any(|words| words.iter().all(|word| has_word(forms, word)))
}

fn reads_with_post(path: &str, release: Release) -> bool {
    let Some(path) = path.strip_prefix('/') else {
        return false;
    };
    let after_index = path.split_once('/').filter(|(name, _)| is_index(name));
    READING.iter().any(|(operation, index, id, servers)| {
        let matches = |path: &str| match path.strip_prefix(operation) {
            Some("") => *id != Id::Needed,
            Some(rest) => {
                let name = rest.strip_prefix('/');
                *id != Id::Missing && name.is_some_and(|name| !name.contains('/') && is_name(name))
            }
            None => false,
        };
        let is_after_index = || after_index.is_some_and(|(_, rest)| matches(rest));
        let is_known = match servers {
            Servers::All => true,
            Servers::Elasticsearch(major, minor) => release.is_elasticsearch_since(*major, *minor),
            Servers::AnyElasticsearch => !release.is_open_search(),
            Servers::OpenSearch => release.is_open_search(),
        };
        is_known
            && match index {
                Index::Missing => matches(path),
                Index::Optional => matches(path) || is_after_index(),
                Index::Needed => is_after_index(),
            }
    })
}

fn is_index(part: &str) -> bool {
    part == "_all" || is_name(part)
}

/// Returns whether a part of a path cannot be the name of an operation in any form.
fn is_name(part: &str) -> bool {
    forms(part).is_some_and(|forms| {
        let mut pieces = forms.iter().flat_map(|form| pieces(form));
        pieces.all(|piece| {
            let piece = piece.trim();
            !piece.is_empty() && !piece.starts_with('_')
        })
    })
}

/// Returns whether a request runs one statement that reads. OpenSearch also deletes documents
/// with SQL.
fn reads_sql(message: &Message, parameters: &str) -> bool {
    let has_known_parameters = parameters.split('&').all(|parameter| {
        let name = parameter.split('=').next().unwrap_or_default();
        name.is_empty() || SQL_PARAMETERS.contains(&name)
    });
    let body = message.body.as_deref().filter(|_| !message.is_lines);
    has_known_parameters && body.and_then(statement).is_some_and(|text| is_query(&text))
}

/// Returns whether a request runs one query that reads.
fn reads_ppl(message: &Message) -> bool {
    let body = message.body.as_deref().filter(|_| !message.is_lines);
    body.and_then(statement)
        .is_some_and(|query| ppl::problem(&query).is_none())
}

/// Returns whether the server can keep the result of a request. A body that Yorozu cannot read
/// can contain the option.
fn keeps_result(message: &Message, parameters: &str) -> bool {
    let has_parameter = parameters.split('&').any(|parameter| {
        let name = parameter.split('=').next().unwrap_or_default();
        forms(name).is_none_or(|forms| {
            let mut forms = forms.iter().map(String::as_str);
            forms.any(|name| name == BODY_PARAMETER || KEEPING_OPTIONS.contains(&name))
        })
    });
    let has_field = message.body.as_deref().is_some_and(|body| {
        fields(body).is_none_or(|fields| {
            let mut names = fields.iter().map(|(name, _)| name.as_str());
            names.any(|name| KEEPING_OPTIONS.contains(&name))
        })
    });
    has_parameter || has_field
}

/// Returns the fields of a body with strict JSON.
fn fields(body: &str) -> Option<Fields> {
    serde_json::from_str::<IgnoredAny>(body).ok()?;
    match Data::parse(body).ok()? {
        Data::Object(fields) => Some(fields),
        _ => None,
    }
}

/// Returns the statement of a body. The servers can choose another value if a name is there
/// twice, so such a body has no statement.
pub(super) fn statement(body: &str) -> Option<String> {
    let fields = fields(body)?;
    let is_unique = |name: &str| {
        let same = fields.iter().filter(|(other, _)| other == name);
        same.count() == 1
    };
    let is_valid = fields.iter().all(|(name, _)| is_unique(name));
    let (_, query) = fields.iter().find(|(name, _)| name == "query")?;
    query.as_text().filter(|_| is_valid).map(str::to_owned)
}

/// Returns whether a text is one statement that reads. The first word decides, as in the
/// server. So a comment, a bracket, or `WITH` before the first word makes it a change.
fn is_query(text: &str) -> bool {
    let is_word = |character: char| character.is_alphanumeric() || character == '_';
    let text = text.trim();
    let text = text.strip_suffix(';').unwrap_or(text);
    if text.contains(';') {
        return false;
    }
    let mut words = text.split(|character| !is_word(character));
    let first = words.next().unwrap_or_default().to_ascii_lowercase();
    let is_change = |word: &str| {
        SQL_CHANGES
            .iter()
            .any(|change| word.eq_ignore_ascii_case(change))
    };
    SQL_READING.contains(&first.as_str()) && (first != "explain" || !words.any(is_change))
}

#[cfg(test)]
mod tests;
