//! Changes items.

use yorozu_core::{ChangeReport, Control, Data, DataStore, Document, DocumentChange, Error, Place};

use super::{TestServer, all, contents, find, index, parse, read, try_open};
use crate::servers::PASSWORD;

fn apply(
    store: &DataStore,
    place: &Place,
    changes: &[DocumentChange],
) -> Result<ChangeReport<DocumentChange>, Error> {
    let documents = store.documents().unwrap();
    documents.apply(place, changes, store.permit().unwrap(), &Control::default())
}

/// Applies the changes, and requires that all of them succeed.
fn apply_all(store: &DataStore, place: &Place, changes: &[DocumentChange]) -> Vec<DocumentChange> {
    let report = apply(store, place, changes).unwrap_or_else(|error| panic!("{error}"));
    assert_eq!((report.applied, &report.failure), (changes.len(), &None));
    report.undo
}

/// Returns the failure of changes that the server refuses because of the one at a position.
fn refusal(store: &DataStore, place: &Place, changes: &[DocumentChange], position: usize) -> Error {
    let report = apply(store, place, changes).unwrap_or_else(|error| panic!("{error}"));
    assert_eq!((report.applied, report.refused), (0, Some(position)));
    assert_eq!(report.undo, []);
    report.failure.unwrap()
}

pub(super) fn insert(store: &DataStore, place: &Place, item: Data) {
    let documents = store.documents().unwrap();
    let item = documents.settle(item, true).unwrap();
    apply_all(store, place, &[DocumentChange::Insert(item)]);
}

fn replace(before: &Document, after: &str) -> DocumentChange {
    DocumentChange::Replace {
        before: before.clone(),
        after: parse(after),
    }
}

