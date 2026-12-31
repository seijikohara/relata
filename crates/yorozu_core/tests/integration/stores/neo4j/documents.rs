//! The nodes and the relationships, and their changes.

use std::{thread, time::Duration};

use serde_json::{Value as Json, json};
use yorozu_core::{
    ChangeReport, Control, Data, DataStore, Direction, Document, DocumentChange, DocumentPage,
    DocumentQuery, Error, Mark, Place, PlaceKind, store::neo4j::write_condition,
};

use super::{DATABASE, IDLE_LIMIT, TestServer, label, relay, run, running, try_open, value};
use crate::servers::PASSWORD;

/// The time after that a change waits for the lock of another transaction.
const SOON: Duration = Duration::from_millis(1000);

fn relationships(name: &str) -> Place {
    Place::new(PlaceKind::RelationshipType, [DATABASE, name])
}

fn query(filter: &str, sort: &[(&str, Direction)], page_size: usize) -> DocumentQuery {
    DocumentQuery {
        filter: filter.to_owned(),
        sort: sort
            .iter()
            .map(|(name, direction)| ((*name).to_owned(), *direction))
            .collect(),
        page_size,
    }
}

fn page(
    store: &DataStore,
    place: &Place,
    query: &DocumentQuery,
    after: Option<&Mark>,
) -> DocumentPage {
    let documents = store.documents().unwrap();
    documents
        .page(place, query, after, &Control::default())
        .unwrap()
}

/// Returns the only document of a condition.
fn one(store: &DataStore, place: &Place, filter: &str) -> Document {
    let mut documents = page(store, place, &query(filter, &[], 10), None).documents;
    assert_eq!(documents.len(), 1, "{filter}");
    documents.remove(0)
}

fn count(store: &DataStore, place: &Place, filter: &str) -> u64 {
    let documents = store.documents().unwrap();
    documents.count(place, filter, &Control::default()).unwrap()
}

fn try_apply(
    store: &DataStore,
    place: &Place,
    changes: &[DocumentChange],
) -> Result<ChangeReport<DocumentChange>, Error> {
    let documents = store.documents().unwrap();
    documents.apply(place, changes, store.permit()?, &Control::default())
}

/// Performs all changes, and returns the changes that restore the previous state.
fn apply(store: &DataStore, place: &Place, changes: &[DocumentChange]) -> Vec<DocumentChange> {
    let report =
        try_apply(store, place, changes).unwrap_or_else(|error| panic!("{error}\n{changes:?}"));
    assert_eq!((report.applied, report.failure), (changes.len(), None));
    report.undo
}

/// Changes a property of a node or a relationship. The value null removes it.
fn set(value: &Data, name: &str, new: Data) -> Data {
    let mut value = value.clone();
    let fields = match &mut value {
        Data::Node(node) => &mut node.properties,
        Data::Relationship(relationship) => &mut relationship.properties,
        _ => panic!("{value:?} is no part of a graph"),
    };
    fields.retain(|(field, _)| field != name);
    fields.push((name.to_owned(), new));
    value
}

fn replace(before: &Document, after: Data) -> DocumentChange {
    DocumentChange::Replace {
        before: before.clone(),
        after,
    }
}

#[test]
#[ignore = "needs a server, see docs/development.md"]
fn a_large_label_has_pages() {
    let server = TestServer::shared();
    let store = server.open();
    run(
        &store,
        "UNWIND range(1, 100000) AS i CREATE (:Many {i: i, group: i % 10})",
    );
    let place = label("Many");
    assert_eq!(count(&store, &place, ""), 100_000);
    assert_eq!(count(&store, &place, "n.group = 3"), 10_000);

    let sort = [
        ("group", Direction::Descending),
        ("i", Direction::Ascending),
    ];
    let all = query("", &sort, 30_000);
    let mut numbers = Vec::new();
    let mut mark = None;
    let mut sizes = Vec::new();
    loop {
        let page = page(&store, &place, &all, mark.as_ref());
        sizes.push(page.documents.len());
        for document in &page.documents {
            let field = |name: &str| {
                yorozu_core::field(&document.fields().to_vec(), name)
                    .cloned()
                    .unwrap()
            };
            let number = field("i").as_integer().unwrap();
            numbers.push((9 - field("group").as_integer().unwrap(), number));
        }
        mark = page.next;
        if mark.is_none() {
            break;
        }
    }
    assert_eq!(sizes, [30_000, 30_000, 30_000, 10_000]);
    assert!(numbers.is_sorted());
    numbers.dedup();
    assert_eq!(numbers.len(), 100_000);
    // The last page can be full.
    let last = page(&store, &place, &query("n.i <= 100", &[], 100), None);
    assert_eq!((last.documents.len(), last.next), (100, None));
    run(
        &store,
        "MATCH (n:Many) CALL (n) { DELETE n } IN TRANSACTIONS",
    );
}

