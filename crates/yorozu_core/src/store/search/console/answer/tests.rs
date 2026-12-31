use hyper::{HeaderMap, header::HeaderValue};

use super::{
    super::{
        super::{access::rate, product::Release},
        parse::parse,
    },
    *,
};

fn try_replies(request: &str, status: u16, body: &str, limit: usize) -> Result<Vec<Reply>, Error> {
    let message = parse(request).unwrap().message;
    let release = match message.path.starts_with("/_plugins") {
        true => Release::open_search(3, 10),
        false => Release::elasticsearch(9, 2),
    };
    let access = rate(&message, release);
    let kind = if body.starts_with(['{', '[']) {
        "application/json"
    } else {
        "text/plain"
    };
    let mut headers = HeaderMap::new();
    headers.insert(header::CONTENT_TYPE, HeaderValue::from_static(kind));
    let answer = work::Answer {
        status: StatusCode::from_u16(status).unwrap(),
        headers,
        body: body.as_bytes().to_vec(),
    };
    replies(&message, access, &answer, limit)
}

/// Writes the replies as lines.
fn lines(request: &str, body: &str, limit: usize) -> Vec<String> {
    let replies = try_replies(request, 200, body, limit).unwrap().into_iter();
    let lines = replies.map(|reply| match reply {
        Reply::Documents(documents) => format!("D {}", Data::Array(documents).to_text()),
        Reply::Rows { columns, rows } => {
            let rows = rows.into_iter().map(Data::Array).collect();
            format!("R {} {}", columns.join(","), Data::Array(rows).to_text())
        }
        Reply::Value(value) => format!("V {}", value.to_text()),
        Reply::Message(text) => format!("M {text}"),
        Reply::Truncated => "T".to_owned(),
    });
    lines.collect()
}

fn hits(total: &str, more: &str) -> String {
    format!(
        r#"{{"took": 1234, "timed_out": false, "_shards": {{"total": 1, "failed": 0}},
        "hits": {{"total": {total}, "max_score": 1.0, "hits": [
        {{"_index": "orders", "_id": "1", "_score": 1.0, "_source": {{"n": 1.10}}}},
        {{"_index": "orders", "_id": "2", "_score": 1.0, "_routing": "a", "_source": {{"n": 2}},
        "highlight": {{"a": ["<em>"]}}}}]}}{more}}}"#
    )
}

#[test]
fn a_search_has_documents_and_messages() {
    let total = r#"{"value": 1234567, "relation": "eq"}"#;
    assert_eq!(
        lines("GET /orders/_search", &hits(total, ""), 10),
        [
            r#"D [{"_id": "1", "n": 1.10}, {"_id": "2", "_routing": "a", "n": 2, "highlight": {"a": ["<em>"]}}]"#,
            "M 1,234,567 documents match. The search took 1,234 ms.",
        ]
    );
    // The path is an alias, or it has no index.
    let total = r#"{"value": 10000, "relation": "gte"}"#;
    for request in ["GET /shop/_search", "POST /_search"] {
        assert_eq!(
            lines(request, &hits(total, ""), 1),
            [
                r#"D [{"_index": "orders", "_id": "1", "n": 1.10}]"#,
                "T",
                "M At least 10,000 documents match. The search took 1,234 ms.",
            ]
        );
    }
    let last = |total| lines("GET /_search", &hits(total, ""), 10).pop().unwrap();
    assert_eq!(last("1"), "M 1 document matches. The search took 1,234 ms.");
    assert_eq!(last("null"), "M The search took 1,234 ms.");
}

