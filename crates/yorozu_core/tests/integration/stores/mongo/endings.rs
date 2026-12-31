//! Changes that the group does not confirm, and changes that end in the middle.

use std::{thread, time::Instant};

use mongodb::bson::{Bson, Document as Fields, Timestamp, doc};
use yorozu_core::{
    Access, ChangeReport, Control, Data, DataStore, Document, DocumentChange, Error, Place,
    PlaceKind, Reply,
};

use super::{
    documents::SHORT,
    server::{GROUP, Mongo, Settings, collection, find, group, try_open},
};
use crate::servers::{free_port, wait_until};

type Report = ChangeReport<DocumentChange>;

/// The start of the message about a change that only the primary server has.
const UNCONFIRMED: &str = "The primary server saved the change";
/// The number of documents of the slow update.
const MANY: i32 = 1_000;
/// A condition that fits each document, and that needs 20 milliseconds for it.
const SLOW: &str =
    "{ $where: 'const end = Date.now() + 20; while (Date.now() < end) {} return true' }";

fn data(text: &str) -> Data {
    Data::parse(text).unwrap()
}

fn document(text: &str) -> Document {
    let value = data(text);
    Document {
        id: value.get("_id").cloned().unwrap(),
        value,
        version: None,
    }
}

fn replace(before: &str, after: &str) -> DocumentChange {
    DocumentChange::Replace {
        before: document(before),
        after: data(after),
    }
}

/// Connects with a guarantee that two servers have each change.
fn open_for_two(server: &Mongo) -> DataStore {
    try_open(server.with(|cluster| cluster.options = "w=2".to_owned())).unwrap()
}

fn apply(
    store: &DataStore,
    place: &Place,
    changes: &[DocumentChange],
    control: &Control,
) -> Result<Report, Error> {
    let permit = store.permit().unwrap();
    store
        .documents()
        .unwrap()
        .apply(place, changes, permit, control)
}

fn run(
    store: &DataStore,
    database: &str,
    text: &str,
    control: &Control,
) -> Result<Vec<Reply>, Error> {
    let command = store.console().plan(text, 0..text.len()).remove(0);
    assert_eq!(command.access, Access::Write, "{text}");
    let place = Place::new(PlaceKind::Database, [database]);
    let mut replies = Vec::new();
    let on_reply = &mut |reply| replies.push(reply);
    let permit = Some(store.permit().unwrap());
    let console = store.console();
    console.run(&command, Some(&place), 10, permit, control, on_reply)?;
    Ok(replies)
}

/// Checks the report of two changes that only the primary server has, and restores the
/// documents.
fn check_and_restore(server: &Mongo, place: &Place, original: &[Fields], report: &Report) {
    let failure = report.failure.as_ref().unwrap().to_string();
    assert!(failure.starts_with(UNCONFIRMED), "{failure}");
    assert_eq!((report.applied, report.undo.len()), (2, 2));
    let changed = [doc! { "_id": 1, "a": 2 }, doc! { "_id": 2 }];
    assert_eq!(find(server, place, doc! {}), changed);
    let undone = apply(&server.open(), place, &report.undo, &Control::default());
    assert_eq!(undone.unwrap().failure, None);
    assert_eq!(find(server, place, doc! {}), original);
}

#[test]
#[ignore = "needs a server, see docs/development.md"]
fn of_mongo_report_a_transaction_without_confirmation() {
    let original = [doc! { "_id": 1, "a": 1 }];
    let content: Vec<Bson> = original.iter().cloned().map(Bson::from).collect();
    let insert = doc! { "insert": "items", "documents": content };
    let changes = [
        replace("{ _id: 1, a: 1 }", "{ _id: 1, a: 2 }"),
        DocumentChange::Insert(data("{ _id: 2 }")),
    ];
    // The group has only one server, so it refuses to wait for a second one.
    let server = group();
    let place = collection("of_unconfirmed_changes", "items");
    server.run(place.root(), insert.clone());
    let store = open_for_two(&server);
    let report = apply(&store, &place, &changes, &Control::default()).unwrap();
    check_and_restore(&server, &place, &original, &report);

    // The second server does not run, so the end of the transaction waits for it.
    let server = Mongo::start(Settings {
        is_member: true,
        ..Settings::default()
    });
    let host = |port: u16| format!("localhost:{port}");
    let missing = doc! { "_id": 1, "host": host(free_port()), "priority": 0, "votes": 0 };
    let first = doc! { "_id": 0, "host": host(server.port) };
    let config = doc! { "_id": GROUP, "version": 2, "members": [first, missing] };
    server.admin(doc! { "replSetReconfig": config });
    server.run(place.root(), insert);
    let store = open_for_two(&server);
    let control = Control::default();
    let report = thread::scope(|scope| {
        let running = scope.spawn(|| apply(&store, &place, &changes, &control));
        wait_until(|| running.is_finished() || find(&server, &place, doc! {}).len() == 2);
        assert!(!running.is_finished(), "{:?}", running.join());
        control.cancel();
        running.join().unwrap().unwrap()
    });
    check_and_restore(&server, &place, &original, &report);
}

