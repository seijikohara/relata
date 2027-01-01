//! The changes of documents.

use std::{thread, time::Instant};

use mongodb::{
    ClientSession,
    bson::{Bson, Document as Fields, doc},
};
use yorozu_core::{
    ChangeReport, Control, Data, DataStore, Document, DocumentChange, DocumentQuery, Error, Place,
    PlaceKind,
};

use super::{
    documents::SHORT,
    server::{Mongo, collection, find, group, open_operations, single},
};
use crate::servers::wait_until;

type Report = ChangeReport<DocumentChange>;

fn data(text: &str) -> Data {
    Data::parse(text).unwrap()
}

fn insert(text: &str) -> DocumentChange {
    DocumentChange::Insert(data(text))
}

/// Adds a document that gets its identifier from Yorozu.
fn insert_new(store: &DataStore, text: &str) -> DocumentChange {
    let documents = store.documents().unwrap();
    DocumentChange::Insert(documents.settle(data(text), true).unwrap())
}

/// Reads the documents of a place as Yorozu shows them.
fn read(store: &DataStore, place: &Place) -> Vec<Document> {
    let query = DocumentQuery {
        filter: String::new(),
        sort: vec![("_id".to_owned(), yorozu_core::Direction::Ascending)],
        page_size: 100,
    };
    let documents = store.documents().unwrap();
    let page = documents.page(place, &query, None, &Control::default());
    page.unwrap().documents
}

fn apply(store: &DataStore, place: &Place, changes: &[DocumentChange]) -> Result<Report, Error> {
    let documents = store.documents().unwrap();
    documents.apply(place, changes, store.permit()?, &Control::default())
}

/// Creates the documents `{ _id, name, size, tags }` with the numbers 1 to 3.
fn create(server: &Mongo, database: &str) -> Place {
    let documents = (1..=3).map(|number| {
        let name = format!("n{number}");
        Bson::from(doc! { "_id": number, "name": name, "size": number, "tags": [1, 2] })
    });
    let documents: Vec<Bson> = documents.collect();
    server.run(database, doc! { "insert": "items", "documents": documents });
    collection(database, "items")
}

fn replace(before: &Document, after: &str) -> DocumentChange {
    DocumentChange::Replace {
        before: before.clone(),
        after: data(after),
    }
}