#[test]
fn an_aggregation_is_a_value() {
    let body = r#"{"took": 1, "timed_out": true, "_shards": {"total": 3, "successful": 2,
        "failed": 1, "failures": [{"shard": 0, "reason": {"type": "a", "reason": "No memory"}}]},
        "hits": {"total": {"value": 0, "relation": "eq"}, "hits": []},
        "aggregations": {"a": {"value": 1.0}}, "suggest": {"b": []}}"#;
    assert_eq!(
        lines("GET /orders/_search", body, 10),
        [
            r#"V {"aggregations": {"a": {"value": 1.0}}}"#,
            r#"V {"suggest": {"b": []}}"#,
            "M 0 documents match. The search took 1 ms.",
            "M 1 of 3 shards failed, so the result is incomplete. The first reason: No memory",
            "M The search reached its time limit, so the result is incomplete.",
        ]
    );
    let body = r#"{"took": 1, "hits": {"total": 0, "hits": []}, "_scroll_id": "x"}"#;
    assert_eq!(
        lines("GET /_search?scroll=1m", body, 10),
        [
            "D []",
            r#"V {"_scroll_id": "x"}"#,
            "M 0 documents match. The search took 1 ms."
        ]
    );
}

#[test]
fn a_list_of_the_server_is_a_table() {
    let body = r#"[{"index": "a", "docs": "1"}, {"index": "b", "size": null, "docs": "2"}]"#;
    assert_eq!(
        lines("GET /_cat/indices", body, 2),
        [r#"R index,docs,size [["a", "1", null], ["b", "2", null]]"#]
    );
    assert_eq!(
        lines("GET /_cat/indices", body, 1),
        [r#"R index,docs,size [["a", "1", null]]"#, "T"]
    );
    assert_eq!(
        lines("GET /_cat/indices", "[]", 1),
        ["M The list has no rows."]
    );
    assert_eq!(
        lines("GET /_cat/health?format=text", "a b\n", 1),
        [r#"V "a b\n""#]
    );
}

#[test]
fn a_statement_has_rows() {
    // The examples of the documentation of Elasticsearch and of OpenSearch.
    let sql = r#"{"columns": [{"name": "author", "type": "text"}, {"name": "n", "type": "long"}],
        "rows": [["Ann", 1], ["Bob", null]], "cursor": "sDXF1"}"#;
    assert_eq!(
        lines("POST /_sql\n{\"query\": \"SELECT 1\"}", sql, 5),
        [
            r#"R author,n [["Ann", 1], ["Bob", null]]"#.to_owned(),
            format!("M {MORE_ROWS}"),
        ]
    );
    let query = r#"{"took": 28, "is_partial": false, "columns": [{"name": "a", "type": "text"},
        {"name": "b", "type": "integer"}], "values": [["x", 1], ["y", 2]]}"#;
    assert_eq!(
        lines("POST /_query\n{\"query\": \"FROM a\"}", query, 5),
        [r#"R a,b [["x", 1], ["y", 2]]"#]
    );
    assert_eq!(
        lines(
            "POST /_query\n{\"query\": \"FROM a\", \"columnar\": true}",
            query,
            1
        ),
        [r#"R a,b [["x", "y"]]"#, "T"]
    );
    let ppl = r#"{"schema": [{"name": "count(*)", "alias": "n", "type": "integer"},
        {"name": "b", "type": "string"}], "datarows": [[1, "x"]], "total": 1, "size": 1,
        "status": 200}"#;
    for request in [
        "POST /_plugins/_ppl\n{\"query\": \"source=a\"}",
        "POST /_plugins/_sql\n{\"query\": \"SELECT 1\"}",
    ] {
        assert_eq!(lines(request, ppl, 5), [r#"R n,b [[1, "x"]]"#]);
    }
    // An answer with another form stays complete.
    let other = r#"{"columns": [{"name": "a"}], "rows": [[1, 2]]}"#;
    assert_eq!(lines("POST /_query", other, 5).len(), 1);
    assert!(lines("POST /_query", other, 5)[0].starts_with("V "));
}

#[test]
fn a_bulk_request_counts_its_operations() {
    let body = r#"{"took": 1, "errors": true, "items": [
        {"index": {"_index": "a", "_id": "1", "status": 201}},
        {"create": {"_index": "a", "_id": "1", "status": 409, "error": {
            "type": "version_conflict_engine_exception", "reason": "[1]: version conflict"}}}]}"#;
    assert_eq!(
        lines("POST /_bulk\n{}", body, 5),
        [
            "M 1 operation succeeded. 1 operation failed. The first reason: [1]: version conflict \
             (version_conflict_engine_exception)"
        ]
    );
    let body = r#"{"took": 1, "errors": false, "items": [{"index": {}}, {"delete": {}}]}"#;
    assert_eq!(
        lines("POST /_bulk\n{}", body, 5),
        ["M 2 operations succeeded."]
    );
}