#[test]
#[ignore = "needs a server, see docs/development.md"]
fn a_condition_can_use_both_nodes() {
    let server = TestServer::shared();
    let store = server.open();
    run(
        &store,
        "CREATE (a:Linked {x: 1})-[:LINKS {k: 1}]->(b:Linked {x: 2})-[:LINKS {k: 2}]->(a)",
    );
    let place = relationships("LINKS");
    assert_eq!(count(&store, &place, ""), 2);
    let link = one(&store, &place, "a.x = 1 AND r.k > 0 // the first");
    let Data::Relationship(relationship) = &link.value else {
        panic!("{link:?} is no relationship");
    };
    assert_eq!(link.id.as_text(), Some(relationship.id.as_str()));
    let documents = store.documents().unwrap();
    let control = Control::default();
    let wrong = |filter: &str| {
        documents
            .page(&place, &query(filter, &[], 10), None, &control)
            .unwrap_err()
    };
    assert!(matches!(wrong("true) DELETE r //"), Error::Syntax(_)));
    let Error::Server(error) = wrong("r.k = nothing") else {
        panic!("the server rejects an unknown name");
    };
    assert_eq!(
        (error.position, error.line),
        (Some(6), Some(0)),
        "{error:?}"
    );
}

#[test]
#[ignore = "needs a server, see docs/development.md"]
fn all_changes_and_their_undo_work() {
    let server = TestServer::shared();
    let store = server.open();
    let place = label("Edited");
    let new = "{\"name\": \"A\", \"when\": Date(\"2026-12-31\"), \"tags\": [\"x\", \"y\"], \
               \"bytes\": Base64(\"AAE=\"), \"empty\": null}";
    let undo_insert = apply(
        &store,
        &place,
        &[DocumentChange::Insert(Data::parse(new).unwrap())],
    );
    let before = one(&store, &place, "n.name = 'A'");
    assert_eq!(before.fields().len(), 4);

    let mut after = set(&before.value, "name", Data::text("it's `B`\\"));
    after = set(&after, "tags", Data::Null);
    after = set(&after, "total", Data::Number("1.0".to_owned()));
    if let Data::Node(node) = &mut after {
        node.labels.push("Edited `too`".to_owned());
    }
    let undo = apply(&store, &place, &[replace(&before, after)]);
    let edited = one(&store, &place, "n:`Edited ``too```");
    assert_eq!(edited.fields().len(), 4);
    assert_eq!(edited.fields()[1].1, Data::text("it's `B`\\"));
    let redo = apply(&store, &place, &undo);
    assert_eq!(one(&store, &place, ""), before);
    let undo = apply(&store, &place, &redo);
    assert_eq!(one(&store, &place, ""), edited);
    apply(&store, &place, &undo);

    let undo_delete = apply(&store, &place, &undo_insert);
    assert_eq!(count(&store, &place, ""), 0);
    apply(&store, &place, &undo_delete);
    let restored = one(&store, &place, "");
    assert_eq!(restored.fields(), before.fields());
}

