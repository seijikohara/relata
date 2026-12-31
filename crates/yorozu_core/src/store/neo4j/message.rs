//! The messages of the Query API.

use std::{ops::Range, sync::Arc};

use bytes::Bytes;
use hyper::{
    Method,
    header::{ACCEPT, CONTENT_TYPE, HeaderName, HeaderValue},
};
use serde_json::{Map, Value as Json, json};

use super::answer::Summary;
use crate::{Access, Data, Error, http};

/// The formats of the values, and the first version with each of them. The format for
/// older versions has no vectors and no UUIDs.
static FORMATS: [(Version, HeaderValue); 3] = [
    (
        Version(2026, 7),
        HeaderValue::from_static("application/vnd.neo4j.query.v1.2"),
    ),
    (
        Version(2025, 11),
        HeaderValue::from_static("application/vnd.neo4j.query.v1.1"),
    ),
    (
        Version(0, 0),
        HeaderValue::from_static("application/vnd.neo4j.query"),
    ),
];
/// The header that names the server of an open transaction. Neo4j Aura needs it.
pub(super) const AFFINITY: HeaderName = HeaderName::from_static("neo4j-cluster-affinity");
/// The name of the tag in the metadata of a transaction.
const TAG: &str = "yorozu";

/// The first two numbers of a version, such as 5.26 and 2026.07.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord)]
pub(super) struct Version(pub u32, pub u32);

impl Version {
    /// Reads a text such as `2026.07.1` or `5.27-aura`.
    pub fn read(text: &str) -> Self {
        let mut numbers = text
            .split(|character: char| !character.is_ascii_digit())
            .map(|number| number.parse().unwrap_or_default());
        Self(
            numbers.next().unwrap_or_default(),
            numbers.next().unwrap_or_default(),
        )
    }

    /// Returns whether a request can contain metadata for its transaction.
    pub fn has_metadata(self) -> bool {
        self >= Self(2026, 4)
    }

    /// Returns whether a transaction can have more than one request.
    pub fn has_transactions(self) -> bool {
        self >= Self(5, 26)
    }

    fn format(self) -> HeaderValue {
        let mut formats = FORMATS.iter();
        let format = formats.find(|(first, _)| self >= *first);
        format.map_or(HeaderValue::from_static(""), |(_, format)| format.clone())
    }
}

/// What a request can leave on the server if its answer is missing.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum Effect {
    /// Nothing. The request reads, or the server discards its open transaction.
    #[default]
    Nothing,
    /// The changes of a statement, because the server saves them at its end.
    Change,
    /// A part of the changes, because the statement saves them in several transactions.
    Parts,
    /// The changes of an open transaction.
    Commit,
}

impl Effect {
    /// Selects the error for an answer that explains nothing. `reason` describes the
    /// answer for a change, and `error` is the explanation if nothing can be there.
    pub fn unclear(self, reason: String, error: Error) -> Error {
        match self {
            Self::Nothing => error,
            Self::Change | Self::Parts => Error::Incomplete(reason),
            Self::Commit => Error::CommitUnknown,
        }
    }

    /// Selects the error for an answer without an end. The text of `error` already tells
    /// the user to check the data.
    pub fn cut(self, error: Error) -> Error {
        match (self, error) {
            (Self::Nothing | Self::Change, error) => error,
            (Self::Parts, Error::ConnectionLost(reason)) => {
                Error::Incomplete(format!("The connection to the server was lost: {reason}"))
            }
            (Self::Parts, error) => Error::Incomplete(error.to_string()),
            (Self::Commit, _) => Error::CommitUnknown,
        }
    }
}

/// A statement with its parameters.
#[derive(Clone, Debug)]
pub(super) struct Statement {
    pub text: String,
    /// The part of the text that the user wrote. An error has its position there.
    pub origin: Range<usize>,
    pub parameters: Map<String, Json>,
    pub access: Access,
    /// The effect in a transaction of its own.
    pub effect: Effect,
}

impl Statement {
    pub fn read(text: impl Into<String>) -> Self {
        let text = text.into();
        Self {
            origin: 0..text.len(),
            text,
            parameters: Map::new(),
            access: Access::Read,
            effect: Effect::Nothing,
        }
    }

    pub fn write(text: impl Into<String>) -> Self {
        Self {
            access: Access::Write,
            effect: Effect::Change,
            ..Self::read(text)
        }
    }

    /// Adds a parameter with a text.
    pub fn with(mut self, name: &str, text: &str) -> Self {
        let value = json!({ "$type": "String", "_value": text });
        self.parameters.insert(name.to_owned(), value);
        self
    }

    /// Adds a parameter with a number.
    pub fn with_number(mut self, name: &str, number: usize) -> Self {
        let value = json!({ "$type": "Integer", "_value": number.to_string() });
        self.parameters.insert(name.to_owned(), value);
        self
    }
}

/// A request, and what the explanation of an error needs.
#[derive(Clone, Debug)]
pub(super) struct Request {
    pub method: Method,
    pub path: String,
    pub headers: Vec<(HeaderName, HeaderValue)>,
    pub body: Option<Json>,
    pub text: String,
    pub origin: Range<usize>,
    pub effect: Effect,
}