#[test]
#[ignore = "needs a server, see docs/development.md"]
fn of_mongo_report_a_command_without_confirmation() {
    let server = group();
    let place = collection("of_unconfirmed_commands", "items");
    let database = place.root();
    let documents = [doc! { "_id": 1, "a": 1 }];
    server.run(database, doc! { "insert": "items", "documents": documents });
    let store = open_for_two(&server);
    let control = Control::default();
    // A change that finds no document changes nothing.
    let missing = [
        replace("{ _id: 1, a: 5 }", "{ _id: 1, a: 6 }"),
        DocumentChange::Delete(document("{ _id: 1, a: 5 }")),
    ];
    for change in missing {
        let error = apply(&store, &place, &[change], &control).unwrap_err();
        assert_eq!(error, Error::Conflict("the document 1".to_owned()));
    }
    let message = |text: &str| vec![Reply::Message(text.to_owned())];
    for (text, expected) in [
        (
            "db.items.updateMany({ a: 5 }, { $set: { a: 6 } })",
            "Found 0 documents. Changed 0 documents.",
        ),
        (
            "db.items.findOneAndUpdate({ a: 5 }, { $set: { a: 6 } })",
            "No document fits the condition.",
        ),
    ] {
        let replies = run(&store, database, text, &control);
        assert_eq!(replies, Ok(message(expected)), "{text}");
    }
    for text in [
        "db.items.findOneAndUpdate({ a: 1 }, { $set: { a: 2 } })",
        "db.items.aggregate([{ $out: 'copy' }])",
        "db.items.aggregate([{ $merge: { into: 'merged' } }])",
        "db.copy.createIndex({ a: 1 })",
        "db.copy.drop()",
    ] {
        let error = run(&store, database, text, &control).unwrap_err();
        assert!(
            error.to_string().starts_with(UNCONFIRMED),
            "{text}: {error}"
        );
    }
    let expected = [doc! { "_id": 1, "a": 2 }];
    assert_eq!(find(&server, &place, doc! {}), expected);
    let merged = collection(database, "merged");
    assert_eq!(find(&server, &merged, doc! {}), expected);
}

#[test]
#[ignore = "needs a server, see docs/development.md"]
fn of_mongo_tell_about_a_part_of_the_changes() {
    let server = group();
    let place = collection("of_partial_changes", "items");
    let database = place.root();
    let documents: Vec<Bson> = (0..MANY).map(|id| doc! { "_id": id }.into()).collect();
    server.run(database, doc! { "insert": "items", "documents": documents });
    let store = server.open();
    let count = |field: &str| {
        let answer = server.run(database, doc! { "count": "items", "query": { field: 1 } });
        answer.get_i32("n").unwrap()
    };
    let text = format!("db.items.updateMany({SLOW}, {{ $set: {{ a: 1 }} }})");
    let control = Control::default();
    thread::scope(|scope| {
        let running = scope.spawn(|| run(&store, database, &text, &control));
        wait_until(|| running.is_finished() || count("a") > 0);
        let start = Instant::now();
        control.cancel();
        let expected = Error::Incomplete("The operation was canceled.".to_owned());
        assert_eq!(running.join().unwrap(), Err(expected));
        assert!(start.elapsed() < SHORT);
    });
    assert!((1..MANY).contains(&count("a")), "{}", count("a"));

    // The time limit of the user ends the command in the same way.
    let text = format!(
        "db.runCommand({{ update: 'items', updates: [{{ q: {SLOW}, u: {{ $set: {{ b: 1 }} }}, \
         multi: true }}], maxTimeMS: 1000 }})"
    );
    let error = run(&store, database, &text, &Control::default()).unwrap_err();
    assert!(
        matches!(&error, Error::Incomplete(reason) if reason.contains("(50)")),
        "{error:?}"
    );
    assert!((1..MANY).contains(&count("b")), "{}", count("b"));
}

#[test]
#[ignore = "needs a server, see docs/development.md"]
fn of_mongo_restore_a_calculated_value() {
    let server = group();
    let place = collection("of_calculated_values", "items");
    let documents = [doc! { "_id": 1, "a": 1 }];
    server.run(
        place.root(),
        doc! { "insert": "items", "documents": documents },
    );
    let original = find(&server, &place, doc! {});
    let store = server.open();
    let texts = [
        "{ _id: ObjectId(), at: new Date(), list: [ISODate(), UUID()] }",
        "{ _id: 1, a: ISODate(), b: { c: ObjectId() } }",
    ];
    let settle = |text: &str| {
        let documents = store.documents().unwrap();
        documents.settle(data(text), true).unwrap()
    };
    // The first contents are the ones that the user confirmed.
    for [new, after] in [texts.map(settle), texts.map(data)] {
        let changes = [
            DocumentChange::Insert(new.clone()),
            DocumentChange::Replace {
                before: document("{ _id: 1, a: 1 }"),
                after,
            },
        ];
        let report = apply(&store, &place, &changes, &Control::default()).unwrap();
        assert_eq!((report.applied, report.failure), (2, None));
        assert_eq!(find(&server, &place, doc! {}).len(), 2);
        let undone = apply(&store, &place, &report.undo, &Control::default()).unwrap();
        assert_eq!((undone.applied, undone.failure), (2, None));
        assert_eq!(find(&server, &place, doc! {}), original);
    }

    // The server replaces an empty timestamp with the current time.
    let changes = [
        DocumentChange::Insert(data("{ _id: 2 }")),
        DocumentChange::Insert(data("{ _id: 3, at: Timestamp(0, 0) }")),
    ];
    let report = apply(&store, &place, &changes, &Control::default()).unwrap();
    assert_eq!((report.applied, report.undo), (2, Vec::new()));
    let stored = find(&server, &place, doc! { "_id": 3 }).remove(0);
    let empty = Timestamp {
        time: 0,
        increment: 0,
    };
    assert_ne!(stored.get_timestamp("at").unwrap(), empty);
}
