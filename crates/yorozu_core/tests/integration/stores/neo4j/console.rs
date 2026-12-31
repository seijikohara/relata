//! The statements of the user.

use std::{
    thread,
    time::{Duration, Instant},
};

use yorozu_core::{Access, Control, Data, DataStore, Error, Reply};

use super::{TestServer, rows, rows_of, run, run_with, running, try_run, value};

/// Runs for minutes, and returns one row.
const LONG_READ: &str = "UNWIND range(1, 100000000000) AS x RETURN count(x) AS count";
const SOON: Duration = Duration::from_millis(1500);
/// A canceled statement ends much earlier than the limit for the cancellation.
const FAST: Duration = Duration::from_secs(8);

fn message(replies: &[Reply]) -> Vec<&str> {
    let messages = replies.iter().filter_map(|reply| match reply {
        Reply::Message(text) => Some(text.as_str()),
        _ => None,
    });
    messages.collect()
}

fn protected(server: &TestServer) -> DataStore {
    let store = server.open();
    store.set_allows_changes(false);
    store
}

#[test]
#[ignore = "needs a server, see docs/development.md"]
fn a_statement_has_rows_and_messages() {
    let server = TestServer::shared();
    let store = server.open();
    let replies = run(
        &store,
        "CREATE (:Told {n: 1})-[:TOLD {k: date('2026-12-31')}]->(:Told {n: 2.0})",
    );
    let [Reply::Message(text)] = replies.as_slice() else {
        panic!("{replies:?} is not one message");
    };
    assert_eq!(
        text,
        "Created 2 nodes and 1 relationship. Set 3 properties. Added 2 labels."
    );

    let rows = rows(
        &store,
        "MATCH p = (a:Told)-[r:TOLD]->(b) RETURN a, r, p, b.n AS n",
    );
    let [
        Data::Node(node),
        Data::Relationship(relationship),
        Data::Path(path),
        number,
    ] = rows[0].as_slice()
    else {
        panic!("{rows:?} is not a part of the graph");
    };
    assert_eq!(node.labels, ["Told"]);
    assert_eq!(relationship.kind, "TOLD");
    assert_eq!(relationship.start, node.id);
    assert_eq!(
        relationship.properties[0].1.to_text(),
        "Date(\"2026-12-31\")"
    );
    assert_eq!(path.len(), 3);
    assert_eq!(*number, Data::Number("2.0".to_owned()));

    // A result without rows has the names of its columns.
    let replies = run(
        &store,
        "MATCH (n:Told {n: 7}) RETURN n.n AS n, n.n + 1 AS m",
    );
    let [Reply::Rows { columns, rows }] = replies.as_slice() else {
        panic!("{replies:?} is not one table");
    };
    assert_eq!((columns.len(), rows.len()), (2, 0));
    let replies = run(&store, "MATCH (n:Told {n: 7}) SET n.n = 1");
    assert_eq!(message(&replies), ["The statement changed nothing."]);
    let replies = run(&store, "MATCH (n:NoSuchLabel) RETURN n");
    assert!(message(&replies)[0].contains("NoSuchLabel"), "{replies:?}");
    let replies = run(&store, "CREATE USER told SET PASSWORD 'told-password'");
    assert_eq!(message(&replies), ["The server performed the command."]);
    run(&store, "DROP USER told");
}

#[test]
#[ignore = "needs a server, see docs/development.md"]
fn values_of_all_types_arrive() {
    let server = TestServer::shared();
    let store = server.open();
    for (text, expected) in [
        ("9223372036854775807", "9223372036854775807"),
        ("0.1 + 0.2", "0.30000000000000004"),
        ("0.0 / 0.0", "NaN"),
        ("[1, 'a', null, true]", "[1, \"a\", null, true]"),
        ("{b: 1, a: {c: []}}", "{\"a\": {\"c\": []}, \"b\": 1}"),
        ("time('10:00:00+09:00')", "Time(\"10:00:00+09:00\")"),
        ("localtime('10:00')", "LocalTime(\"10:00:00\")"),
        ("duration('P1DT2H')", "Duration(\"P1DT2H\")"),
        (
            "point({x: 1.5, y: 2})",
            "Point(\"SRID=7203;POINT (1.5 2.0)\")",
        ),
    ] {
        assert_eq!(
            value(&store, &format!("RETURN {text} AS x")).to_text(),
            expected,
            "{text}"
        );
    }
    if !store.info().version.starts_with("5.") {
        let vector = "CYPHER 25 RETURN vector([1.5, 2], 2, FLOAT32) AS x";
        let expected = "Vector(\"FLOAT32\", [1.5, 2.0])";
        assert_eq!(value(&store, vector).to_text(), expected);
    }
}

