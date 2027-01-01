use std::sync::atomic::{AtomicUsize, Ordering::SeqCst};

use jiff::{SignedDuration, Timestamp};

use super::{
    super::{
        Permit,
        api::Api,
        failure::Rejection,
        request::{Message, Read, Write},
    },
    *,
};
use crate::Access;

const CHANGE: &str = "TransactWriteItems";

fn api(host: &Host) -> Api {
    Api::open(host.context.clone(), &Control::default()).unwrap()
}

fn change() -> Write {
    Write::transaction(&[&json!({"Put": {}})], Permit(())).unwrap()
}

/// Sends a message that started some time ago.
fn send(
    host: &Host,
    message: &Message,
    age: SignedDuration,
) -> Result<Value, Result<Rejection, Error>> {
    let start = Timestamp::now() - age;
    let result = api(host).run(&Control::default(), Access::Write, async |work| {
        work.send(message, start).await
    });
    result.map_err(Err)?.map_err(Ok)
}

/// Starts a server that refuses the first request with one of the answers.
fn refusing_once(first: fn() -> Answer, operation: &'static str) -> Host {
    let count = AtomicUsize::new(0);
    let answer = move |request: &Received| match request.operation.as_str() {
        "ListTables" => ok(json!({"TableNames": []})),
        name if name == operation && count.fetch_add(1, SeqCst) == 0 => first(),
        _ => ok(json!({})),
    };
    Host::start_with(Password::text("s3cret"), answer).unwrap()
}

#[test]
fn an_old_change_does_not_start_again() {
    let refusals: [fn() -> Answer; 4] = [
        || Answer::Close,
        || Answer::Json(500, json!({"__type": "a#InternalServerError"})),
        || failed("ThrottlingException"),
        || failed("ExpiredTokenException"),
    ];
    for (index, first) in refusals.into_iter().enumerate() {
        let host = refusing_once(first, CHANGE);
        let error = send(&host, change().message(), SignedDuration::from_mins(6)).unwrap_err();
        // The server certainly did not perform the change after the last two answers.
        match index {
            0 | 1 => assert!(matches!(error, Err(Error::ConnectionLost(_))), "{error:?}"),
            _ => assert!(error.is_ok(), "{error:?}"),
        }
        assert_eq!(host.requests(CHANGE).len(), 1, "{index}");

        let host = refusing_once(first, CHANGE);
        send(&host, change().message(), SignedDuration::from_mins(4)).unwrap();
        assert_eq!(host.requests(CHANGE).len(), 2, "{index}");

        // A second read has no effect on the data.
        let host = refusing_once(first, "DescribeTable");
        let read = Read::table("orders");
        send(&host, read.message(), SignedDuration::from_mins(6)).unwrap();
        assert_eq!(host.requests("DescribeTable").len(), 2, "{index}");
    }
}

#[test]
fn a_deletion_starts_again_only_at_once() {
    // A new attribute after the comparison gets lost, so the last copy follows soon.
    let deletion = [&json!({"Put": {}}), &json!({"Delete": {}})];
    let deletion = Write::transaction(&deletion, Permit(())).unwrap();
    for (age, copies) in [(5, 2), (15, 1)] {
        let host = refusing_once(|| Answer::Close, CHANGE);
        let result = send(&host, deletion.message(), SignedDuration::from_secs(age));
        assert_eq!(result.is_ok(), copies == 2, "{result:?}");
        assert_eq!(host.requests(CHANGE).len(), copies);
    }
}

#[test]
fn an_answer_is_an_object() {
    for body in [json!([]), json!("ok"), json!(1), Value::Null] {
        let answer = body.clone();
        let host = Host::start_with(Password::text("s3cret"), move |request| {
            ok(match request.operation.as_str() {
                "ListTables" => json!({"TableNames": []}),
                _ => answer.clone(),
            })
        })
        .unwrap();
        let control = Control::default();
        let documents = host.store.documents().unwrap();
        for error in [
            documents.count(&orders(), "", &control).unwrap_err(),
            host.store.structure(&orders(), &control).unwrap_err(),
        ] {
            assert!(
                matches!(&error, Error::NotPossible(text) if text.contains("cannot read the answer")),
                "{body}: {error:?}"
            );
        }
        let error = send(&host, change().message(), SignedDuration::ZERO).unwrap_err();
        assert!(
            matches!(error, Err(Error::Incomplete(_))),
            "{body}: {error:?}"
        );

        let answer = body.clone();
        let host = Host::start_with(Password::text("s3cret"), move |_| ok(answer.clone()));
        assert!(host.is_err(), "{body}");
    }
}

#[test]
fn an_explanation_contains_no_secret() {
    const KEY: &str = r#"{"Version": 1, "AccessKeyId": "ASIA1",
        "SecretAccessKey": "s3cret/+s3cret/+", "SessionToken": "t0ken/+t0ken/+=="}"#;
    const CANONICAL: &str = "The signature does not match.\n\n\
        The Canonical String for this request should have been\n\
        'POST\n/\n\nx-amz-security-token:t0ken/+t0ken/+==\n'";
    let host = Host::start_with(Password::text(KEY), |request| {
        let code = |code: &str| format!("com.amazon.coral.service#{code}");
        match request.operation.as_str() {
            "ListTables" => ok(json!({"TableNames": []})),
            "DescribeTable" => Answer::Json(
                400,
                json!({"__type": code("InvalidSignatureException"), "message": CANONICAL}),
            ),
            _ => Answer::Json(
                400,
                json!({"__type": code("TransactionCanceledException"),
                    "message": "No t0ken/+t0ken/+==, no s3cret/+s3cret/+",
                    "CancellationReasons": [{"Code": "ValidationError",
                        "Message": "Bad t0ken/+t0ken/+== and s3cret/+s3cret/+"}]}),
            ),
        }
    })
    .unwrap();
    let error = host.store.structure(&orders(), &Control::default());
    let expected = Error::Authentication("The signature does not match.".to_owned());
    assert_eq!(error.unwrap_err(), expected);

    let error = send(&host, change().message(), SignedDuration::ZERO).unwrap_err();
    let rejection = error.unwrap();
    assert_eq!(rejection.message, "No <hidden>, no <hidden>");
    assert_eq!(rejection.reasons[0].message, "Bad <hidden> and <hidden>");
}

#[test]
fn a_short_secret_hides_no_words() {
    const TEXT: &str = "Requested resource not found: Table: test-orders not found";
    // A server for tests accepts all secrets.
    let host = Host::start_with(Password::text("test"), |request| {
        match request.operation.as_str() {
            "ListTables" => ok(json!({"TableNames": []})),
            _ => Answer::Json(
                400,
                json!({"__type": "a#ResourceNotFoundException", "message": TEXT}),
            ),
        }
    })
    .unwrap();
    let error = send(&host, change().message(), SignedDuration::ZERO).unwrap_err();
    assert_eq!(error.unwrap().message, TEXT);
}
