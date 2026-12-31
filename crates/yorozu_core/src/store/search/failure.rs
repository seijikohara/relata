//! Explains the errors of the server.

use hyper::StatusCode;

use super::json;
use crate::{Access, Data, Error, ServerError};

/// The code for a document that another user changed, or for an identifier that exists.
const VERSION_CONFLICT: &str = "version_conflict_engine_exception";
/// The code for a point in time that ended.
const MISSING_POINT: &str = "search_context_missing_exception";
const CLOSED_INDEX: &str = "index_closed_exception";
/// The code for an operation that the server stopped after a cancellation.
const CANCELED: &str = "task_cancelled_exception";

/// Returns whether an answer contains an error.
pub(super) fn has_error(answer: &Data) -> bool {
    matches!(answer.get("error"), Some(Data::Object(_) | Data::Text(_)))
}

pub(super) fn is_conflict(error: &Error) -> bool {
    has_code(error, VERSION_CONFLICT)
}

pub(super) fn is_missing_point(error: &Error) -> bool {
    has_code(error, MISSING_POINT)
}

fn has_code(error: &Error, code: &str) -> bool {
    matches!(error, Error::Server(error) if error.code == code)
}

/// Creates the error for an answer with the status of a failure.
pub(super) fn explain(status: StatusCode, body: &[u8], access: Access) -> Error {
    let answer = json::read(body).unwrap_or(Data::Null);
    let error = match answer.get("error") {
        Some(Data::Text(text)) => Some(ServerError {
            code: status.as_u16().to_string(),
            message: text.clone(),
            ..ServerError::default()
        }),
        Some(error @ Data::Object(_)) => Some(read(error)),
        _ => None,
    };
    match error {
        _ if status == StatusCode::UNAUTHORIZED => {
            let text = "The server needs a user name with a password, or an API key.";
            Error::Authentication(error.map_or(text.to_owned(), |error| error.message))
        }
        // The server can stop a change such as `_update_by_query` after a part of the documents.
        Some(_) if access == Access::Write && answer.get("error").is_some_and(is_canceled) => {
            Error::Incomplete(Error::Canceled.to_string())
        }
        Some(error) => Error::Server(error),
        // A server between Yorozu and the database can stop to wait for the answer.
        None if access == Access::Write && status.is_server_error() => {
            Error::ConnectionLost(format!("The server answered with the status {status}."))
        }
        None => Error::NotPossible(format!(
            "The server did not accept the request. Its status is {status}."
        )),
    }
}

/// Returns whether a cancellation caused an error. A shard of the search inside a change can
/// have the code.
fn is_canceled(error: &Data) -> bool {
    let shards = json::list_at(error, &["failed_shards"]).iter();
    let mut causes = shards.filter_map(|shard| shard.get("reason"));
    json::text_at(error, &["type"]) == Some(CANCELED)
        || causes.any(is_canceled)
        || error.get("caused_by").is_some_and(is_canceled)
}

/// Reads the error of a search. Every shard has its own explanation, and the first text says
/// only that all shards failed.
fn read(error: &Data) -> ServerError {
    let shards = json::list_at(error, &["failed_shards"]);
    let shard = shards.first().and_then(|shard| shard.get("reason"));
    let cause = shard.filter(|reason| matches!(reason, Data::Object(_)));
    let error = cause.unwrap_or(error);
    let text = |name| json::text_at(error, &[name]).unwrap_or_default().to_owned();
    let (code, mut message) = (text("type"), text("reason"));
    if code == CLOSED_INDEX {
        let index = text("index");
        return ServerError {
            detail: Some(format!("Run POST /{index}/_open to read its documents.")),
            message: format!("The index {index} is closed."),
            code,
            ..ServerError::default()
        };
    }
    if message.is_empty() {
        message = "The server gave no explanation.".to_owned();
    }
    let mut details: Vec<&str> = Vec::new();
    let mut next = error.get("caused_by");
    while let Some(cause) = next {
        let reason = json::text_at(cause, &["reason"]).unwrap_or_default();
        let is_known = |text: &str| text.contains(reason);
        if !is_known(&message) && !details.iter().any(|text| is_known(text)) {
            details.push(reason);
        }
        next = cause.get("caused_by");
    }
    ServerError {
        code,
        message,
        detail: (!details.is_empty()).then(|| details.join("\n")),
        ..ServerError::default()
    }
}

/// Returns the line and the column of the body that an answer names. Both start at 1. The
/// innermost cause has the most exact position.
pub(super) fn location(body: &[u8]) -> Option<(usize, usize)> {
    let answer = json::read(body).ok()?;
    let error = answer.get("error")?;
    let mut found = None;
    let root = json::list_at(error, &["root_cause"]).first();
    for first in [root, Some(error)] {
        let mut next = first;
        while let Some(cause) = next {
            found = location_of(cause).or(found);
            next = cause.get("caused_by");
        }
    }
    found
}