/// Runs a statement that Yorozu creates. The app gives it no permission to change something.
fn read_only(store: &DataStore, text: &str) -> Vec<Vec<Data>> {
    let commands = store.console().plan(text, 0..text.len());
    assert_eq!(commands.len(), 1, "{text}");
    assert_eq!(commands[0].access, Access::Read, "{text}");
    rows(store, text)
}

/// Returns the identifiers of the parts of a path.
fn ids(path: &Data) -> Vec<&str> {
    let Data::Path(parts) = path else {
        panic!("{path:?} is not a path");
    };
    let ids = parts.iter().map(|part| match part {
        Data::Node(node) => node.id.as_str(),
        Data::Relationship(relationship) => relationship.id.as_str(),
        part => panic!("{part:?} is not a part of a path"),
    });
    ids.collect()
}

#[test]
#[ignore = "needs a server, see docs/development.md"]
fn the_statements_of_the_graph_have_their_parts() {
    let server = TestServer::shared();
    let store = server.open();
    run(
        &store,
        "CREATE (a:Drawn {n: 1})-[:DRAWN]->(:Drawn {n: 2}), (:Drawn {n: 3})-[:DRAWN]->(a), \
         (:Drawn {n: 4}), (hub:Drawn {n: 5}) \
         WITH hub UNWIND range(1, 60) AS x CREATE (hub)-[:DRAWN_FAR]->(:DrawnFar)",
    );
    let id = |text: &str| value(&store, text).to_text();
    let node = |n: u8| {
        id(&format!(
            "MATCH (n:Drawn {{n: {n}}}) RETURN elementId(n) AS id"
        ))
    };
    let relationship = id("MATCH (:Drawn {n: 1})-[r]->() RETURN elementId(r) AS id");
    let (first, second, alone, hub) = (node(1), node(2), node(4), node(5));

    // The same text as `graph` in crates/yorozu/src/ui/documents/commands.rs.
    let neighbors = |id: &str| {
        read_only(
            &store,
            &format!("MATCH p = (n)-[*0..1]-()\nWHERE elementId(n) = {id}\nRETURN p LIMIT 100"),
        )
    };
    let paths = neighbors(&first);
    let mut lengths: Vec<usize> = paths.iter().map(|row| ids(&row[0]).len()).collect();
    lengths.sort_unstable();
    assert_eq!(lengths, [1, 3, 3]);
    let starts = |row: &Vec<Data>| Data::text(ids(&row[0])[0]).to_text() == first;
    assert!(paths.iter().all(starts), "{paths:?}");
    // A node without neighbors is a path too.
    let paths = neighbors(&alone);
    assert_eq!(paths.len(), 1);
    assert_eq!(Data::text(ids(&paths[0][0])[0]).to_text(), alone);
    assert_eq!(neighbors(&hub).len(), 61);

    // The same text as `graph` in crates/yorozu/src/ui/documents/commands.rs.
    let text =
        format!("MATCH p = ()-[r]->()\nWHERE elementId(r) = {relationship}\nRETURN p LIMIT 100");
    let paths = read_only(&store, &text);
    assert_eq!(paths.len(), 1);
    let parts = ids(&paths[0][0])
        .into_iter()
        .map(|id| Data::text(id).to_text());
    assert_eq!(
        parts.collect::<Vec<_>>(),
        [first.clone(), relationship, second]
    );

    // The same text as `statement` in crates/yorozu/src/ui/graph/expansion.rs.
    let expand =
        |id: &str| format!("MATCH (n)-[r]-(m) WHERE elementId(n) = {id} RETURN n, r, m LIMIT 51");
    let rows = read_only(&store, &expand(&first));
    assert_eq!(rows.len(), 2);
    for row in &rows {
        let [
            Data::Node(node),
            Data::Relationship(step),
            Data::Node(other),
        ] = row.as_slice()
        else {
            panic!("{row:?} is not a relationship with its nodes");
        };
        assert_eq!(Data::text(&node.id).to_text(), first);
        // The direction of the relationship does not matter.
        let mut ends = [&step.start, &step.end];
        if ends[0] != &node.id {
            ends.reverse();
        }
        assert_eq!(ends, [&node.id, &other.id]);
    }
    assert!(read_only(&store, &expand(&alone)).is_empty());
    // One more row than the limit of the picture tells that the node has more relationships.
    let replies = run_with(&store, &expand(&hub), 50, &Control::default()).unwrap();
    assert_eq!(replies.last(), Some(&Reply::Truncated));
    assert_eq!(rows_of(replies).len(), 50);
}

