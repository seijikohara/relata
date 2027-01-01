//! Reads documents.

use std::{
    collections::HashSet,
    thread,
    time::{Duration, Instant},
};

use yorozu_core::{Control, Data, Direction, DocumentQuery, Error, Mark, Place, PlaceKind};

use super::{TestServer, all, find, ids, index, read};

#[test]
#[ignore = "needs a server, see docs/development.md"]
fn a_list_continues_after_ten_thousand_documents() {
    const COUNT: usize = 10_050;
    let server = TestServer::shared();
    let store = server.open();
    let mapping = r#"{"settings": {"number_of_shards": 3}, "mappings": {"properties":
        {"n": {"type": "integer"}, "group": {"type": "keyword"}}}}"#;
    server.send("PUT", "/many", mapping);
    let content = |n: usize| {
        (
            n.to_string(),
            format!(r#"{{"n": {n}, "group": "g{}"}}"#, n % 3),
        )
    };
    server.fill("many", (0..COUNT).map(content));
    let documents = store.documents().unwrap();
    let control = Control::default();
    for sort in [
        Vec::new(),
        vec![("n".to_owned(), Direction::Descending)],
        vec![("group".to_owned(), Direction::Ascending)],
    ] {
        let query = DocumentQuery {
            sort,
            page_size: 3_000,
            ..all()
        };
        let mut found = Vec::new();
        let mut next: Option<Mark> = None;
        loop {
            let page = documents.page(&index("many"), &query, next.as_ref(), &control);
            let page = page.unwrap();
            found.extend(page.documents);
            next = page.next;
            if next.is_none() {
                break;
            }
        }
        let unique: HashSet<&str> = ids(&found).into_iter().collect();
        assert_eq!((found.len(), unique.len()), (COUNT, COUNT), "{query:?}");
        if query.sort.first().is_some_and(|(name, _)| name == "n") {
            assert_eq!(ids(&found)[..2], ["10049", "10048"]);
        }
    }
    // The last page released the memory of the server.
    let query = DocumentQuery {
        filter: "n:<5".to_owned(),
        ..all()
    };
    assert_eq!(read(&store, &index("many"), &query).len(), 5);
    let count = |filter: &str| documents.count(&index("many"), filter, &control);
    assert_eq!(count(""), Ok(10_050));
    assert_eq!(count("group:g1 AND n:[0 TO 5]"), Ok(2));
    assert_eq!(count(r#"{"range": {"n": {"gte": 10000}}}"#), Ok(50));
}

#[test]
#[ignore = "needs a server, see docs/development.md"]
fn a_list_can_expire() {
    let server = TestServer::shared();
    let store = server.open();
    server.send("PUT", "/expiring", "{}");
    server.fill("expiring", (0..5).map(|n| (n.to_string(), "{}".to_owned())));
    let documents = store.documents().unwrap();
    let query = DocumentQuery {
        page_size: 2,
        ..all()
    };
    let control = Control::default();
    let page = documents
        .page(&index("expiring"), &query, None, &control)
        .unwrap();
    let next = page.next.unwrap();
    let mark = Data::parse(&next.0).unwrap();
    let id = mark.get("pit").unwrap().to_text();
    let body = format!("{{\"pit_id\": [{id}]}}");
    server.send("DELETE", "/_search/point_in_time", &body);
    let page = documents.page(&index("expiring"), &query, Some(&next), &control);
    let error = page.unwrap_err();
    assert!(error.to_string().contains("from its start"), "{error}");
}

#[test]
#[ignore = "needs a server, see docs/development.md"]
fn the_order_accepts_missing_values() {
    let server = TestServer::shared();
    let store = server.open();
    server.send(
        "PUT",
        "/ordered",
        r#"{"mappings": {"properties": {"total": {"type": "double"}, "title": {"type": "text",
            "fields": {"raw": {"type": "keyword"}}}, "note": {"type": "text"},
            "items": {"type": "nested", "properties": {"price": {"type": "integer"}}}}}}"#,
    );
    let documents = [
        (
            "a",
            r#"{"total": 2.5, "title": "Blue pen", "items": [{"price": 9}]}"#,
        ),
        (
            "b",
            r#"{"title": "blue hat", "items": [{"price": 1}, {"price": 20}]}"#,
        ),
        ("c", r#"{"total": 1, "note": "x"}"#),
        ("d", r#"{"total": null, "title": "An ink"}"#),
    ];
    server.fill(
        "ordered",
        documents.map(|(id, text)| (id.to_owned(), text.to_owned())),
    );
    let documents = store.documents().unwrap();
    // Each page has one document, so every value also starts a page.
    let list = |name: &str, direction| {
        let query = DocumentQuery {
            sort: vec![(name.to_owned(), direction)],
            page_size: 1,
            ..all()
        };
        let mut found = Vec::new();
        let mut next: Option<Mark> = None;
        loop {
            let control = Control::default();
            let page = documents.page(&index("ordered"), &query, next.as_ref(), &control);
            let page = page.map_err(|error| error.to_string())?;
            found.extend(ids(&page.documents).into_iter().map(str::to_owned));
            next = page.next;
            if next.is_none() {
                return Ok::<_, String>(found);
            }
        }
    };
    assert_eq!(
        list("total", Direction::Ascending).unwrap(),
        ["c", "a", "b", "d"]
    );
    assert_eq!(
        list("total", Direction::Descending).unwrap(),
        ["a", "c", "b", "d"]
    );
    assert_eq!(
        list("title", Direction::Ascending).unwrap(),
        ["d", "a", "b", "c"]
    );
    assert_eq!(
        list("items.price", Direction::Ascending).unwrap()[..2],
        ["b", "a"]
    );
    assert_eq!(list("unknown", Direction::Ascending).unwrap().len(), 4);
    assert_eq!(list("_index", Direction::Ascending).unwrap().len(), 4);
    let error = list("note", Direction::Ascending).unwrap_err();
    assert!(
        error.contains("cannot order the documents by note"),
        "{error}"
    );
}

#[test]
#[ignore = "needs a server, see docs/development.md"]
fn a_wrong_condition_has_the_explanation_of_the_server() {
    let server = TestServer::shared();
    let store = server.open();
    server.send("PUT", "/conditions", "{}");
    let documents = store.documents().unwrap();
    let count = |filter: &str| {
        let control = Control::default();
        documents
            .count(&index("conditions"), filter, &control)
            .unwrap_err()
    };
    let error = count("a:b AND AND");
    let Error::Server(problem) = &error else {
        panic!("{error:?}");
    };
    assert!(problem.message.contains("a:b AND AND"), "{error}");
    assert_eq!(problem.code, "query_shard_exception", "{error}");
    assert!(problem.detail.is_some(), "{error}");
    let error = count(r#"{"unknown": {}}"#);
    assert!(
        error.to_string().contains("unknown query [unknown]"),
        "{error}"
    );
    assert!(matches!(count("a:("), Error::Syntax(_)));

    server.send("PUT", "/closed", "{}");
    server.send("POST", "/closed/_close", "");
    let page = documents.page(&index("closed"), &all(), None, &Control::default());
    let error = page.unwrap_err().to_string();
    assert!(
        error.contains("closed") && error.contains("/closed/_open"),
        "{error}"
    );
}

#[test]
#[ignore = "needs a server, see docs/development.md"]
fn an_alias_and_a_data_stream_name_the_index_of_a_document() {
    let server = TestServer::shared();
    let store = server.open();
    for name in ["shop-1", "shop-2"] {
        server.send("PUT", &format!("/{name}"), "{}");
        server.fill(name, [("x".to_owned(), format!(r#"{{"from": "{name}"}}"#))]);
    }
    server.fill(
        "shop-2",
        [("y".to_owned(), r#"{"from": "hidden"}"#.to_owned())],
    );
    server.send(
        "POST",
        "/_aliases",
        r#"{"actions": [{"add": {"index": "shop-1", "alias": "shop"}},
            {"add": {"index": "shop-2", "alias": "shop",
                "filter": {"match": {"from": "shop"}}}}]}"#,
    );
    let shop = Place::new(PlaceKind::Alias, ["shop"]);
    let mut found: Vec<String> = read(&store, &shop, &all())
        .iter()
        .map(|document| document.id.to_text())
        .collect();
    found.sort_unstable();
    // The condition of the alias hides a document.
    let expected = [
        r#"{"_index": "shop-1", "_id": "x"}"#,
        r#"{"_index": "shop-2", "_id": "x"}"#,
    ];
    assert_eq!(found, expected);
    let documents = store.documents().unwrap();
    assert_eq!(documents.count(&shop, "", &Control::default()), Ok(2));

    let template = r#"{"index_patterns": ["events*"], "data_stream": {}}"#;
    server.send("PUT", "/_index_template/events", template);
    server.send("PUT", "/_data_stream/events", "");
    let content = r#"{"@timestamp": "2026-12-31T00:00:00Z", "n": 1}"#;
    server.send("PUT", "/events/_create/1?refresh=true", content);
    let events = Place::new(PlaceKind::DataStream, ["events"]);
    let found = read(&store, &events, &all());
    let index = found[0]
        .value
        .get("_index")
        .and_then(Data::as_text)
        .unwrap();
    assert!(index.starts_with(".ds-events-"), "{index}");
}

#[test]
#[ignore = "needs a server, see docs/development.md"]
fn a_document_keeps_its_values() {
    let server = TestServer::shared();
    let store = server.open();
    let mapping = r#"{"mappings": {"dynamic": false}}"#;
    server.send("PUT", "/values", mapping);
    let content = r#"{"z": 12345678901234567890.1234567890, "a": 1.0, "text": "日本語 \u0007 \"",
        "list": [null, true, {"x": [], "y": {}}], "big": 123456789012345678901234567890}"#;
    server.send("PUT", "/values/_doc/1?refresh=true", content);
    let document = find(&store, &index("values"), "1").unwrap();
    let mut expected = Data::parse(content).unwrap();
    if let Data::Object(fields) = &mut expected {
        fields.insert(0, ("_id".to_owned(), Data::text("1")));
    }
    assert_eq!(document.value, expected);
}

#[test]
#[ignore = "needs a server, see docs/development.md"]
fn a_canceled_search_ends_on_the_server() {
    let server = TestServer::shared();
    let store = server.open();
    let settings = r#"{"settings": {"number_of_shards": 1}}"#;
    server.send("PUT", "/slow", settings);
    server.fill(
        "slow",
        (0..50_000).map(|n| (n.to_string(), "{}".to_owned())),
    );
    let running = || {
        let tasks = server
            .send("GET", "/_tasks?actions=*search*&detailed", "")
            .to_text();
        tasks.contains("i < 200000")
    };
    // Each step needs the result of the step before it, so the compiler of the server cannot
    // remove the loop.
    let filter = r#"{"script": {"script": "int x = 1; for (int i = 0; i < 200000; i++) { x = (x ^ i) * 16777619 } return x == 0"}}"#;
    let control = Control::default();
    let start = Instant::now();
    let error = thread::scope(|scope| {
        let documents = store.documents().unwrap();
        let place = index("slow");
        let control = &control;
        let count = scope.spawn(move || documents.count(&place, filter, control));
        while !running() {
            assert!(
                !count.is_finished(),
                "the search ended before the cancellation: {:?}",
                count.join()
            );
            assert!(
                start.elapsed() < Duration::from_secs(10),
                "no search started"
            );
            thread::sleep(Duration::from_millis(20));
        }
        control.cancel();
        count.join().unwrap().unwrap_err()
    });
    assert_eq!(error, Error::Canceled);
    assert!(!running(), "the search still runs");
}
