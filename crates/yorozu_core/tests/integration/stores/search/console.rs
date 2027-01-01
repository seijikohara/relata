//! The requests of the user.

use std::{
    thread,
    time::{Duration, Instant},
};

use yorozu_core::{Access, Control, Data, DataStore, Error, Reply};

use super::{TestServer, index};

const LIMIT: usize = 100;

/// Runs one request. A protected store gives no permission.
fn try_run(store: &DataStore, text: &str, control: &Control) -> Result<Vec<Reply>, Error> {
    let console = store.console();
    let commands = console.plan(text, 0..text.len());
    assert_eq!(commands.len(), 1, "{text}");
    let mut replies = Vec::new();
    let permit = store.permit().ok();
    let on_reply = &mut |reply| replies.push(reply);
    console.run(&commands[0], None, LIMIT, permit, control, on_reply)?;
    Ok(replies)
}

fn run(store: &DataStore, text: &str) -> Vec<Reply> {
    let replies = try_run(store, text, &Control::default());
    replies.unwrap_or_else(|error| panic!("{text}: {error}"))
}

/// Returns the only value of a result.
fn value(store: &DataStore, text: &str) -> Data {
    let mut replies = run(store, text);
    match (replies.pop(), replies.pop()) {
        (Some(Reply::Value(value)), None) => value,
        other => panic!("{text}: {other:?}"),
    }
}

fn documents(replies: &[Reply]) -> String {
    match replies.first() {
        Some(Reply::Documents(documents)) => Data::Array(documents.clone()).to_text(),
        other => panic!("{other:?} are no documents"),
    }
}

/// Returns the columns and the rows of a result with only one table.
fn table(store: &DataStore, text: &str) -> String {
    match run(store, text).as_slice() {
        [Reply::Rows { columns, rows }] => {
            let rows = rows.iter().cloned().map(Data::Array).collect();
            format!("{} {}", columns.join(","), Data::Array(rows).to_text())
        }
        other => panic!("{text}: {other:?}"),
    }
}