#[test]
#[ignore = "needs a server, see docs/development.md"]
fn values_of_all_types_can_change() {
    let server = TestServer::shared();
    let store = server.open();
    let place = label("Special");
    run(
        &store,
        "CREATE (:Special {nan: 0.0 / 0.0, place: point({x: 1, y: 2, z: 3}), \
         world: point({longitude: 139.7, latitude: 35.6}), time: time('10:00+09:00'), \
         local: localtime('10:00'), zone: datetime('2026-12-31T10:00[Asia/Tokyo]'), \
         offset: datetime('2026-12-31T10:00+09:00'), day: localdatetime('2026-12-31T10:00'), \
         span: duration('P1M2DT3.5S'), list: [1.5, -0.0], yes: true, empty: ''})",
    );
    let before = one(&store, &place, "");
    let mut after = before.value.clone();
    for (name, value) in before.fields() {
        // Each type is a condition, and a new value of another property.
        after = set(&after, name, Data::Null);
        after = set(&after, &format!("new_{name}"), value.clone());
    }
    let changes = [replace(&before, after)];
    let documents = store.documents().unwrap();
    let plan = documents.plan(&place, &changes).unwrap();
    let undo = apply(&store, &place, &changes);
    let edited = one(&store, &place, "");
    let texts = |document: &Document, prefix: &str| -> Vec<String> {
        let fields = document.fields().iter();
        let fields = fields.map(|(name, value)| {
            format!(
                "{}: {}",
                name.strip_prefix(prefix).unwrap(),
                value.to_text()
            )
        });
        fields.collect()
    };
    assert_eq!(texts(&edited, "new_"), texts(&before, ""));
    apply(&store, &place, &undo);
    assert_eq!(one(&store, &place, ""), before);
    // The console accepts the statements of the plan.
    for command in &plan.commands {
        run(&store, command);
    }
    assert_eq!(one(&store, &place, ""), edited);
    let undo = apply(&store, &place, &[DocumentChange::Delete(edited.clone())]);
    apply(&store, &place, &undo);
    assert_eq!(one(&store, &place, "").fields(), edited.fields());
}

#[test]
#[ignore = "needs a server, see docs/development.md"]
fn a_value_of_each_type_becomes_a_condition() {
    let server = TestServer::shared();
    let store = server.open();
    let place = label("Filtered");
    run(
        &store,
        "CREATE (:Filtered {nan: 0.0 / 0.0, large: 1.0 / 0.0, small: 1.0E-10, whole: 7, \
         place: point({x: 1, y: 2, z: 3}), world: point({longitude: 139.7, latitude: 35.6}), \
         day: date('2026-12-31'), time: time('10:00+09:00'), local: localtime('10:00'), \
         zone: datetime('2026-12-31T10:00[Asia/Tokyo]'), \
         offset: datetime('2026-12-31T10:00+09:00'), moment: localdatetime('2026-12-31T10:00'), \
         span: duration('P1M2DT3.5S'), list: [1.5, -0.0], days: [date('2026-12-31')], \
         yes: true, text: 'it\\'s \\\\ \"日\"'}), (:Filtered {other: 1})",
    );
    let document = one(&store, &place, "n.other IS NULL");
    assert_eq!(document.fields().len(), 17);
    for (name, value) in document.fields() {
        let filter = write_condition(&format!("n.{name}"), Some(value)).unwrap();
        assert_eq!(one(&store, &place, &filter), document, "{filter}");
    }
    let missing = write_condition("n.day", None).unwrap();
    assert_eq!(count(&store, &place, &missing), 1);
}

