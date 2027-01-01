use std::sync::{
    atomic::{AtomicUsize, Ordering::SeqCst},
    mpsc,
};

use super::*;
use crate::{ChangeReport, DocumentChange};

const OPERATION: &str = "TransactWriteItems";
const COMPARISON: &str = "BatchGetItem";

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

/// Starts a server without the items of the deletions. The function answers the changes.
fn changing(answer: impl Fn(&Received) -> Answer + Send + Sync + 'static) -> Host {
    changing_with(|_| ok(json!({"Responses": {}})), answer)
}

/// Starts a server that also answers the comparison before a deletion.
fn changing_with(
    compare: impl Fn(&Received) -> Answer + Send + Sync + 'static,
    answer: impl Fn(&Received) -> Answer + Send + Sync + 'static,
) -> Host {
    Host::start(move |request| match request.operation.as_str() {
        COMPARISON => compare(request),
        _ => answer(request),
    })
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

/// Returns the failure of a change that the server refused before it performed any other one.
fn refusal(result: Result<ChangeReport<DocumentChange>, Error>, position: usize) -> Error {
    let report = result.unwrap();
    assert_eq!((report.applied, report.refused), (0, Some(position)));
    assert_eq!(report.undo, []);
    report.failure.unwrap()
}

fn token(request: &Received) -> String {
    let token = request.body["ClientRequestToken"].as_str();
    token.unwrap().to_owned()
}

#[test]
fn a_failed_condition_names_the_item() {
    let host = changing(|request| {
        let changes = request.body["TransactItems"].as_array().unwrap();
        match changes[1].get("Put") {
            Some(_) => canceled(&["None", "ConditionalCheckFailed"]),
            None => canceled(&["None", "ConditionalCheckFailed", "ConditionalCheckFailed"]),
        }
    });
    let control = Control::default();
    let error = refusal(
        apply(&host, &[insert(1), delete(2), delete(3)], &control),
        1,
    );
    assert_eq!(error, Error::Conflict(r#"the item {"id": "2"}"#.to_owned()));
    let error = refusal(apply(&host, &[insert(1), insert(2)], &control), 1);
    assert!(
        error
            .to_string()
            .starts_with(r#"The table already contains the item {"id": "2"}."#),
        "{error}"
    );
}

#[test]
fn another_reason_names_the_item_too() {
    let host = changing(|_| canceled(&["None", "ValidationError"]));
    let changes = [insert(1), insert(2)];
    let error = refusal(apply(&host, &changes, &Control::default()), 1);
    assert_eq!(
        error.to_string(),
        "The reason (ValidationError)\nThe reason belongs to the item {\"id\": \"2\"}."
    );
}

#[test]
fn a_failure_without_reasons_belongs_to_no_change() {
    let host = changing(|_| failed("AccessDeniedException"));
    let changes: Vec<DocumentChange> = (0..101).map(insert).collect();
    let report = apply(&host, &changes, &Control::default()).unwrap();
    assert_eq!((report.applied, report.refused), (0, None));
    assert_eq!(report.undo, []);
    assert!(matches!(report.failure, Some(Error::Server(_))));
    let error = apply(&host, &changes[..2], &Control::default()).unwrap_err();
    assert_eq!(report.failure, Some(error));
}

/// Starts a server with another answer for one operation.
fn answering(operation: &'static str, answer: fn() -> Answer) -> Host {
    let answer = move |request: &Received| match request.operation.as_str() {
        name if name == operation => answer(),
        "ListTables" => ok(json!({"TableNames": ["orders"]})),
        "DescribeTable" => ok(json!({"Table": table("orders")})),
        _ => ok(json!({})),
    };
    Host::start_with(Password::text("s3cret"), answer).unwrap()
}

#[test]
fn a_missing_table_refuses_no_single_change() {
    let host = answering("DescribeTable", || failed("ResourceNotFoundException"));
    let changes: Vec<DocumentChange> = (0..101).map(insert).collect();
    let report = apply(&host, &changes, &Control::default()).unwrap();
    assert_eq!((report.applied, report.refused), (0, None));
    assert_eq!(report.undo, []);
    assert!(matches!(report.failure, Some(Error::Server(_))));
    assert!(host.requests(OPERATION).is_empty());
}

#[test]
fn a_lost_connection_before_the_changes_leaves_no_doubt() {
    for operation in ["DescribeTable", COMPARISON] {
        let host = answering(operation, || Answer::Close);
        let result = apply(&host, &[delete(1)], &Control::default());
        let error = result.map_or_else(|error| error, |report| report.failure.unwrap());
        assert!(matches!(error, Error::Connect { .. }), "{error:?}");
        assert!(host.requests(OPERATION).is_empty());
    }
}

#[test]
fn a_later_request_can_fail() {
    let count = AtomicUsize::new(0);
    let host = changing(move |_| match count.fetch_add(1, SeqCst) {
        0 => ok(json!({})),
        _ => canceled(&["None", "ConditionalCheckFailed"]),
    });
    let changes: Vec<DocumentChange> = (0..102).map(delete).collect();
    let report = apply(&host, &changes, &Control::default()).unwrap();
    assert_eq!((report.applied, report.refused), (100, Some(101)));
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
        let host = changing(move |_| match count.fetch_add(1, SeqCst) {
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
    let host = changing(|_| Answer::Close);
    let error = apply(&host, &[insert(1)], &Control::default()).unwrap_err();
    assert!(matches!(error, Error::ConnectionLost(_)), "{error:?}");
    assert_eq!(host.requests(OPERATION).len(), 2);

    // The server can have performed the first request, and the last answer does not tell it.
    let second = |answer: fn() -> Answer| {
        let count = AtomicUsize::new(0);
        let host = changing(move |_| match count.fetch_add(1, SeqCst) {
            0 => Answer::Close,
            _ => answer(),
        });
        apply(&host, &[insert(1)], &Control::default())
    };
    let answers: [fn() -> Answer; 4] = [
        || failed("ThrottlingException"),
        || failed("AccessDeniedException"),
        // Another server between the Mac and DynamoDB answers.
        || Answer::Json(403, json!({"message": "No"})),
        || Answer::Json(407, json!("No")),
    ];
    for answer in answers {
        let error = second(answer).unwrap_err();
        assert!(matches!(error, Error::ConnectionLost(_)), "{error:?}");
    }
    // The server knows the identifier of a request that it performed, so the refusal is certain.
    let error = refusal(second(|| canceled(&["ConditionalCheckFailed"])), 0);
    assert!(matches!(error, Error::NotPossible(_)), "{error:?}");

    // The server refused all requests.
    let host = changing(|_| failed("ThrottlingException"));
    let error = apply(&host, &[insert(1)], &Control::default()).unwrap_err();
    assert!(matches!(error, Error::Server(_)), "{error:?}");
}

#[test]
fn a_canceled_change_waits_for_its_answer() {
    let (sender, receiver) = mpsc::channel();
    let receiver = Mutex::new(receiver);
    let host = changing(move |_| {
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

#[test]
fn a_deletion_keeps_the_new_attributes_of_another_user() {
    let host = changing_with(
        |_| {
            // The order of the answer is not the order of the request.
            ok(json!({"Responses": {"orders": [
                {"id": {"S": "3"}, "a": {"N": "1"}, "new": {"S": "x"}},
                {"id": {"S": "2"}, "a": {"N": "1"}, "new": {"S": "x"}},
                {"id": {"S": "1"}, "a": {"N": "9"}},
            ]}}))
        },
        |_| ok(json!({})),
    );
    let changes = [insert(7), delete(1), delete(2), delete(3)];
    let error = refusal(apply(&host, &changes, &Control::default()), 2);
    assert_eq!(error, Error::Conflict(r#"the item {"id": "2"}"#.to_owned()));
    assert!(host.requests(OPERATION).is_empty());
    let requests = host.requests(COMPARISON);
    assert_eq!(requests.len(), 1);
    assert_eq!(
        requests[0].body["RequestItems"],
        json!({"orders": {"ConsistentRead": true, "Keys": items(&["1", "2", "3"])}})
    );
}

#[test]
fn the_reversal_of_an_insertion_keeps_new_attributes() {
    let host = Host::start_with(Password::text("s3cret"), |request| {
        match request.operation.as_str() {
            "DescribeTable" => {
                let mut table = table("orders");
                table["AttributeDefinitions"][0]["AttributeType"] = "N".into();
                ok(json!({"Table": table}))
            }
            // The server writes each number in one form.
            COMPARISON => ok(json!({"Responses": {"orders": [
                {"id": {"N": "100"}, "new": {"S": "x"}}]}})),
            _ => ok(json!({})),
        }
    })
    .unwrap();
    let change = DocumentChange::Insert(Data::parse("{id: 1e2}").unwrap());
    let report = apply(&host, &[change], &Control::default()).unwrap();
    assert_eq!((report.applied, &report.failure), (1, &None));
    assert!(host.requests(COMPARISON).is_empty());
    let error = refusal(apply(&host, &report.undo, &Control::default()), 0);
    assert!(matches!(error, Error::Conflict(_)), "{error:?}");
    assert_eq!(host.requests(OPERATION).len(), 1);
}

#[test]
fn a_comparison_reads_all_items() {
    let count = AtomicUsize::new(0);
    let host = changing_with(
        move |_| {
            ok(match count.fetch_add(1, SeqCst) {
                0 => json!({
                    "Responses": {"orders": [{"id": {"S": "1"}, "a": {"N": "1"}}]},
                    "UnprocessedKeys": {"orders": {"Keys": items(&["2"])}}
                }),
                _ => json!({
                    "Responses": {"orders": [{"id": {"S": "2"}, "new": {"N": "1"}}]},
                    "UnprocessedKeys": {}
                }),
            })
        },
        |_| ok(json!({})),
    );
    let error = refusal(
        apply(&host, &[delete(1), delete(2)], &Control::default()),
        1,
    );
    assert_eq!(error, Error::Conflict(r#"the item {"id": "2"}"#.to_owned()));
    let requests = host.requests(COMPARISON);
    assert_eq!(requests.len(), 2);
    assert_eq!(
        requests[1].body["RequestItems"],
        json!({"orders": {"ConsistentRead": true, "Keys": items(&["2"])}})
    );
}

#[test]
fn a_deletion_needs_the_comparison() {
    for answer in [
        || failed("AccessDeniedException"),
        || ok(json!({"Responses": {"orders": [{"id": {"S": "9"}}]}})),
    ] {
        let host = changing_with(move |_| answer(), |_| ok(json!({})));
        let error = apply(&host, &[delete(1)], &Control::default()).unwrap_err();
        assert!(
            matches!(error, Error::Server(_) | Error::NotPossible(_)),
            "{error:?}"
        );
        assert!(host.requests(OPERATION).is_empty());
    }
}

#[test]
fn a_position_counts_the_changes_without_a_request() {
    let host = changing(|_| canceled(&["None", "ConditionalCheckFailed"]));
    let same = DocumentChange::Replace {
        before: document("{id: '9'}"),
        after: Data::parse("{id: '9'}").unwrap(),
    };
    let changes = [same.clone(), insert(1), same.clone(), insert(2)];
    refusal(apply(&host, &changes, &Control::default()), 3);
    let report = apply(&host, &[same], &Control::default()).unwrap();
    assert_eq!((report.applied, report.failure), (1, None));
    assert_eq!(host.requests(OPERATION).len(), 1);
}

#[test]
fn a_request_has_one_result_for_all_its_changes() {
    let count = AtomicUsize::new(0);
    let host = changing(move |_| match count.fetch_add(1, SeqCst) {
        0 => ok(json!({})),
        _ => ok(json!([])),
    });
    let changes: Vec<DocumentChange> = (0..102).map(insert).collect();
    let report = apply(&host, &changes, &Control::default()).unwrap();
    assert!(
        matches!(report.failure, Some(Error::Unclear(_))),
        "{:?}",
        report.failure
    );
    assert_eq!((report.applied, report.refused), (100, None));
    assert_eq!(report.undo.len(), 100);
    // The first request has the same end.
    let report = apply(&host, &changes, &Control::default()).unwrap();
    assert!(
        matches!(report.failure, Some(Error::Unclear(_))),
        "{:?}",
        report.failure
    );
    assert_eq!((report.applied, report.refused), (0, None));
}

/// Applies changes, and cancels them during the request with a number. The server never answers
/// the request.
fn apply_without_an_end(
    changes: Vec<DocumentChange>,
    operation: &'static str,
    number: usize,
) -> Result<ChangeReport<DocumentChange>, Error> {
    let (sender, receiver) = mpsc::channel();
    let count = AtomicUsize::new(0);
    let sender = Mutex::new(sender);
    let host = Host::start(move |request| {
        if request.operation == operation && count.fetch_add(1, SeqCst) == number {
            lock(&sender).send(()).unwrap();
            thread::sleep(Duration::from_secs(60));
        }
        ok(json!({}))
    });
    let control = Control::default();
    thread::scope(|scope| {
        let work = scope.spawn(|| apply(&host, &changes, &control));
        receiver.recv().unwrap();
        control.cancel();
        work.join().unwrap()
    })
}

#[test]
fn a_missing_answer_keeps_the_earlier_results() {
    let changes = || (0..102).map(insert).collect::<Vec<_>>();
    thread::scope(|scope| {
        // Each of them waits until the end of the time for an answer.
        let later = scope.spawn(|| apply_without_an_end(changes(), OPERATION, 1));
        let first = scope.spawn(|| apply_without_an_end(changes(), OPERATION, 0));
        // The server did not receive the deletion.
        let compared = scope.spawn(|| apply_without_an_end(vec![delete(1)], COMPARISON, 0));
        for (work, applied) in [(later, 100), (first, 0)] {
            let report = work.join().unwrap().unwrap();
            assert!(
                matches!(report.failure, Some(Error::Unclear(_))),
                "{:?}",
                report.failure
            );
            assert_eq!((report.applied, report.refused), (applied, None));
            assert_eq!(report.undo.len(), applied);
        }
        let error = compared.join().unwrap().unwrap_err();
        assert_eq!(error, Error::Canceled);
    });
}