/// Reads the position in the fields of a cause, or at the start of a text such as
/// `[1:12] [bool] failed`. Another number between brackets can be a value of the user.
fn location_of(cause: &Data) -> Option<(usize, usize)> {
    let number = |name| usize::try_from(cause.get(name)?.as_integer()?).ok();
    if let (Some(line), Some(column)) = (number("line"), number("col")) {
        return Some((line, column));
    }
    let reason = json::text_at(cause, &["reason"])?;
    let (position, _) = reason.trim_start().strip_prefix('[')?.split_once(']')?;
    let (line, column) = position.split_once(':')?;
    Some((line.parse().ok()?, column.parse().ok()?))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn server(status: u16, body: &str) -> ServerError {
        let status = StatusCode::from_u16(status).unwrap();
        match explain(status, body.as_bytes(), Access::Read) {
            Error::Server(error) => error,
            other => panic!("{other:?} is not from the server"),
        }
    }

    #[test]
    fn the_first_shard_explains_a_search() {
        let body = r#"{"error": {"root_cause": [{"type": "query_shard_exception",
            "reason": "Failed to parse query [a:(]", "index": "orders"}],
            "type": "search_phase_execution_exception", "reason": "all shards failed",
            "phase": "query", "grouped": true, "failed_shards": [{"shard": 0, "index": "orders",
            "node": "n", "reason": {"type": "query_shard_exception",
            "reason": "Failed to parse query [a:(]", "caused_by": {"type": "parse_exception",
            "reason": "Cannot parse 'a:('", "caused_by": {"type": "parse_exception",
            "reason": "Cannot parse 'a:('"}}}}]}, "status": 400}"#;
        let error = server(400, body);
        assert_eq!(error.code, "query_shard_exception");
        assert_eq!(error.message, "Failed to parse query [a:(]");
        assert_eq!(error.detail.as_deref(), Some("Cannot parse 'a:('"));
    }

    #[test]
    fn a_conflict_has_its_code() {
        // The example of the documentation of Elasticsearch.
        let body = r#"{"error": {"root_cause": [{"type": "version_conflict_engine_exception",
            "reason": "[1]: version conflict, required seqNo [0], primary term [1]"}],
            "type": "version_conflict_engine_exception",
            "reason": "[1]: version conflict, required seqNo [0], primary term [1]"},
            "status": 409}"#;
        let error = Error::Server(server(409, body));
        assert!(is_conflict(&error));
        assert!(!is_missing_point(&error));
        assert_eq!(
            error.to_string(),
            "[1]: version conflict, required seqNo [0], primary term [1] \
             (version_conflict_engine_exception)"
        );
    }

    #[test]
    fn a_closed_index_has_an_instruction() {
        let body = r#"{"error": {"type": "index_closed_exception", "reason": "closed",
            "index_uuid": "x", "index": "old"}, "status": 400}"#;
        assert_eq!(
            Error::Server(server(400, body)).to_string(),
            "The index old is closed. (index_closed_exception)\n\
             Run POST /old/_open to read its documents."
        );
    }

    #[test]
    fn other_answers_have_an_explanation() {
        let body = r#"{"error": "Incorrect HTTP method for uri [/a] and method [PUT]",
            "status": 405}"#;
        let error = server(405, body);
        assert_eq!(error.code, "405");
        let explain = |status, body: &str, access| {
            explain(
                StatusCode::from_u16(status).unwrap(),
                body.as_bytes(),
                access,
            )
        };
        let error = explain(401, "Unauthorized", Access::Read);
        assert!(matches!(error, Error::Authentication(_)), "{error:?}");
        let error = explain(502, "<html>", Access::Read);
        assert!(matches!(error, Error::NotPossible(_)), "{error:?}");
        let error = explain(502, "<html>", Access::Write);
        assert!(matches!(error, Error::ConnectionLost(_)), "{error:?}");
        let error = explain(413, "", Access::Write);
        assert!(error.to_string().contains("413"), "{error}");
    }

    #[test]
    fn the_innermost_cause_has_the_position() {
        let body = r#"{"error": {"root_cause": [{"type": "x_content_parse_exception",
            "reason": "[1:12] [bool] failed to parse field [must]"}],
            "type": "x_content_parse_exception",
            "reason": "[1:12] [bool] failed to parse field [must]",
            "caused_by": {"type": "named_object_not_found_exception",
            "reason": "[1:30] unknown field [match_x]"}}, "status": 400}"#;
        assert_eq!(location(body.as_bytes()), Some((1, 30)));
        let body = r#"{"error": {"root_cause": [{"type": "parsing_exception",
            "reason": "unknown query [foo]", "line": 2, "col": 19}],
            "type": "parsing_exception", "reason": "unknown query [foo]", "line": 2, "col": 19},
            "status": 400}"#;
        assert_eq!(location(body.as_bytes()), Some((2, 19)));
        // A value in the text is no position.
        let body = r#"{"error": {"type": "mapper_parsing_exception",
            "reason": "failed to parse date field [10:30]", "caused_by": {
            "type": "x_content_parse_exception", "reason": " [2:7] unknown field [3:4]"}}}"#;
        assert_eq!(location(body.as_bytes()), Some((2, 7)));
        let body = r#"{"error": {"type": "mapper_parsing_exception",
            "reason": "failed to parse date field [10:30]"}}"#;
        assert_eq!(location(body.as_bytes()), None);
        for body in [CONFLICT, "<html>", "{}", r#"{"error": "[a:b]"}"#] {
            assert_eq!(location(body.as_bytes()), None, "{body}");
        }
    }

    const CONFLICT: &str = r#"{"error": {"type": "version_conflict_engine_exception",
        "reason": "[1]: version conflict, required seqNo [0], primary term [1]"}}"#;
}