#[test]
fn other_answers_stay_complete() {
    let body = r#"{"count": 3, "_shards": {"total": 1}}"#;
    assert_eq!(
        lines("GET /a/_count", body, 5),
        [r#"V {"count": 3, "_shards": {"total": 1}}"#]
    );
    assert_eq!(
        lines("GET /_nodes/hot_threads", "::: {a}", 5),
        [r#"V "::: {a}""#]
    );
    assert_eq!(
        lines("HEAD /a", "", 5),
        ["M The server answered with the status 200 OK."]
    );
    let missing = |request| try_replies(request, 404, r#"{"_id": "7", "found": false}"#, 5);
    let status = Reply::Message("The server answered with the status 404 Not Found.".to_owned());
    let replies = missing("GET /a/_doc/7").unwrap();
    assert_eq!((replies.len(), &replies[1]), (2, &status));
    assert_eq!(missing("HEAD /a/_doc/7"), Ok(vec![status]));
}

#[test]
fn a_failure_has_an_explanation() {
    let body = r#"{"error": {"type": "index_not_found_exception", "reason": "no such index [a]"},
        "status": 404}"#;
    let error = try_replies("GET /a/_search", 404, body, 5).unwrap_err();
    assert!(matches!(&error, Error::Server(error) if error.code == "index_not_found_exception"));
    let error = try_replies("HEAD /a", 401, "", 5).unwrap_err();
    assert!(matches!(error, Error::Authentication(_)), "{error:?}");
    let error = try_replies("PUT /a", 502, "<html>", 5).unwrap_err();
    assert!(matches!(error, Error::ConnectionLost(_)), "{error:?}");
}

#[test]
fn a_stopped_change_is_not_complete() {
    // The example of the documentation of OpenSearch, with a cancellation.
    let body = |updated: usize| {
        format!(
            r#"{{"took": 10, "timed_out": false, "total": 50000, "updated": {updated},
            "deleted": 0, "batches": 2, "version_conflicts": 0, "noops": 0,
            "canceled": "by user request", "failures": []}}"#
        )
    };
    let run = |updated| try_replies("POST /a/_update_by_query", 200, &body(updated), 5);
    assert_eq!(
        run(2000).unwrap_err().to_string(),
        "The server stopped the request after 2,000 of 50,000 documents. The server can have \
         performed a part of the changes. Check the data before you run the command again."
    );
    assert_eq!(run(0), Err(Error::Canceled));
}

#[test]
fn a_statement_that_still_runs_shows_its_whole_answer() {
    for (request, body) in [
        (
            "POST /_plugins/_ppl\n{\"query\": \"source=a\"}",
            r#"{"id": "a1", "status": "RUNNING", "schema": [], "datarows": [], "total": 0}"#,
        ),
        (
            "POST /_query\n{\"query\": \"FROM a\"}",
            r#"{"id": "a1", "is_running": true, "columns": [], "values": []}"#,
        ),
    ] {
        assert_eq!(lines(request, body, 10), [format!("V {body}")]);
    }
    let done = r#"{"status": "COMPLETED", "is_running": false, "schema": [{"name": "a"}], "datarows": [[1]]}"#;
    let request = "POST /_plugins/_ppl\n{\"query\": \"source=a\"}";
    assert_eq!(lines(request, done, 10), ["R a [[1]]"]);
}