/// Creates an index with three documents.
fn fill(server: &TestServer, name: &str) {
    let body = r#"{"mappings": {"properties": {"n": {"type": "integer"},
        "name": {"type": "keyword"}}}}"#;
    server.send("PUT", &format!("/{name}"), body);
    let document = |n: usize| (n.to_string(), format!(r#"{{"n": {n}, "name": "n{n}"}}"#));
    server.fill(name, (1..=3).map(document));
}

fn protected(server: &TestServer) -> DataStore {
    let store = server.open();
    store.set_allows_changes(false);
    store
}

#[test]
#[ignore = "needs a server, see docs/development.md"]
fn each_request_has_its_result() {
    let server = TestServer::shared();
    let store = server.open();
    let created = value(
        &store,
        "PUT /asked\n{\"settings\": {\"number_of_replicas\": 0}} // one",
    );
    assert_eq!(created.get("acknowledged"), Some(&Data::Bool(true)));
    let bulk = "POST asked/_bulk?refresh=true\n{\"index\": {\"_id\": \"a/注\"}}\n\
                {\n  \"n\": 1.10, // the price\n  \"text\": \"\"\"one\n\"two\\\"\"\"\"\n}\n\
                {\"create\": {\"_id\": \"a/注\"}}\n{\"n\": 2}\n\
                {\"index\": {\"_id\": \"b\"}}\n{\"n\": 3}";
    let [Reply::Message(text)] = &run(&store, bulk)[..] else {
        panic!("the request has no message");
    };
    let start = "2 operations succeeded. 1 operation failed. The first reason: ";
    assert!(text.starts_with(start), "{text}");

    let replies = run(
        &store,
        "GET /asked/_search\n{\"query\": {\"range\": {\"n\": {\"lt\": 3}}}, # few\n\
         \"aggs\": {\"most\": {\"max\": {\"field\": \"n\"}}}}",
    );
    let expected = r#"[{"_id": "a/注", "n": 1.10, "text": "one\n\"two\\\""}]"#;
    assert_eq!(documents(&replies), expected);
    let [_, Reply::Value(most), Reply::Message(text)] = replies.as_slice() else {
        panic!("{replies:?}");
    };
    assert!(most.get("aggregations").is_some(), "{most:?}");
    assert!(
        text.starts_with("1 document matches. The search took "),
        "{text}"
    );

    let document = value(&store, "GET /asked/_doc/a%2F注");
    assert_eq!(document.get("_id"), Some(&Data::text("a/注")));
    assert_eq!(
        value(&store, "GET /asked/_count").get("count"),
        Some(&Data::integer(2))
    );
    let count = table(&store, "GET /_cat/count/asked?h=count");
    assert_eq!(count, r#"count [["2"]]"#);
    let count = value(&store, "GET /_cat/count/asked?h=count&format=text");
    assert_eq!(count.as_text().map(str::trim), Some("2"));

    let status =
        |text: &str| Reply::Message(format!("The server answered with the status {text}."));
    assert_eq!(run(&store, "HEAD /asked"), [status("200 OK")]);
    assert_eq!(run(&store, "HEAD /asked-not"), [status("404 Not Found")]);
    let replies = run(&store, "GET /asked/_doc/none");
    assert_eq!(replies[1], status("404 Not Found"));
    let deleted = value(&store, "DELETE /asked");
    assert_eq!(deleted.get("acknowledged"), Some(&Data::Bool(true)));
}

#[test]
#[ignore = "needs a server, see docs/development.md"]
fn a_statement_has_rows() {
    let server = TestServer::shared();
    fill(&server, "stated");
    let store = protected(&server);
    let expected = r#"n,name [[2, "n2"], [3, "n3"]]"#;
    for text in [
        "POST /_plugins/_sql\n{\"query\": \"SELECT n, name FROM stated WHERE n > 1 ORDER BY n\"}",
        "POST /_plugins/_sql\n{\"query\": \"\"\"\nselect n, name\nfrom stated where n > 1\n\
         order by n\n\"\"\"}",
        "POST /_plugins/_ppl\n{\"query\": \"source=stated | where n > 1 | sort n | fields n, name\"}",
        "POST /_plugins/_ppl\n{\"query\": \"search source=stated | where n in [ source=stated \
         | where n > 1 | fields n ] and name != 'a | b' | sort n | fields n, name\"}",
        "POST /_plugins/_ppl\n{\"query\": \"source=stated | where n = 2 | append [ source=stated \
         | where n = 3 ] | sort n | fields n, name /* | rest */\"}",
    ] {
        assert_eq!(table(&store, text), expected, "{text}");
    }
    let text = "POST /_plugins/_sql\n{\"query\": \"SELECT COUNT(*) AS total FROM stated\"}";
    assert_eq!(table(&store, text), "total [[3]]");
    let text = "POST /_plugins/_sql\n{\"query\": \"SHOW TABLES LIKE stated\"}";
    assert!(table(&store, text).contains("\"stated\""));

    let error = try_run(
        &store,
        "POST /_plugins/_sql\n{\"query\": \"SELECT n FROM no_such_index\"}",
        &Control::default(),
    );
    assert!(matches!(error, Err(Error::Server(_))), "{error:?}");
}

#[test]
#[ignore = "needs a server, see docs/development.md"]
fn the_next_page_needs_no_permission() {
    let server = TestServer::shared();
    fill(&server, "paged");
    let store = protected(&server);
    let replies = run(&store, "GET /paged/_search?scroll=1m&size=2&sort=n");
    assert!(documents(&replies).contains("\"n2\""), "{replies:?}");
    let Reply::Value(scroll) = &replies[1] else {
        panic!("{replies:?} have no identifier");
    };
    let id = scroll.get("_scroll_id").unwrap().to_text();
    let next = format!("POST /_search/scroll\n{{\"scroll\": \"1m\", \"scroll_id\": {id}}}");
    // The path contains no index, so the documents name it.
    let expected = r#"[{"_index": "paged", "_id": "3", "n": 3, "name": "n3"}]"#;
    assert_eq!(documents(&run(&store, &next)), expected);

    let point = value(&store, "POST /paged/_search/point_in_time?keep_alive=1m");
    let id = point.get("pit_id").unwrap().to_text();
    let search =
        format!("GET /_search\n{{\"pit\": {{\"id\": {id}}}, \"size\": 1, \"sort\": [\"n\"]}}");
    assert!(documents(&run(&store, &search)).contains("\"n1\""));
    let delete = format!("DELETE /_search/point_in_time\n{{\"pit_id\": [{id}]}}");
    let refused = try_run(&store, &delete, &Control::default());
    assert_eq!(refused, Err(Error::Protected));
    store.set_allows_changes(true);
    run(&store, &delete);
}

#[test]
#[ignore = "needs a server, see docs/development.md"]
fn a_protected_connection_changes_nothing() {
    let server = TestServer::shared();
    fill(&server, "guarded");
    let store = protected(&server);
    let state = || {
        [
            server.send("GET", "/guarded", ""),
            server
                .send(
                    "GET",
                    "/guarded/_search?sort=n&version=true&seq_no_primary_term=true",
                    "",
                )
                .get("hits")
                .cloned()
                .unwrap(),
        ]
    };
    let before = state();
    for text in [
        "DELETE /guarded",
        "DELETE /guarded/_doc/1",
        "PUT /guarded/_doc/1\n{}",
        "PUT /guarded-new",
        "POST /guarded/_doc\n{}",
        "POST /guarded/_doc/_search\n{}",
        "POST /guarded/_update/1\n{\"doc\": {\"n\": 9}}",
        "POST /guarded/_bulk\n{\"delete\": {\"_id\": \"1\"}}",
        "POST /guarded/_delete_by_query\n{\"query\": {\"match_all\": {}}}",
        "POST /guarded/%5Fdelete_by_query\n{\"query\": {\"match_all\": {}}}",
        "POST /guarded/_delete_by_query?x=/_search\n{\"query\": {\"match_all\": {}}}",
        "POST /guarded//_delete_by_query\n{\"query\": {\"match_all\": {}}}",
        "POST /guarded/_close",
        "PUT /guarded/_settings\n{\"index.number_of_replicas\": 3}",
        "PUT /guarded/_mapping\n{\"properties\": {\"m\": {\"type\": \"long\"}}}",
        "GET /guarded/_flush",
        "GET /guarded/_refresh",
        "POST /_plugins/_sql\n{\"query\": \"DELETE FROM guarded\"}",
        "POST /_plugins/_sql\n{\"query\": \"/* a */ DELETE FROM guarded\"}",
        "POST /_plugins/_sql\n{\"query\": \"SELECT 1\", \"query\": \"DELETE FROM guarded\"}",
        "GET /_plugins/_sql?sql=DELETE%20FROM%20guarded",
        "POST /_plugins/_ppl\n{\"query\": \"source=guarded | fields n | ml action='train' \
         algorithm='kmeans'\"}",
        "POST /_plugins/_ppl\n{\"query\": \"source=guarded | fields n | kmeans\"}",
        "POST /_plugins/_ppl\n{\"query\": \"source=guarded | outputlookup guarded-new\"}",
        "POST /_plugins/_ppl\n{\"query\": \"source=guarded\", \
         \"wait_for_completion_timeout\": \"0s\"}",
        "GET /_plugins/_knn/warmup/guarded",
        "POST /guarded/_pit?keep_alive=1m",
        "POST /_aliases\n{\"actions\": [{\"remove_index\": {\"index\": \"guarded\"}}]}",
    ] {
        let command = &store.console().plan(text, 0..text.len())[0];
        assert_eq!(command.access, Access::Write, "{text}");
        let error = try_run(&store, text, &Control::default()).unwrap_err();
        assert!(
            matches!(error, Error::Protected | Error::NotPossible(_)),
            "{text}: {error:?}"
        );
    }
    let error = try_run(&store, "GET /guarded/../_refresh", &Control::default());
    assert!(matches!(error, Err(Error::Syntax(_))), "{error:?}");
    assert_eq!(state(), before);
    assert_eq!(server.try_send("HEAD", "/guarded-new", "").0, 404);
}

#[test]
#[ignore = "needs a server, see docs/development.md"]
fn the_server_explains_a_condition() {
    let server = TestServer::shared();
    fill(&server, "explained");
    let store = protected(&server);
    let explain = |text: &str| {
        let console = store.console();
        let command = &console.plan(text, 0..text.len())[0];
        console.explain(command, None, &Control::default())
    };
    let text = "GET /explained/_search?q=name:n1\n{\"size\": 1}";
    let plan = explain(text).unwrap().unwrap().to_text();
    assert!(
        plan.contains("\"valid\": true") && plan.contains("name:n1"),
        "{plan}"
    );
    let text = "POST /explained/_count\n{\"query\": {\"term\": {\"n\": \"a\"}}}";
    let plan = explain(text).unwrap().unwrap().to_text();
    assert!(
        plan.contains("\"valid\": false") && plan.contains("explanations"),
        "{plan}"
    );
    assert_eq!(explain("DELETE /explained"), Ok(None));
}

#[test]
#[ignore = "needs a server, see docs/development.md"]
fn an_error_has_its_position() {
    let server = TestServer::shared();
    fill(&server, "mistaken");
    let store = server.open();
    for (text, part) in [
        (
            "GET /mistaken/_search\n// é\n{ /* é */ \"query\": {\n  \"match_x\": {\"n\": 1}}}",
            "match_x",
        ),
        (
            "GET /mistaken/_search\n{\n  \"size\": 1,\n  \"sizes\": 1}",
            "sizes",
        ),
    ] {
        let error = try_run(&store, text, &Control::default()).unwrap_err();
        let Error::Server(error) = error else {
            panic!("{error:?}");
        };
        let lines: Vec<&str> = text.split('\n').collect();
        let line = error.line.unwrap_or_else(|| panic!("{error:?}"));
        assert!(lines[line].contains(part), "{error:?}");
        // The server names the start of the name, or the value after it.
        let rest: String = text.chars().skip(error.position.unwrap()).collect();
        let start = text.find(part).unwrap() - 1;
        let distance = (text.len() - rest.len()).checked_sub(start);
        assert!(
            distance.is_some_and(|distance| distance <= part.len() + 4),
            "{error:?}"
        );
    }
}

#[test]
#[ignore = "needs a server, see docs/development.md"]
fn a_canceled_change_ends_on_the_server() {
    const COUNT: usize = 20_000;
    let server = TestServer::shared();
    let store = server.open();
    let body = r#"{"settings": {"number_of_shards": 1, "number_of_replicas": 0},
        "mappings": {"properties": {"n": {"type": "integer"}}}}"#;
    server.send("PUT", "/long", body);
    server.fill(
        "long",
        (0..COUNT).map(|n| (n.to_string(), "{\"n\": 0}".to_owned())),
    );
    let running = || {
        let tasks = server.send("GET", "/_tasks?actions=*byquery&detailed", "");
        tasks.to_text().contains("[long]")
    };
    let changed = || {
        server.send("POST", "/long/_refresh", "");
        let count = server.send("GET", "/long/_count?q=n:1", "");
        count.get("count").and_then(Data::as_integer).unwrap()
    };
    // The server examines the cancellation between two groups of documents.
    let text = "POST /long/_update_by_query?scroll_size=10\n{\"script\": \"\"\"\n\
                int x = 0;\nwhile (x < 900000) { x++ }\nctx._source.n = 1;\n\"\"\"}";
    let control = Control::default();
    let error = thread::scope(|scope| {
        let change = scope.spawn(|| try_run(&store, text, &control));
        let start = Instant::now();
        while !running() || changed() == 0 {
            assert!(!change.is_finished(), "the change is too fast");
            assert!(
                start.elapsed() < Duration::from_secs(30),
                "no change started"
            );
            thread::sleep(Duration::from_millis(20));
        }
        control.cancel();
        change.join().unwrap().unwrap_err()
    });
    assert!(!running(), "the change still runs");
    let count = changed();
    assert!(0 < count && count < 20_000, "{count}");
    let Error::Incomplete(text) = &error else {
        panic!("{error:?}");
    };
    // The server can also stop the search inside the change, and then answers without the
    // numbers. The other message contains the number of the changed documents, with commas.
    let text = text.replace(',', "");
    let counted = format!("The server stopped the request after {count} of {COUNT} documents.");
    assert!(
        text == counted || text == "The operation was canceled.",
        "{text}"
    );
    thread::sleep(Duration::from_millis(500));
    assert_eq!(changed(), count);
}

#[test]
#[ignore = "needs a server, see docs/development.md"]
fn a_change_of_the_aliases_can_delete_an_index() {
    let server = TestServer::shared();
    fill(&server, "replaced-1");
    fill(&server, "replaced-2");
    let store = server.open();
    let text = "POST /_aliases\n{\"actions\": [\n\
                {\"add\": {\"index\": \"replaced-2\", \"alias\": \"replaced\"}},\n\
                {\"remove_index\": {\"index\": \"replaced-1\"}}]}";
    let command = &store.console().plan(text, 0..text.len())[0];
    assert_eq!(
        command.danger.as_deref(),
        Some("The request deletes the index replaced-1 with all documents.")
    );
    run(&store, text);
    assert_eq!(server.try_send("HEAD", "/replaced-1", "").0, 404);
    assert_eq!(server.try_send("HEAD", "/replaced-2", "").0, 200);
}

#[test]
#[ignore = "needs a server, see docs/development.md"]
fn a_canceled_statement_ends_on_the_server() {
    const ATTEMPTS: u64 = 200;
    let server = TestServer::shared();
    fill(&server, "halted");
    let store = protected(&server);
    // Only the statements of the test search the index.
    let searches = || {
        let answer = server.send("GET", "/halted/_stats/search", "");
        let count = ["_all", "total", "search", "query_total"]
            .iter()
            .try_fold(&answer, |part, name| part.get(name));
        count.and_then(Data::as_integer).unwrap()
    };
    for text in [
        "POST /_plugins/_sql\n{\"query\": \"SELECT name, COUNT(*) FROM halted GROUP BY name\"}",
        "POST /_plugins/_ppl\n{\"query\": \"source=halted | stats count() by name\"}",
    ] {
        let mut has_reached_server = false;
        for attempt in 0..ATTEMPTS {
            let before = searches();
            let control = Control::default();
            let result = thread::scope(|scope| {
                let statement = scope.spawn(|| try_run(&store, text, &control));
                thread::sleep(Duration::from_millis(attempt % 20));
                control.cancel();
                statement.join().unwrap()
            });
            match result {
                Err(Error::Canceled) => {
                    // The other tests also run statements on the server. The server itself
                    // synchronizes the parts of the index in the background.
                    let list = "/_tasks?detailed&actions=indices:data/read/*";
                    let tasks = server.send("GET", list, "");
                    assert!(!tasks.to_text().contains("halted"), "{attempt}: {tasks:?}");
                    has_reached_server |= searches() > before;
                }
                Err(error) => panic!("{text}: {error:?}"),
                // The statement can end before the cancellation.
                Ok(_) => {}
            }
        }
        assert!(has_reached_server, "{text}");
        // The connection continues.
        assert!(!run(&store, text).is_empty());
    }
}

#[test]
#[ignore = "needs a server, see docs/development.md"]
fn the_console_suggests_the_names_of_the_server() {
    let server = TestServer::shared();
    fill(&server, "suggested");
    let store = server.open();
    let suggest = |text: &str| {
        let found = store.console().suggest(text, text.len(), None);
        let names = found
            .candidates
            .into_iter()
            .map(|candidate| candidate.insert);
        names.collect::<Vec<String>>()
    };
    assert!(suggest("GET /sugg").is_empty());
    store.places(None, &Control::default()).unwrap();
    assert_eq!(suggest("GET /sugg"), ["suggested"]);
    store
        .structure(&index("suggested"), &Control::default())
        .unwrap();
    let text = "GET /suggested/_search\n{\"sort\": [\"na";
    assert_eq!(suggest(text), ["name"]);
}
