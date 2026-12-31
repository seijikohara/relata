//! The requests, separated into the ones that only read and the other ones.

use hyper::Method;

use super::{Permit, access, json, product::Release};
use crate::{Access, Data, Error};

/// The time that the server keeps the state of an index for the next page.
const KEEP_ALIVE: &str = "5m";
/// The columns of the list with the indexes.
const INDEX_COLUMNS: &str = "index,health,status,docs.count,store.size";

/// A message for the server.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Message {
    pub method: Method,
    /// The path and the parameters, with percent-encoding.
    pub path: String,
    /// JSON.
    pub body: Option<String>,
    /// Whether each line of the body is JSON of its own, as for `_bulk`.
    pub is_lines: bool,
}

/// A request that changes no document, no index, and no setting.
///
/// The server has no mode that only reads, so this type is the protection. Only the
/// functions of this file create a value. Each one describes a fixed request, or examines
/// the request of the user.
#[derive(Clone, Debug)]
pub(super) struct Read(Message);

/// A request that can change something.
#[derive(Clone, Debug)]
pub(super) struct Write(Message);

/// A request of the user, after the check of the protection. Nothing changes the message
/// afterwards.
#[derive(Clone, Debug)]
pub(super) enum Checked {
    Read(Read),
    Write(Write),
}

impl Checked {
    /// Refuses a message that is not certain to read if the connection is protected.
    pub fn new(message: Message, release: Release, permit: Option<Permit>) -> Result<Self, Error> {
        match (access::rate(&message, release), permit) {
            (Access::Read, _) => Ok(Self::Read(Read(message))),
            (Access::Write, Some(permit)) => Ok(Self::Write(Write::new(message, permit))),
            (Access::Write, None) => Err(access::refusal(&message)),
        }
    }

    pub fn access(&self) -> Access {
        match self {
            Self::Read(_) => Access::Read,
            Self::Write(_) => Access::Write,
        }
    }

    /// Returns whether the request can start again after the loss of the connection.
    pub fn is_repeatable(&self) -> bool {
        match self {
            Self::Read(request) => access::is_repeatable(request.message()),
            Self::Write(_) => false,
        }
    }

    pub fn message(&self) -> &Message {
        match self {
            Self::Read(request) => request.message(),
            Self::Write(request) => request.message(),
        }
    }
}

impl Write {
    pub fn new(message: Message, _: Permit) -> Self {
        Self(message)
    }

    /// Makes the last changes of an index visible for a search.
    pub fn refresh(index: &str, permit: Permit) -> Self {
        let path = format!("/{}/_refresh", encode(index));
        Self::new(Message::new(Method::POST, path), permit)
    }

    pub fn message(&self) -> &Message {
        &self.0
    }
}

impl Message {
    pub fn new(method: Method, path: impl Into<String>) -> Self {
        Self {
            method,
            path: path.into(),
            body: None,
            is_lines: false,
        }
    }

    pub fn with(mut self, body: &Data) -> Result<Self, Error> {
        self.body = Some(json::write(body)?);
        Ok(self)
    }
}

impl Read {
    fn get(path: impl Into<String>) -> Self {
        Self(Message::new(Method::GET, path))
    }

    pub fn message(&self) -> &Message {
        &self.0
    }

    /// Asks for the name and the version of the product.
    pub fn info() -> Self {
        Self::get("/")
    }

    /// Lists the indexes, the aliases, and the data streams.
    pub fn names() -> Self {
        Self::get("/_resolve/index/*?expand_wildcards=all")
    }

    /// Lists the indexes with their size. The name can be an alias or a data stream.
    pub fn sizes(name: Option<&str>) -> Self {
        let name = name.map_or_else(String::new, |name| format!("/{}", encode(name)));
        Self::get(format!(
            "/_cat/indices{name}?format=json&expand_wildcards=all&h={INDEX_COLUMNS}"
        ))
    }

    /// Lists the fields that contain documents of their own, with their indexes.
    pub fn nested_fields() -> Self {
        // An index without the field makes the server name the other ones.
        Self::get(
            "/_field_caps?fields=*&include_unmapped=true&expand_wildcards=all\
             &filter_path=fields.*.nested",
        )
    }

    /// Returns the aliases, the mappings, and the settings of each index.
    pub fn index(name: &str) -> Self {
        Self::get(format!("/{}?flat_settings=true", encode(name)))
    }

    /// Returns the indexes of a data stream.
    pub fn data_stream(name: &str) -> Self {
        Self::get(format!("/_data_stream/{}", encode(name)))
    }

    /// Returns only the mappings of each index.
    pub fn mapping(name: &str) -> Self {
        Self::get(format!("/{}/_mapping", encode(name)))
    }