#[test]
#[ignore = "needs a server, see docs/development.md"]
fn each_change_has_a_reversal() {
    let server = TestServer::shared();
    let place = server.create("changed");
    let store = server.open();
    // Words of the language and special characters need placeholders.
    let first = r#"{"id": "1", "a.b #:'\"": 1, "name": "x", "tags": StringSet(["b", "a"])}"#;
    let second = r#"{"id": "2", "data": Binary("AAH/"), "list": [1, {"x": null}], "status": ""}"#;
    for item in [first, second] {
        insert(&store, &place, parse(item));
    }
    let start = contents(&store, &place);
    let one = find(&store, &place, "1").unwrap();
    let two = find(&store, &place, "2").unwrap();
    let changes = [
        DocumentChange::Insert(parse(
            r#"{"id": "受注 №3", "count": 12345678901234567890.5}"#,
        )),
        replace(
            &one,
            r#"{"id": "1", "a.b #:'\"": 2, "order": {"by": ""}, "tags": StringSet(["a", "b"])}"#,
        ),
        DocumentChange::Delete(two),
    ];
    let plan = store.documents().unwrap().plan(&place, &changes).unwrap();
    assert!(plan.is_atomic);
    assert_eq!(plan.commands.len(), 3);
    let undo = apply_all(&store, &place, &changes);
    let changed = contents(&store, &place);
    assert_eq!(changed.len(), 2);
    assert!(
        changed
            .iter()
            .any(|item| item.contains("12345678901234567890.5"))
    );
    let one = find(&store, &place, "1").unwrap().value;
    assert_eq!(one.get("name"), None);
    assert_eq!(one.get("order"), Some(&parse(r#"{"by": ""}"#)));

    let redo = apply_all(&store, &place, &undo);
    assert_eq!(contents(&store, &place), start);
    apply_all(&store, &place, &redo);
    assert_eq!(contents(&store, &place), changed);
}

#[test]
#[ignore = "needs a server, see docs/development.md"]
fn a_conflict_changes_nothing() {
    let server = TestServer::shared();
    let place = server.create("conflicts");
    let store = server.open();
    for item in [r#"{"id": "1", "n": 1}"#, r#"{"id": "2", "n": 1}"#] {
        insert(&store, &place, parse(item));
    }
    let one = find(&store, &place, "1").unwrap();
    let two = find(&store, &place, "2").unwrap();
    // Another user changes the second item.
    server.put(
        "conflicts",
        r#"{"id": {"S": "2"}, "n": {"N": "1"}, "new": {"N": "5"}}"#,
    );
    let start = contents(&store, &place);
    let add = DocumentChange::Insert(parse(r#"{"id": "3"}"#));
    for late in [
        replace(&two, r#"{"id": "2", "n": 1, "new": 7}"#),
        replace(
            &Document {
                value: parse(r#"{"id": "2", "n": 0}"#),
                ..two.clone()
            },
            r#"{"id": "2", "n": 2}"#,
        ),
        replace(
            &Document {
                value: parse(r#"{"id": "2", "n": 0}"#),
                ..two.clone()
            },
            r#"{"id": "2"}"#,
        ),
    ] {
        let changes = [add.clone(), replace(&one, r#"{"id": "1", "n": 2}"#), late];
        let error = refusal(&store, &place, &changes, 2);
        assert_eq!(error, Error::Conflict(r#"the item {"id": "2"}"#.to_owned()));
        assert_eq!(contents(&store, &place), start);
    }
    // A change of another attribute does not disturb.
    apply_all(&store, &place, &[replace(&two, r#"{"id": "2", "n": 2}"#)]);
    let now = find(&store, &place, "2").unwrap();
    assert_eq!(now.value, parse(r#"{"id": "2", "n": 2, "new": 5}"#));
    let error = refusal(&store, &place, &[DocumentChange::Delete(two)], 0);
    assert!(matches!(error, Error::Conflict(_)), "{error:?}");

    apply_all(&store, &place, &[DocumentChange::Delete(now.clone())]);
    let start = contents(&store, &place);
    for gone in [
        replace(&now, r#"{"id": "2", "n": 3, "new": 5}"#),
        DocumentChange::Delete(now),
    ] {
        let error = refusal(&store, &place, &[add.clone(), gone], 1);
        assert!(matches!(error, Error::Conflict(_)), "{error:?}");
        assert_eq!(contents(&store, &place), start);
    }
    let again = DocumentChange::Insert(one.value);
    let error = refusal(&store, &place, &[add, again], 1);
    assert!(error.to_string().contains("already contains"), "{error}");
    assert_eq!(contents(&store, &place), start);
}

#[test]
#[ignore = "needs a server, see docs/development.md"]
fn a_deletion_keeps_the_new_attributes_of_another_user() {
    let server = TestServer::shared();
    let place = server.create("extended");
    let store = server.open();
    insert(&store, &place, parse(r#"{"id": "1"}"#));
    insert(&store, &place, parse(r#"{"id": "2", "n": 1}"#));
    let one = find(&store, &place, "1").unwrap();
    let two = find(&store, &place, "2").unwrap();
    let new = DocumentChange::Insert(parse(r#"{"id": "3", "n": 1}"#));
    let undo = apply_all(&store, &place, &[new]);
    // Another user adds an attribute to two of the items.
    server.put(
        "extended",
        r#"{"id": {"S": "2"}, "n": {"N": "1"}, "new": {"S": "x"}}"#,
    );
    server.put(
        "extended",
        r#"{"id": {"S": "3"}, "n": {"N": "1"}, "new": {"S": "x"}}"#,
    );
    let start = contents(&store, &place);
    let deletions = [
        DocumentChange::Delete(one.clone()),
        DocumentChange::Delete(two),
    ];
    for (changes, position, id) in [(&deletions[..], 1, "2"), (&undo, 0, "3")] {
        let error = refusal(&store, &place, changes, position);
        let expected = format!(r#"the item {{"id": "{id}"}}"#);
        assert_eq!(error, Error::Conflict(expected));
        assert_eq!(contents(&store, &place), start);
    }
    // The user sees the current version, and deletes it.
    let two = find(&store, &place, "2").unwrap();
    let deletions = [DocumentChange::Delete(one), DocumentChange::Delete(two)];
    apply_all(&store, &place, &deletions);
    assert_eq!(contents(&store, &place).len(), 1);
}

#[test]
#[ignore = "needs a server, see docs/development.md"]
fn many_changes_need_several_requests() {
    let server = TestServer::shared();
    let place = server.create("batches");
    let store = server.open();
    let documents = store.documents().unwrap();
    let changes: Vec<DocumentChange> = (0..101)
        .map(|id| DocumentChange::Insert(parse(&format!(r#"{{"id": "{id}"}}"#))))
        .collect();
    assert!(!documents.plan(&place, &changes).unwrap().is_atomic);
    let undo = apply_all(&store, &place, &changes);
    assert_eq!(documents.count(&place, "", &Control::default()), Ok(101));

    // One request cannot delete an item and add it again.
    let item = find(&store, &place, "7").unwrap();
    let renewed = parse(r#"{"id": "7", "n": 1}"#);
    let twice = [
        DocumentChange::Delete(item),
        DocumentChange::Insert(renewed.clone()),
    ];
    assert!(!documents.plan(&place, &twice).unwrap().is_atomic);
    let back = apply_all(&store, &place, &twice);
    assert_eq!(find(&store, &place, "7").unwrap().value, renewed);
    apply_all(&store, &place, &back);
    apply_all(&store, &place, &undo);
    assert!(read(&store, &place, &all()).is_empty());
}

#[test]
#[ignore = "needs a server, see docs/development.md"]
fn a_later_request_keeps_the_earlier_ones() {
    let server = TestServer::shared();
    let place = server.create("parts");
    let store = server.open();
    insert(&store, &place, parse(r#"{"id": "101", "n": 1}"#));
    let start = contents(&store, &place);
    let changes: Vec<DocumentChange> = (0..103)
        .map(|id| DocumentChange::Insert(parse(&format!(r#"{{"id": "{id}"}}"#))))
        .collect();
    let report = apply(&store, &place, &changes).unwrap();
    // The first request has 100 changes, and the second one fails completely.
    assert_eq!((report.applied, report.refused), (100, Some(101)));
    let error = report.failure.unwrap().to_string();
    assert!(
        error.contains(r#"already contains the item {"id": "101"}"#),
        "{error}"
    );
    assert_eq!(contents(&store, &place).len(), 101);
    assert_eq!(report.undo.len(), 100);
    apply_all(&store, &place, &report.undo);
    assert_eq!(contents(&store, &place), start);
}

#[test]
#[ignore = "needs a server, see docs/development.md"]
fn a_protected_connection_cannot_change_items() {
    let server = TestServer::shared();
    let place = server.create("protected");
    let mut profile = server.profile(|_| {});
    profile.is_protected = true;
    let store = try_open(profile, PASSWORD).unwrap();
    assert!(matches!(store.permit(), Err(Error::Protected)));
    assert!(read(&store, &place, &all()).is_empty());

    let store = server.open();
    let change = [DocumentChange::Insert(parse(r#"{"id": "1"}"#))];
    let error = apply(&store, &index("protected", "x"), &change).unwrap_err();
    assert!(
        error.to_string().contains("Open the table protected"),
        "{error}"
    );
}
