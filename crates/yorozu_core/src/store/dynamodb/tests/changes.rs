use std::sync::{
    atomic::{AtomicUsize, Ordering::SeqCst},
    mpsc,
};

use super::*;
use crate::{ChangeReport, DocumentChange};

const OPERATION: &str = "TransactWriteItems";

fn apply(
    host: &Host,
    changes: &[DocumentChange],
    control: &Control,
) -> Result<ChangeReport<DocumentChange>, Error> {
    let documents = host.store.documents().unwrap();
    documents.apply(&orders(), changes, host.store.permit().unwrap(), control)
}

fn insert(id: usize) -> DocumentChange {
    DocumentChange::Insert(Data::parse(&format!("{{id: '{id}'}}")).unwrap())
}

fn delete(id: usize) -> DocumentChange {
    DocumentChange::Delete(document(&format!("{{id: '{id}', a: 1}}")))
}

/// The form of the documentation for a transaction that failed.
fn canceled(codes: &[&str]) -> Answer {
    let reasons: Vec<Value> = codes
        .iter()
        .map(|code| match *code {
            "None" => json!({"Code": "None"}),
            code => json!({"Code": code, "Message": "The reason"}),
        })
        .collect();
    Answer::Json(
        400,
        json!({
            "__type": "com.amazonaws.dynamodb.v20120810#TransactionCanceledException",
            "Message": "Transaction cancelled", "CancellationReasons": reasons
        }),
    )
}

fn token(request: &Received) -> String {
    let token = request.body["ClientRequestToken"].as_str();
    token.unwrap().to_owned()
}

#[test]
fn a_failed_condition_names_the_item() {
    let host = Host::start(|request| {
        let changes = request.body["TransactItems"].as_array().unwrap();
        match changes[1].get("Put") {
            Some(_) => canceled(&["None", "ConditionalCheckFailed"]),
            None => canceled(&["None", "ConditionalCheckFailed", "ConditionalCheckFailed"]),
        }
    });
    let control = Control::default();
    let error = apply(&host, &[insert(1), delete(2), delete(3)], &control).unwrap_err();
    assert_eq!(error, Error::Conflict(r#"the item {"id": "2"}"#.to_owned()));
    let error = apply(&host, &[insert(1), insert(2)], &control).unwrap_err();
    assert!(
        error
            .to_string()
            .starts_with(r#"The table already contains the item {"id": "2"}."#),
        "{error}"
    );
}

#[test]
fn another_reason_names_the_item_too() {
    let host = Host::start(|_| canceled(&["None", "ValidationError"]));
    let error = apply(&host, &[insert(1), insert(2)], &Control::default()).unwrap_err();
    assert_eq!(
        error.to_string(),
        "The reason (ValidationError)\nThe reason belongs to the item {\"id\": \"2\"}."
    );
}

#[test]
fn a_later_request_can_fail() {
    let count = AtomicUsize::new(0);
    let host = Host::start(move |_| match count.fetch_add(1, SeqCst) {
        0 => ok(json!({})),
        _ => canceled(&["None", "ConditionalCheckFailed"]),
    });
    let changes: Vec<DocumentChange> = (0..102).map(delete).collect();
    let report = apply(&host, &changes, &Control::default()).unwrap();
    assert_eq!(report.applied, 100);
    let expected = Error::Conflict(r#"the item {"id": "101"}"#.to_owned());
    assert_eq!(report.failure, Some(expected));
    assert_eq!(report.undo.len(), 100);
    let DocumentChange::Insert(item) = &report.undo[0] else {
        panic!("{:?} does not restore the item", report.undo[0]);
    };
    assert_eq!(item, &Data::parse("{id: '99', a: 1}").unwrap());
}

#[test]
fn a_repetition_has_the_same_identifier() {
    for first in [
        || Answer::Close,
        || Answer::Json(500, json!({"__type": "a#InternalServerError"})),
        || failed("ThrottlingException"),
        || canceled(&["TransactionConflict"]),
    ] {
        let count = AtomicUsize::new(0);
        let host = Host::start(move |_| match count.fetch_add(1, SeqCst) {
            0 => first(),
            _ => ok(json!({})),
        });
        let report = apply(&host, &[insert(1)], &Control::default()).unwrap();
        assert_eq!((report.applied, report.failure), (1, None));
        let requests = host.requests(OPERATION);
        assert_eq!(requests.len(), 2);
        assert_eq!(token(&requests[0]), token(&requests[1]));
        // Another change has another identifier.
        apply(&host, &[insert(1)], &Control::default()).unwrap();
        let last = host.requests(OPERATION).pop().unwrap();
        assert_ne!(token(&requests[0]), token(&last));
    }
}

#[test]
fn a_change_without_an_answer_has_an_open_result() {
    let host = Host::start(|_| Answer::Close);
    let error = apply(&host, &[insert(1)], &Control::default()).unwrap_err();
    assert!(matches!(error, Error::ConnectionLost(_)), "{error:?}");
    assert_eq!(host.requests(OPERATION).len(), 2);

    // The server can have performed the first request, and the last answer does not tell it.
    let count = AtomicUsize::new(0);
    let host = Host::start(move |_| match count.fetch_add(1, SeqCst) {
        0 => Answer::Close,
        _ => failed("ThrottlingException"),
    });
    let error = apply(&host, &[insert(1)], &Control::default()).unwrap_err();
    assert!(matches!(error, Error::ConnectionLost(_)), "{error:?}");

    // The server refused all requests.
    let host = Host::start(|_| failed("ThrottlingException"));
    let error = apply(&host, &[insert(1)], &Control::default()).unwrap_err();
    assert!(matches!(error, Error::Server(_)), "{error:?}");
}

#[test]
fn a_canceled_change_waits_for_its_answer() {
    let (sender, receiver) = mpsc::channel();
    let receiver = Mutex::new(receiver);
    let host = Host::start(move |_| {
        lock(&receiver).recv().unwrap();
        ok(json!({}))
    });
    let control = Control::default();
    let store = host.store.clone();
    let work = thread::spawn({
        let control = control.clone();
        move || {
            let changes: Vec<DocumentChange> = (0..101).map(insert).collect();
            let permit = store.permit().unwrap();
            let documents = store.documents().unwrap();
            documents.apply(&orders(), &changes, permit, &control)
        }
    });
    host.wait_for(OPERATION);
    control.cancel();
    sender.send(()).unwrap();
    let report = work.join().unwrap().unwrap();
    // The first request ended, and the second one did not start.
    assert_eq!(
        (report.applied, report.failure),
        (100, Some(Error::Canceled))
    );
    assert_eq!(report.undo.len(), 100);
    assert_eq!(host.requests(OPERATION).len(), 1);
}