    /// Returns the current content of a document. With `has_vectors`, the request asks for the
    /// vectors, as in a search.
    pub fn document(index: &str, id: &str, routing: Option<&str>, has_vectors: bool) -> Self {
        let vectors = has_vectors.then(|| "_source_exclude_vectors=false".to_owned());
        let routing = routing.map(|routing| format!("routing={}", encode(routing)));
        let parameters: Vec<String> = vectors.into_iter().chain(routing).collect();
        let start = if parameters.is_empty() { "" } else { "?" };
        Self::get(format!(
            "/{}/_doc/{}{start}{}",
            encode(index),
            encode(id),
            parameters.join("&")
        ))
    }

    /// Searches the documents. A search with a point in time has no name.
    pub fn search(name: Option<&str>, body: &Data) -> Result<Self, Error> {
        let mut path = match name {
            // The same copies of the shards answer all pages, so the order stays the same.
            Some(name) => format!("/{}/_search?preference=yorozu&", encode(name)),
            None => "/_search?".to_owned(),
        };
        // An incomplete list would look like a complete one.
        path.push_str("allow_partial_search_results=false");
        Message::new(Method::POST, path).with(body).map(Self)
    }

    pub fn count(name: &str, body: &Data) -> Result<Self, Error> {
        let path = format!("/{}/_count", encode(name));
        Message::new(Method::POST, path).with(body).map(Self)
    }

    /// Keeps the state of the indexes for the pages of a list.
    pub fn open_point(name: &str, release: Release) -> Self {
        let path = match release.is_open_search() {
            true => "_search/point_in_time",
            false => "_pit",
        };
        let path = format!("/{}/{path}?keep_alive={KEEP_ALIVE}", encode(name));
        Self(Message::new(Method::POST, path))
    }

    /// Releases the memory of the server.
    pub fn close_point(id: &str, release: Release) -> Result<Self, Error> {
        let id = Data::text(id);
        let (path, body) = match release.is_open_search() {
            true => (
                "/_search/point_in_time",
                json::object([("pit_id", Data::Array(vec![id]))]),
            ),
            false => ("/_pit", json::object([("id", id)])),
        };
        Message::new(Method::DELETE, path).with(&body).map(Self)
    }

    /// Lists the running operations of all nodes.
    pub fn tasks() -> Self {
        Self::get("/_tasks?group_by=none")
    }

    /// Ends an operation of this connection.
    pub fn cancel_task(id: &str) -> Self {
        let path = format!("/_tasks/{}/_cancel", encode(id));
        Self(Message::new(Method::POST, path))
    }
}

/// Describes the point in time for a search.
pub(super) fn point(id: &str) -> Data {
    json::object([
        ("id", Data::text(id)),
        ("keep_alive", Data::text(KEEP_ALIVE)),
    ])
}

/// Writes a name as one part of a path.
pub(super) fn encode(name: &str) -> String {
    // A server between Yorozu and the database could follow the names of folders.
    let is_folder = matches!(name, "." | "..");
    let parts = name.bytes().map(|byte| match byte {
        b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'~' => char::from(byte).into(),
        b'.' if !is_folder => ".".to_owned(),
        byte => format!("%{byte:02X}"),
    });
    parts.collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_name_is_one_part_of_the_path() {
        assert_eq!(encode("orders-2026.12_a~"), "orders-2026.12_a~");
        assert_eq!(encode("a/b %?#&+"), "a%2Fb%20%25%3F%23%26%2B");
        assert_eq!(encode("注文"), "%E6%B3%A8%E6%96%87");
        assert_eq!(encode(".."), "%2E%2E");
        assert_eq!(encode("..."), "...");
    }

    #[test]
    fn a_document_has_a_path_with_its_options() {
        let path = |routing, has_vectors| {
            let request = Read::document("a", "b/c", routing, has_vectors);
            request.message().path.clone()
        };
        assert_eq!(path(None, false), "/a/_doc/b%2Fc");
        assert_eq!(path(Some("d e"), false), "/a/_doc/b%2Fc?routing=d%20e");
        assert_eq!(
            path(Some("d"), true),
            "/a/_doc/b%2Fc?_source_exclude_vectors=false&routing=d"
        );
    }

    #[test]
    fn each_product_has_its_own_point_in_time() {
        let elastic = Release::elasticsearch(8, 19);
        let open = Read::open_point("a/b", elastic);
        assert_eq!(open.message().path, "/a%2Fb/_pit?keep_alive=5m");
        let close = Read::close_point("46To", elastic).unwrap();
        assert_eq!(close.message().method, Method::DELETE);
        assert_eq!(close.message().path, "/_pit");
        assert_eq!(close.message().body.as_deref(), Some(r#"{"id": "46To"}"#));

        let other = Release::open_search(3, 10);
        let open = Read::open_point("a", other);
        let path = "/a/_search/point_in_time?keep_alive=5m";
        assert_eq!(open.message().path, path);
        let close = Read::close_point("o463", other).unwrap();
        assert_eq!(close.message().path, "/_search/point_in_time");
        let body = r#"{"pit_id": ["o463"]}"#;
        assert_eq!(close.message().body.as_deref(), Some(body));
    }
}