#[test]
#[ignore = "needs a server, see docs/development.md"]
fn relationships_have_all_changes() {
    let server = TestServer::shared();
    let store = server.open();
    run(
        &store,
        "CREATE (:Tied {x: 1})-[:TIES {k: 1}]->(:Tied {x: 2}), (:Tied {x: 3})",
    );
    let (place, nodes) = (relationships("TIES"), label("Tied"));
    let tie = one(&store, &place, "");
    let undo = apply(
        &store,
        &place,
        &[replace(&tie, set(&tie.value, "k", Data::integer(5)))],
    );
    assert_eq!(count(&store, &place, "r.k = 5"), 1);
    apply(&store, &place, &undo);

    let first = one(&store, &nodes, "n.x = 1");
    let third = one(&store, &nodes, "n.x = 3");
    let mut new = tie.value.clone();
    if let Data::Relationship(new) = &mut new {
        new.id.clear();
        new.start = third.id.as_text().unwrap().to_owned();
        new.end = first.id.as_text().unwrap().to_owned();
    }
    apply(&store, &place, &[DocumentChange::Insert(new.clone())]);
    if let Data::Relationship(new) = &mut new {
        new.end = "4:00000000-0000-0000-0000-000000000000:1".to_owned();
    }
    let error = try_apply(&store, &place, &[DocumentChange::Insert(new)]).unwrap_err();
    assert!(error.to_string().contains("does not exist"), "{error:?}");
    assert_eq!(count(&store, &place, "a.x = 3 AND b.x = 1"), 1);

    // The node has two relationships, and one of them belongs to the same changes.
    let delete = |document: &Document| DocumentChange::Delete(document.clone());
    let error = try_apply(&store, &nodes, &[delete(&tie), delete(&first)]).unwrap_err();
    let text = "The node has 1 relationship. Delete it first, or run DETACH DELETE in a console.";
    assert_eq!(error.to_string(), text);
    assert_eq!(count(&store, &place, ""), 2);
    let other = one(&store, &place, "a.x = 3");
    let changes = [delete(&tie), delete(&other), delete(&first)];
    // The deleted relationships need the old identifier of the node.
    assert!(apply(&store, &nodes, &changes).is_empty());
    assert_eq!(
        (count(&store, &place, ""), count(&store, &nodes, "")),
        (0, 2)
    );
}

#[test]
#[ignore = "needs a server, see docs/development.md"]
fn a_change_of_another_user_stops_all_changes() {
    let server = TestServer::shared();
    let store = server.open();
    let place = label("Shared");
    run(
        &store,
        "CREATE (:Shared {i: 1, a: 1, b: 1}), (:Shared {i: 2, a: 1})",
    );
    let first = one(&store, &place, "n.i = 1");
    let second = one(&store, &place, "n.i = 2");
    let other = server.open();
    run(&other, "MATCH (n:Shared {i: 2}) SET n.a = 7");
    let edit = |document: &Document, name: &str| {
        replace(document, set(&document.value, name, Data::integer(5)))
    };
    let conflict = Error::Conflict("the node".to_owned());
    let result = try_apply(&store, &place, &[edit(&first, "a"), edit(&second, "a")]);
    assert_eq!(result.unwrap_err(), conflict);
    assert_eq!(count(&store, &place, "n.a = 5"), 0);
    let delete = |document: &Document| DocumentChange::Delete(document.clone());
    let result = try_apply(&store, &place, &[delete(&second)]);
    assert_eq!(result.unwrap_err(), conflict);
    // Another property does not matter.
    run(&other, "MATCH (n:Shared {i: 1}) SET n.b = 9");
    apply(&store, &place, &[edit(&first, "a")]);
    assert_eq!(count(&store, &place, "n.a = 5 AND n.b = 9"), 1);
    // A new property can be there already.
    run(&other, "MATCH (n:Shared {i: 1}) SET n.c = 1");
    let result = try_apply(&store, &place, &[edit(&first, "c")]);
    assert_eq!(result.unwrap_err(), conflict);
    run(&other, "MATCH (n:Shared) DELETE n");
    let result = try_apply(&store, &place, &[edit(&second, "a")]);
    assert_eq!(result.unwrap_err(), conflict);
    store.set_allows_changes(false);
    let result = try_apply(&store, &place, &[edit(&second, "a")]);
    assert_eq!(result.unwrap_err(), Error::Protected);
}

#[test]
#[ignore = "needs a server, see docs/development.md"]
fn a_list_can_change_a_node_twice() {
    let server = TestServer::shared();
    let store = server.open();
    let place = label("Twice");
    run(&store, "CREATE (:Twice {a: 1})");
    let first = one(&store, &place, "");
    let second = Document {
        value: set(&first.value, "a", Data::integer(2)),
        ..first.clone()
    };
    let third = set(&first.value, "a", Data::integer(3));
    let changes = [
        replace(&first, second.value.clone()),
        replace(&second, third),
    ];
    let undo = apply(&store, &place, &changes);
    assert_eq!(count(&store, &place, "n.a = 3"), 1);
    apply(&store, &place, &undo);
    assert_eq!(one(&store, &place, ""), first);
}

