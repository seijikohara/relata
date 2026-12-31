//! The JSON of the answers.

use yorozu_core::Data;

/// The time in milliseconds that every answer names. A fixed value keeps the pictures equal.
pub const TOOK: i64 = 4;

/// A status of HTTP with JSON.
pub struct Answer {
    pub status: u16,
    pub body: Data,
}

impl Answer {
    pub fn ok(body: Data) -> Self {
        Self { status: 200, body }
    }

    /// Creates the answer for a failure. `more` contains more fields of the cause.
    pub fn error(status: u16, kind: &str, reason: &str, more: &[(&str, Data)]) -> Self {
        let mut cause = vec![
            ("type".to_owned(), Data::text(kind)),
            ("reason".to_owned(), Data::text(reason)),
        ];
        let more = more.iter();
        cause.extend(more.map(|(name, value)| ((*name).to_owned(), value.clone())));
        let mut error = vec![(
            "root_cause".to_owned(),
            Data::Array(vec![Data::Object(cause.clone())]),
        )];
        error.extend(cause);
        let body = object([
            ("error", Data::Object(error)),
            ("status", Data::integer(status)),
        ]);
        Self { status, body }
    }

    /// Creates the answer for a condition that the index cannot use.
    pub fn failed_search(index: &str, reason: &str, cause: &str) -> Self {
        let kind = "query_shard_exception";
        let shard = object([
            ("type", Data::text(kind)),
            ("reason", Data::text(reason)),
            ("index", Data::text(index)),
            (
                "caused_by",
                object([
                    ("type", Data::text("parse_exception")),
                    ("reason", Data::text(cause)),
                ]),
            ),
        ]);
        let failure = object([
            ("shard", Data::integer(0)),
            ("index", Data::text(index)),
            ("reason", shard.clone()),
        ]);
        let error = object([
            ("root_cause", Data::Array(vec![shard])),
            ("type", Data::text("search_phase_execution_exception")),
            ("reason", Data::text("all shards failed")),
            ("phase", Data::text("query")),
            ("grouped", Data::Bool(true)),
            ("failed_shards", Data::Array(vec![failure])),
        ]);
        let body = object([("error", error), ("status", Data::integer(400))]);
        Self { status: 400, body }
    }

    pub fn missing_index(name: &str) -> Self {
        let more = [("index", Data::text(name))];
        let reason = format!("no such index [{name}]");
        Self::error(404, "index_not_found_exception", &reason, &more)
    }

    pub fn acknowledged() -> Self {
        Self::ok(object([("acknowledged", Data::Bool(true))]))
    }
}

/// Creates an object from names and values.
pub fn object<const N: usize>(fields: [(&str, Data); N]) -> Data {
    Data::Object(fields.map(|(name, value)| (name.to_owned(), value)).into())
}

pub fn number(value: usize) -> Data {
    Data::Number(value.to_string())
}

/// Reads JSON of the example itself.
pub fn json(text: &str) -> Data {
    Data::parse(text).expect("the example contains valid JSON")
}

/// Describes the parts of an index that answered.
pub fn shards() -> Data {
    json(r#"{"total": 1, "successful": 1, "skipped": 0, "failed": 0}"#)
}