fn apply_every_change(server: &Mongo, is_atomic: bool) {
    let database = "of_changes";
    let place = create(server, database);
    let original = find(server, &place, doc! {});
    let store = server.open();
    let shown = read(&store, &place);
    let changes = [
        insert_new(
            &store,
            r#"{"name": "new", "at": ISODate("2026-01-02T03:04:05Z")}"#,
        ),
        insert(r#"{"_id": 9, "size": NumberDecimal("1.5")}"#),
        // Only some fields change.
        replace(
            &shown[0],
            r#"{"_id": 1, "name": null, "tags": [1, 2], "x": {}}"#,
        ),
        // The order of the fields changes.
        replace(
            &shown[1],
            r#"{"_id": 2, "tags": [], "a.b": 1, "$c": "$name"}"#,
        ),
        DocumentChange::Delete(shown[2].clone()),
    ];
    let documents = store.documents().unwrap();
    let plan = documents.plan(&place, &changes).unwrap();
    assert_eq!(plan.is_atomic, is_atomic);
    assert_eq!(plan.commands.len(), 5);
    assert_eq!(find(server, &place, doc! {}), original);

    let report = apply(&store, &place, &changes).unwrap();
    assert_eq!((report.applied, report.failure), (5, None));
    let changed = find(server, &place, doc! {});
    let decimal: mongodb::bson::Decimal128 = "1.5".parse().unwrap();
    let expected = [
        doc! { "_id": 1, "name": null, "tags": [1, 2], "x": {} },
        doc! { "_id": 2, "tags": [], "a.b": 1, "$c": "$name" },
        doc! { "_id": 9, "size": decimal },
    ];
    assert_eq!(changed[..3], expected);
    assert_eq!(changed.len(), 4);
    assert!(changed[3].get_object_id("_id").is_ok());

    let undone = apply(&store, &place, &report.undo).unwrap();
    assert_eq!((undone.applied, undone.failure), (5, None));
    assert_eq!(find(server, &place, doc! {}), original);
    // The undo of the undo performs the changes again, with the same identifiers.
    apply(&store, &place, &undone.undo).unwrap();
    assert_eq!(find(server, &place, doc! {}), changed);
}

#[test]
#[ignore = "needs a server, see docs/development.md"]
fn of_mongo_have_an_undo() {
    apply_every_change(&single(), false);
    apply_every_change(&group(), true);
}

#[test]
#[ignore = "needs a server, see docs/development.md"]
fn of_mongo_ignore_the_place_of_the_identifier() {
    let server = single();
    let place = create(&server, "of_identifiers");
    let original = find(&server, &place, doc! {});
    let store = server.open();
    let shown = read(&store, &place);
    let moved = r#"{"name": "n1", "size": 1, "_id": 1, "tags": [1, 2]}"#;
    let report = apply(&store, &place, &[replace(&shown[0], moved)]).unwrap();
    assert_eq!((report.applied, report.failure), (1, None));
    assert_eq!(find(&server, &place, doc! {}), original);
}

#[test]
#[ignore = "needs a server, see docs/development.md"]
fn of_mongo_stop_at_a_failure() {
    let database = "of_failures";
    let changes = |place: &Place, store: &DataStore| {
        let shown = read(store, place);
        [
            replace(&shown[0], r#"{"_id": 1, "name": "changed"}"#),
            insert(r#"{"_id": 2}"#),
            DocumentChange::Delete(shown[2].clone()),
        ]
    };
    let server = single();
    let place = create(&server, database);
    let original = find(&server, &place, doc! {});
    let store = server.open();
    let report = apply(&store, &place, &changes(&place, &store)).unwrap();
    assert_eq!(report.applied, 1);
    let Some(Error::Server(failure)) = report.failure else {
        panic!("the server accepted a second document with the same identifier");
    };
    assert_eq!(failure.code, "11000");
    assert_eq!(find(&server, &place, doc! {}).len(), 3);
    apply(&store, &place, &report.undo).unwrap();
    assert_eq!(find(&server, &place, doc! {}), original);

    let server = group();
    let place = create(&server, database);
    let store = server.open();
    let error = apply(&store, &place, &changes(&place, &store)).unwrap_err();
    assert!(matches!(error, Error::Server(error) if error.code == "11000"));
    assert_eq!(find(&server, &place, doc! {}), original);
}

fn detect_other_changes(server: &Mongo) {
    let database = "of_conflicts";
    let other = |id: i32, change: Fields| {
        let update = doc! { "q": { "_id": id }, "u": change };
        let answer = server.run(database, doc! { "update": "items", "updates": [update] });
        assert_eq!(answer.get_i32("nModified").unwrap(), 1);
    };
    let place = create(server, database);
    let store = server.open();
    let shown = read(&store, &place);
    let conflict = |change: DocumentChange, id: i32| {
        let before = find(server, &place, doc! {});
        let error = apply(&store, &place, &[change]).unwrap_err();
        assert_eq!(error, Error::Conflict(format!("the document {id}")));
        assert_eq!(find(server, &place, doc! {}), before);
    };
    let renamed = |number: usize, name: &str| {
        let size = number + 1;
        let after = format!(r#"{{"_id": {size}, "name": {name}, "size": {size}, "tags": [1, 2]}}"#);
        replace(&shown[number], &after)
    };
    // Another client changed the same field.
    other(1, doc! { "$set": { "name": "N1" } });
    conflict(renamed(0, "\"mine\""), 1);
    // A field with the value `null` is not a missing field.
    other(1, doc! { "$unset": { "name": "" } });
    conflict(renamed(0, "\"mine\""), 1);
    // Another client changed a different field, and both changes stay.
    other(2, doc! { "$set": { "size": 20 } });
    assert_eq!(
        apply(&store, &place, &[renamed(1, "null")])
            .unwrap()
            .applied,
        1
    );
    let found = find(server, &place, doc! { "_id": 2 });
    assert_eq!(
        found,
        [doc! { "_id": 2, "name": null, "size": 20, "tags": [1, 2] }]
    );
    // The user did not see the new content of a document that the change removes.
    other(3, doc! { "$set": { "size": 30 } });
    conflict(DocumentChange::Delete(shown[2].clone()), 3);
    // A replacement compares the complete document.
    conflict(
        replace(&shown[2], r#"{"_id": 3, "tags": [], "name": "n3"}"#),
        3,
    );
    // An element of a list is not the list.
    let tagged = read(&store, &place);
    other(3, doc! { "$set": { "tags": [[1, 2], 3] } });
    let after = r#"{"_id": 3, "name": "n3", "size": 30, "tags": 1}"#;
    conflict(replace(&tagged[2], after), 3);
    // The document does not exist any more.
    let delete = doc! { "q": { "_id": 3 }, "limit": 1 };
    server.run(database, doc! { "delete": "items", "deletes": [delete] });
    conflict(DocumentChange::Delete(tagged[2].clone()), 3);
    // Two users cannot add the same field.
    let shown = read(&store, &place);
    other(2, doc! { "$set": { "added": null } });
    let after = r#"{"_id": 2, "name": null, "size": 20, "tags": [1, 2], "added": 1}"#;
    conflict(replace(&shown[1], after), 2);
}

#[test]
#[ignore = "needs a server, see docs/development.md"]
fn of_mongo_keep_the_work_of_other_users() {
    detect_other_changes(&single());
    detect_other_changes(&group());

    // A transaction of another client holds the document.
    let server = group();
    let database = "of_transactions";
    let place = create(&server, database);
    let store = server.open();
    let shown = read(&store, &place);
    let session = change_in_transaction(&server, database, 2);
    let changes = [
        replace(
            &shown[0],
            r#"{"_id": 1, "name": "x", "size": 1, "tags": [1, 2]}"#,
        ),
        replace(
            &shown[1],
            r#"{"_id": 2, "name": "x", "size": 2, "tags": [1, 2]}"#,
        ),
    ];
    let error = apply(&store, &place, &changes).unwrap_err();
    assert_eq!(error, Error::Conflict("the document 2".to_owned()));
    server.abort(session);
    assert_eq!(apply(&store, &place, &changes).unwrap().applied, 2);
}

#[test]
#[ignore = "needs a server, see docs/development.md"]
fn of_mongo_follow_the_rules_of_the_place() {
    let server = single();
    let database = "of_rules";
    let items = create(&server, database);
    let store = server.open();
    let documents = store.documents().unwrap();
    // A collection that ignores the case still has different contents.
    let collation = doc! { "locale": "en", "strength": 1 };
    server.run(database, doc! { "create": "words", "collation": collation });
    let content = doc! { "_id": "a", "word": "Word" };
    server.run(
        database,
        doc! { "insert": "words", "documents": [&content] },
    );
    let words = collection(database, "words");
    let mut shown = read(&store, &words).remove(0);
    shown.value = data(r#"{"_id": "a", "word": "word"}"#);
    let change = replace(&shown, r#"{"_id": "a", "word": "x"}"#);
    let error = apply(&store, &words, &[change]).unwrap_err();
    assert_eq!(error, Error::Conflict("the document \"a\"".to_owned()));

    server.run(
        database,
        doc! { "create": "names", "viewOn": "items", "pipeline": [] },
    );
    let view = Place::new(PlaceKind::View, [database, "names"]);
    assert_eq!(read(&store, &view), read(&store, &items));
    let change = [insert(r#"{"a": 1}"#)];
    // The server would choose the identifier, and Yorozu could not undo the change.
    let before = find(&server, &items, doc! {});
    for error in [
        documents.plan(&items, &change).unwrap_err(),
        apply(&store, &items, &change).unwrap_err(),
    ] {
        assert!(error.to_string().contains("no field _id"), "{error}");
    }
    assert_eq!(find(&server, &items, doc! {}), before);
    let change = [insert_new(&store, r#"{"a": 1}"#)];
    assert!(matches!(
        documents.plan(&view, &change),
        Err(Error::NotPossible(_))
    ));
    assert!(matches!(
        apply(&store, &view, &change),
        Err(Error::NotPossible(_))
    ));

    let series = doc! { "timeField": "at" };
    server.run(database, doc! { "create": "heat", "timeseries": series });
    let heat = Place::new(PlaceKind::TimeSeries, [database, "heat"]);
    let report = apply(
        &store,
        &heat,
        &[insert_new(
            &store,
            r#"{"at": ISODate("2026-01-01"), "t": 20}"#,
        )],
    );
    let report = report.unwrap();
    assert_eq!((report.applied, report.undo), (1, Vec::new()));
    let measurement = read(&store, &heat);
    assert_eq!(measurement.len(), 1);
    let delete = [DocumentChange::Delete(measurement[0].clone())];
    assert!(matches!(
        documents.plan(&heat, &delete),
        Err(Error::NotPossible(_))
    ));

    // A validation of the server rejects a document.
    let validator = doc! { "a": { "$type": "string" } };
    server.run(
        database,
        doc! { "create": "strict", "validator": validator },
    );
    let strict = collection(database, "strict");
    let error = apply(&store, &strict, &change).unwrap_err();
    assert!(matches!(error, Error::Server(error) if error.code == "121"));

    let mut profile = server.profile();
    profile.is_protected = true;
    let store = super::server::try_open(profile).unwrap();
    assert_eq!(
        apply(&store, &items, &change).unwrap_err(),
        Error::Protected
    );
}

#[test]
#[ignore = "needs a server, see docs/development.md"]
fn of_mongo_stop_after_a_cancellation() {
    let server = group();
    let database = "of_stopped_changes";
    let place = create(&server, database);
    let store = server.open();
    let shown = read(&store, &place);
    let original = find(&server, &place, doc! {});
    // Another client changed the document in a transaction, so the change waits.
    let session = change_in_transaction(&server, database, 2);
    let change = [DocumentChange::Delete(shown[1].clone())];
    let documents = store.documents().unwrap();
    let permit = store.permit().unwrap();
    let control = Control::default();
    thread::scope(|scope| {
        let running = scope.spawn(|| documents.apply(&place, &change, permit, &control));
        wait_until(|| open_operations(&server, database) > 0);
        let start = Instant::now();
        control.cancel();
        assert_eq!(running.join().unwrap().unwrap_err(), Error::Canceled);
        assert!(start.elapsed() < SHORT);
        assert_eq!(open_operations(&server, database), 0);
    });
    server.abort(session);
    assert_eq!(find(&server, &place, doc! {}), original);
    assert_eq!(apply(&store, &place, &change).unwrap().applied, 1);
}

/// Changes a document in a transaction of another client, and does not end the
/// transaction.
fn change_in_transaction(server: &Mongo, database: &str, id: i32) -> ClientSession {
    let update = doc! { "q": { "_id": id }, "u": { "$set": { "size": 7 } } };
    server.begin(database, doc! { "update": "items", "updates": [update] })
}