/// Starts a transaction of another program with a statement, and returns its path.
fn begin(server: &TestServer, statement: &str) -> String {
    let body = json!({ "statement": statement }).to_string();
    let (status, answer) = server.send("POST", "/tx", &body);
    assert_eq!(status, 202, "{answer}");
    let body = answer.split_once("\r\n\r\n").unwrap().1;
    let start = body.find('{').unwrap();
    let end = body.rfind('}').unwrap();
    let body: Json = serde_json::from_str(&body[start..=end]).unwrap();
    format!("/tx/{}", body["transaction"]["id"].as_str().unwrap())
}

#[test]
#[ignore = "needs a server, see docs/development.md"]
fn a_change_waits_for_an_open_transaction() {
    let server = TestServer::shared();
    let store = server.open();
    let place = label("Locked");
    run(&store, "CREATE (:Locked {a: 1})");
    let before = one(&store, &place, "");
    let change = |value| {
        let after = set(&before.value, "a", Data::integer(value));
        thread::spawn({
            let (change, store, place) = (replace(&before, after), server.open(), place.clone());
            let control = Control::default();
            let cancel = control.clone();
            move || {
                let documents = store.documents().unwrap();
                let permit = store.permit().unwrap();
                let result = documents.apply(&place, &[change], permit, &cancel);
                (result.map(|report| report.applied), control)
            }
        })
    };
    // The other user discards the change, so the value is still the same.
    let path = begin(&server, "MATCH (n:Locked) SET n.a = 2");
    let work = change(3);
    thread::sleep(SOON);
    assert!(!work.is_finished());
    let (status, answer) = server.send("DELETE", &path, "");
    assert_eq!(status, 200, "{answer}");
    assert_eq!(work.join().unwrap().0, Ok(1));
    run(&store, "MATCH (n:Locked) SET n.a = 1");

    // The other user saves the change.
    let path = begin(&server, "MATCH (n:Locked) SET n.a = 2");
    let work = change(4);
    thread::sleep(SOON);
    assert!(!work.is_finished());
    let (status, answer) = server.send("POST", &format!("{path}/commit"), "");
    assert_eq!(status, 202, "{answer}");
    assert_eq!(
        work.join().unwrap().0,
        Err(Error::Conflict("the node".to_owned()))
    );
    assert_eq!(
        value(&store, "MATCH (n:Locked) RETURN n.a AS a"),
        Data::integer(2)
    );
}

#[test]
#[ignore = "needs a server, see docs/development.md"]
fn a_canceled_change_leaves_no_transaction() {
    let server = TestServer::shared();
    let store = server.open();
    let place = label("Blocked");
    run(&store, "CREATE (:Blocked {blocked: 1})");
    let before = one(&store, &place, "");
    let path = begin(&server, "MATCH (n:Blocked) SET n.blocked = 2");
    let control = Control::default();
    let work = thread::spawn({
        let change = replace(&before, set(&before.value, "blocked", Data::integer(3)));
        let (store, place, control) = (server.open(), place.clone(), control.clone());
        move || {
            let documents = store.documents().unwrap();
            let result = documents.apply(&place, &[change], store.permit().unwrap(), &control);
            result.map(|report| report.applied)
        }
    });
    thread::sleep(SOON);
    let statement = "SET n.`blocked` = ";
    assert_eq!(running(&store, statement), 1);
    control.cancel();
    assert_eq!(work.join().unwrap(), Err(Error::Canceled));
    assert_eq!(running(&store, statement), 0);
    let (status, answer) = server.send("DELETE", &path, "");
    assert_eq!(status, 200, "{answer}");
    assert_eq!(one(&store, &place, ""), before);
}