#[test]
#[ignore = "needs a server, see docs/development.md"]
fn a_large_result_ends_at_the_limit() {
    let server = TestServer::shared();
    let store = server.open();
    let text = "UNWIND range(1, 100000000) AS x RETURN x, 'limited' AS label";
    let replies = run_with(&store, text, 1000, &Control::default()).unwrap();
    assert_eq!(replies.last(), Some(&Reply::Truncated));
    let rows = rows_of(replies);
    assert_eq!(rows.len(), 1000);
    assert_eq!(rows[999][0], Data::integer(1000));
    assert_eq!(running(&store, "'limited'"), 0);
    // A result with the size of the limit is complete.
    let text = "UNWIND range(1, 1000) AS x RETURN x";
    let replies = run_with(&store, text, 1000, &Control::default()).unwrap();
    assert!(!replies.contains(&Reply::Truncated));

    // The server saves a change although nobody needs all its rows.
    let text = "UNWIND range(1, 5000) AS x CREATE (n:Limited {x: x}) RETURN n";
    let replies = run_with(&store, text, 10, &Control::default()).unwrap();
    assert!(replies.contains(&Reply::Truncated));
    assert!(message(&replies)[0].starts_with("Created 5000 nodes."));
    let count = value(&store, "MATCH (n:Limited) RETURN count(n) AS n");
    assert_eq!(count, Data::integer(5000));
}

#[test]
#[ignore = "needs a server, see docs/development.md"]
fn a_protected_store_changes_nothing() {
    let server = TestServer::shared();
    let store = protected(&server);
    for text in [
        "CREATE (:Guarded)",
        "MERGE (:Guarded)",
        "MATCH (n) SET n.guarded = 1",
        "MATCH (n) DETACH DELETE n",
        "CREATE INDEX guarded FOR (n:Guarded) ON (n.x)",
        "CREATE USER guarded SET PASSWORD 'guarded-password'",
        "CALL db.createLabel('Guarded')",
        "CALL { CREATE (:Guarded) } IN TRANSACTIONS",
        "TERMINATE TRANSACTIONS 'neo4j-transaction-1'",
    ] {
        assert_eq!(try_run(&store, text), Err(Error::Protected), "{text}");
        // The server refuses the statement too.
        let body = serde_json::json!({ "statement": text, "accessMode": "READ" });
        let (status, answer) = server.send("POST", "", &body.to_string());
        // The server accepts `TERMINATE` in the mode for reading, so only Yorozu refuses it.
        let is_refused = status == 400 && answer.contains("AccessMode");
        assert_eq!(
            is_refused,
            !text.starts_with("TERMINATE"),
            "{text}\n{answer}"
        );
    }
    // The server rejects `USE` before such a command, so it cannot run in any mode.
    let text = "USE system RENAME USER nobody TO guarded";
    assert_eq!(try_run(&store, text), Err(Error::Protected));
    let error = try_run(&server.open(), text).unwrap_err();
    assert!(error.to_string().contains("`USE` clause"), "{error:?}");
    let guarded = value(&store, "MATCH (n:Guarded) RETURN count(n) AS n");
    assert_eq!(guarded, Data::integer(0));
    assert!(!rows(&store, "SHOW DATABASES YIELD name").is_empty());
    assert_eq!(rows(&store, "EXPLAIN CREATE (:Guarded)").len(), 0);
}

#[test]
#[ignore = "needs a server, see docs/development.md"]
fn a_plan_does_not_run_the_statement() {
    let server = TestServer::shared();
    let store = server.open();
    let explain = |text: &str| {
        let command = &store.console().plan(text, 0..text.len())[0];
        let control = Control::default();
        store
            .console()
            .explain(command, None, &control)
            .unwrap()
            .unwrap()
    };
    let plan = explain("CREATE (:Planned) // a comment");
    assert!(plan.get("operatorType").is_some(), "{}", plan.to_text());
    explain("PROFILE CYPHER 5 CREATE (:Planned)");
    let count = "MATCH (n:Planned) RETURN count(n) AS n";
    assert_eq!(value(&store, count), Data::integer(0));

    let replies = run(&store, "PROFILE CREATE (:Planned)");
    let plan = replies.iter().find_map(|reply| match reply {
        Reply::Value(plan) => Some(plan),
        _ => None,
    });
    assert!(plan.unwrap().get("operatorType").is_some());
    assert_eq!(value(&store, count), Data::integer(1));
}