/// What a request for a statement needs besides the statement.
#[derive(Clone, Copy, Debug)]
pub(super) struct Settings<'a> {
    pub version: Version,
    pub tag: &'a str,
    pub bookmarks: &'a [String],
}

impl Request {
    /// Creates a request without a statement.
    pub fn new(method: Method, path: String, version: Version) -> Self {
        let format = version.format();
        Self {
            method,
            path,
            headers: vec![(ACCEPT, format.clone()), (CONTENT_TYPE, format)],
            body: None,
            text: String::new(),
            origin: 0..0,
            effect: Effect::Nothing,
        }
    }

    /// Adds what a new transaction needs.
    pub fn starting(mut self, access: Access, settings: &Settings<'_>) -> Self {
        let mode = match access {
            Access::Read => "READ",
            Access::Write => "WRITE",
        };
        let mut body = self.body.take().unwrap_or_else(|| json!({}));
        body["accessMode"] = json!(mode);
        if !settings.bookmarks.is_empty() {
            body["bookmarks"] = json!(settings.bookmarks);
        }
        if settings.version.has_metadata() {
            body["txMetadata"] = json!({ TAG: { "$type": "String", "_value": settings.tag } });
        }
        self.body = Some(body);
        self
    }

    /// Adds a statement. A server without metadata finds the tag in the text.
    pub fn running(mut self, statement: &Statement, settings: &Settings<'_>) -> Self {
        self.text.clone_from(&statement.text);
        self.origin = statement.origin.clone();
        if !settings.version.has_metadata() {
            // The last line can be a comment.
            self.text = format!("{}\n/* {TAG}:{} */", self.text, settings.tag);
        }
        let mut body = self.body.take().unwrap_or_else(|| json!({}));
        body["statement"] = json!(self.text);
        body["includeCounters"] = json!(true);
        if !statement.parameters.is_empty() {
            body["parameters"] = Json::Object(statement.parameters.clone());
        }
        self.body = Some(body);
        self
    }

    pub fn to_http(&self, authorization: Option<http::Authorization>) -> http::Request {
        let body = self.body.as_ref().map(Json::to_string);
        http::Request {
            method: self.method.clone(),
            path: self.path.clone(),
            headers: self.headers.clone(),
            authorization,
            body: Bytes::from(body.unwrap_or_default()),
        }
    }
}

/// The answer of the server for a statement.
#[derive(Debug, Default)]
pub(super) struct Reply {
    pub columns: Arc<[String]>,
    pub rows: Vec<Vec<Data>>,
    /// Missing if nobody read the answer until its end.
    pub summary: Option<Summary>,
    /// The value of [`AFFINITY`].
    pub affinity: Option<HeaderValue>,
}

/// Returns the path of a database. The name can contain any character.
pub(super) fn path(database: &str) -> String {
    let mut path = "/db/".to_owned();
    for byte in database.bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'.' | b'_') {
            path.push(char::from(byte));
        } else {
            path.push_str(&format!("%{byte:02X}"));
        }
    }
    path + "/query/v2"
}

#[cfg(test)]
mod tests {
    use super::*;

    const TAGGED: Settings<'_> = Settings {
        version: Version(5, 26),
        tag: "t.",
        bookmarks: &[],
    };

    #[test]
    fn a_version_decides_the_format() {
        for (text, version, format) in [
            ("5.27-aura", Version(5, 27), ""),
            ("2025.11.2", Version(2025, 11), ".v1.1"),
            ("2026.07.0", Version(2026, 7), ".v1.2"),
            ("2027.01", Version(2027, 1), ".v1.2"),
        ] {
            assert_eq!(Version::read(text), version);
            assert_eq!(
                version.format(),
                format!("application/vnd.neo4j.query{format}")
            );
        }
    }

    #[test]
    fn a_name_cannot_leave_its_path() {
        assert_eq!(path("shop-1.a"), "/db/shop-1.a/query/v2");
        assert_eq!(path("a/é?"), "/db/a%2F%C3%A9%3F/query/v2");
    }

    #[test]
    fn an_older_server_finds_the_tag_in_the_text() {
        let statement = Statement::read("RETURN 1 // one");
        let request = |settings: &Settings<'_>| {
            Request::new(Method::POST, path("neo4j"), settings.version)
                .starting(statement.access, settings)
                .running(&statement, settings)
        };
        let old = request(&TAGGED);
        assert_eq!(old.text, "RETURN 1 // one\n/* yorozu:t. */");
        assert_eq!(old.origin, 0..15);
        let body = old.body.unwrap();
        assert_eq!(body["accessMode"], "READ");
        assert!(body.get("txMetadata").is_none());

        let new = request(&Settings {
            version: Version(2026, 7),
            bookmarks: &["FB:1".to_owned()],
            ..TAGGED
        });
        assert_eq!(new.text, "RETURN 1 // one");
        let body = new.body.unwrap();
        assert_eq!(body["txMetadata"]["yorozu"]["_value"], "t.");
        assert_eq!(body["bookmarks"], json!(["FB:1"]));
    }
}