#[test]
#[ignore = "needs a server, see docs/development.md"]
fn a_commit_after_the_time_limit_changes_nothing() {
    let server = TestServer::shared();
    let store = server.open();
    let place = label("Expired");
    run(&store, "CREATE (:Expired {a: 1})");
    let before = one(&store, &place, "");
    // The server looks for old transactions every few seconds.
    let pause = IDLE_LIMIT + Duration::from_secs(8);
    let port = relay(server.port, "/commit HTTP/1.1", pause);
    let slow = try_open(server.profile(|server| server.port = port), PASSWORD).unwrap();
    let change = replace(&before, set(&before.value, "a", Data::integer(2)));
    let error = try_apply(&slow, &place, std::slice::from_ref(&change)).unwrap_err();
    let is_expired =
        matches!(&error, Error::Server(error) if error.message.contains("may have timed out"));
    assert!(is_expired, "{error:?}");
    assert_eq!(one(&store, &place, ""), before);
    // The transaction holds no lock.
    apply(&store, &place, &[change]);
}

#[test]
#[ignore = "needs a server, see docs/development.md"]
fn a_deletion_finds_the_labels_of_another_user() {
    let server = TestServer::shared();
    let store = server.open();
    let place = label("Tagged");
    run(&store, "CREATE (:Tagged:Old {a: 1})");
    let conflict = Error::Conflict("the node".to_owned());
    let delete = |document: &Document| [DocumentChange::Delete(document.clone())];
    let before = one(&store, &place, "");
    let other = server.open();
    for change in ["SET n:Vip", "REMOVE n:Vip:Old"] {
        let seen = one(&store, &place, "");
        run(&other, &format!("MATCH (n:Tagged) {change}"));
        let result = try_apply(&store, &place, &delete(&seen));
        assert_eq!(result.unwrap_err(), conflict, "{change}");
    }
    // The change of a property does not concern the labels.
    run(&other, "MATCH (n:Tagged) SET n:Vip");
    let now = one(&store, &place, "");
    let edit = replace(&before, set(&before.value, "a", Data::integer(2)));
    let undo = apply(&store, &place, &[edit]);
    assert_eq!(count(&store, &place, "n:Vip AND NOT n:Old AND n.a = 2"), 1);
    apply(&store, &place, &undo);
    assert_eq!(one(&store, &place, ""), now);

    // The other user saves the label while the deletion waits.
    let path = begin(&server, "MATCH (n:Tagged) SET n:Late");
    let result = thread::scope(|scope| {
        let work = scope.spawn(|| try_apply(&store, &place, &delete(&now)));
        thread::sleep(SOON);
        assert!(!work.is_finished());
        let (status, answer) = server.send("POST", &format!("{path}/commit"), "");
        assert_eq!(status, 202, "{answer}");
        work.join().unwrap()
    });
    assert_eq!(result.unwrap_err(), conflict);
    let now = one(&store, &place, "n:Late");
    let undo = apply(&store, &place, &delete(&now));
    apply(&store, &place, &undo);
    assert_eq!(count(&store, &place, "n:Late AND n:Vip"), 1);
}

#[test]
#[ignore = "needs a server, see docs/development.md"]
fn a_change_finds_another_type_of_a_number() {
    let server = TestServer::shared();
    let store = server.open();
    let place = label("Typed");
    run(&store, "CREATE (:Typed {a: 1, b: 2.0, c: [1, 2]})");
    let before = one(&store, &place, "");
    let conflict = Error::Conflict("the node".to_owned());
    for (name, other, same) in [
        ("a", "1.0", "1"),
        ("b", "2", "2.0"),
        ("c", "[1.0, 2.0]", "[1, 2]"),
    ] {
        run(&store, &format!("MATCH (n:Typed) SET n.{name} = {other}"));
        let edit = replace(&before, set(&before.value, name, Data::text("new")));
        for change in [edit, DocumentChange::Delete(before.clone())] {
            let result = try_apply(&store, &place, &[change]);
            assert_eq!(result.unwrap_err(), conflict, "{name}");
        }
        run(&store, &format!("MATCH (n:Typed) SET n.{name} = {same}"));
    }
    apply(&store, &place, &[DocumentChange::Delete(before)]);
}