#[test]
#[ignore = "needs a server, see docs/development.md"]
fn an_error_has_its_position() {
    let server = TestServer::shared();
    let store = server.open();
    let error = try_run(&store, "RETURN '😀' AS a\nUNION RETRN 1").unwrap_err();
    let Error::Server(error) = error else {
        panic!("{error:?} is not from the server");
    };
    assert!(error.code.ends_with("SyntaxError"), "{error:?}");
    assert_eq!(
        (error.line, error.position),
        (Some(1), Some(22)),
        "{error:?}"
    );

    // The server finds the problem after the first rows.
    let text = "UNWIND [1, 0] AS x RETURN 1 / x AS y";
    let error = try_run(&store, text).unwrap_err();
    assert!(error.to_string().contains("zero"), "{error:?}");
}

#[test]
#[ignore = "needs a server, see docs/development.md"]
fn a_canceled_statement_ends_on_the_server() {
    let server = TestServer::shared();
    let observer = server.open();
    for (text, access) in [
        (LONG_READ.to_owned(), Access::Read),
        (
            format!("CREATE (:Canceled) WITH 1 AS one {LONG_READ}"),
            Access::Write,
        ),
    ] {
        let store = server.open();
        assert_eq!(store.console().plan(&text, 0..0)[0].access, access);
        let control = Control::default();
        let work = thread::spawn({
            let (control, text) = (control.clone(), text.clone());
            move || {
                let result = run_with(&store, &text, 10, &control);
                (result, store)
            }
        });
        thread::sleep(SOON);
        assert_eq!(running(&observer, &text), 1);
        let start = Instant::now();
        control.cancel();
        let (result, store) = work.join().unwrap();
        assert_eq!(result, Err(Error::Canceled));
        assert!(start.elapsed() < FAST, "{:?}", start.elapsed());
        assert_eq!(running(&observer, &text), 0);
        assert_eq!(value(&store, "RETURN 1 AS x"), Data::integer(1));
    }
    let count = value(&observer, "MATCH (n:Canceled) RETURN count(n) AS n");
    assert_eq!(count, Data::integer(0));
}

#[test]
#[ignore = "needs a server, see docs/development.md"]
fn a_statement_with_several_transactions_leaves_a_part() {
    let server = TestServer::shared();
    let observer = server.open();
    let count = |label: &str| {
        let text = format!("MATCH (n:{label}) RETURN count(n) AS n");
        value(&observer, &text).as_integer().unwrap()
    };
    let text = "UNWIND range(1, 100000000) AS i CALL (i) { CREATE (:Batched {i: i}) } \
                IN TRANSACTIONS OF 100 ROWS";
    let control = Control::default();
    let result = thread::scope(|scope| {
        let work = scope.spawn(|| run_with(&server.open(), text, 10, &control));
        let start = Instant::now();
        while count("Batched") == 0 {
            assert!(start.elapsed() < FAST, "{:?}", work.is_finished());
            thread::sleep(Duration::from_millis(50));
        }
        control.cancel();
        work.join().unwrap()
    });
    let reason = "The operation was canceled.".to_owned();
    assert_eq!(result, Err(Error::Incomplete(reason)));
    assert_eq!(running(&observer, "Batched {i: i}"), 0);
    let kept = count("Batched");
    assert!(kept >= 100, "{kept}");
    thread::sleep(SOON);
    assert_eq!(count("Batched"), kept);
    let delete = "MATCH (n:Batched) CALL (n) { DELETE n } IN TRANSACTIONS";
    run(&observer, delete);

    let text = "UNWIND [1, 1, 0, 1] AS x CALL (x) { CREATE (:Parted {x: 1 / x}) } \
                IN TRANSACTIONS OF 1 ROW";
    let error = try_run(&observer, text).unwrap_err();
    let is_explained = matches!(&error, Error::Incomplete(text) if text.contains("zero"));
    assert!(is_explained, "{error:?}");
    assert_eq!(count("Parted"), 2);
}

#[test]
#[ignore = "needs a server, see docs/development.md"]
fn the_end_of_the_store_ends_its_statements() {
    let server = TestServer::shared();
    let observer = server.open();
    let store = std::sync::Arc::new(server.open());
    let text = LONG_READ.replace("count(x)", "sum(x)");
    let work = thread::spawn({
        let (store, text) = (store.clone(), text.clone());
        move || run_with(&store, &text, 10, &Control::default())
    });
    thread::sleep(SOON);
    assert_eq!(running(&observer, &text), 1);
    store.close();
    assert_eq!(work.join().unwrap(), Err(Error::Closed));
    assert_eq!(running(&observer, &text), 0);
}
