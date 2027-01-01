use super::*;
use crate::{Access, Reply, ServerError};

fn run_with(host: &Host, text: &str, limit: usize) -> Result<Vec<Reply>, Error> {
    let console = host.store.console();
    let commands = console.plan(text, 0..text.len());
    assert_eq!(commands.len(), 1, "{text}");
    let mut replies = Vec::new();
    let permit = host.store.permit().ok();
    let on_reply = &mut |reply| replies.push(reply);
    let control = Control::default();
    console.run(&commands[0], None, limit, permit, &control, on_reply)?;
    Ok(replies)
}

fn run(host: &Host, text: &str) -> Vec<Reply> {
    run_with(host, text, 100).unwrap_or_else(|error| panic!("{text}: {error}"))
}

fn documents(text: &str) -> Reply {
    match Data::parse(text).unwrap() {
        Data::Array(documents) => Reply::Documents(documents),
        other => panic!("{other:?} is no list"),
    }
}

fn message(text: &str) -> Reply {
    Reply::Message(text.to_owned())
}

fn value(text: &str) -> Reply {
    Reply::Value(Data::parse(text).unwrap())
}

fn units(units: f64) -> Value {
    json!({"TableName": "orders", "CapacityUnits": units})
}

/// Returns three answers of a statement. The second one has no item.
fn in_parts(request: &Received) -> Answer {
    ok(match request.body["NextToken"].as_str() {
        None => {
            json!({"Items": items(&["1", "2"]), "NextToken": "a", "ConsumedCapacity": units(0.5)})
        }
        Some("a") => json!({"Items": [], "NextToken": "b", "ConsumedCapacity": units(128.0)}),
        _ => json!({"Items": items(&["3"]), "ConsumedCapacity": units(0.5)}),
    })
}

#[test]
fn a_selection_continues_until_its_end() {
    let host = Host::start(in_parts);
    assert_eq!(
        run(&host, "SELECT * /* all */ FROM \"orders\" -- x"),
        [
            documents("[{id: '1'}, {id: '2'}]"),
            documents("[{id: '3'}]"),
            message("3 items. The statement used 129 read units."),
        ]
    );
    let requests = host.requests("ExecuteStatement");
    assert_eq!(requests.len(), 3);
    for request in &requests {
        assert_eq!(request.body["Statement"], "SELECT *   FROM \"orders\"");
        assert_eq!(request.body["ReturnConsumedCapacity"], "TOTAL");
    }
    assert_eq!(requests[2].body["NextToken"], "b");
}

#[test]
fn a_selection_stops_at_the_limit() {
    let host = Host::start(in_parts);
    for (limit, expected, count) in [
        (1, vec![documents("[{id: '1'}]"), Reply::Truncated], 1),
        // The mark of the server tells that more items can follow.
        (
            2,
            vec![documents("[{id: '1'}, {id: '2'}]"), Reply::Truncated],
            1,
        ),
    ] {
        let before = host.requests("ExecuteStatement").len();
        let replies = run_with(&host, "SELECT * FROM orders", limit).unwrap();
        assert_eq!(replies[..2], expected);
        let noun = if limit == 1 { "item" } else { "items" };
        let text = format!("{limit} {noun}. The statement used 0.5 read units.");
        assert_eq!(replies[2..], [message(&text)]);
        let requests = host.requests("ExecuteStatement").len() - before;
        assert_eq!(requests, count);
    }
    // The complete result fits exactly.
    let replies = run_with(&host, "SELECT * FROM orders", 3).unwrap();
    assert!(!replies.contains(&Reply::Truncated), "{replies:?}");
}

#[test]
fn a_scan_continues_only_without_a_limit() {
    let host = Host::start(|request| {
        let after = request.body["ExclusiveStartKey"]["id"]["S"].as_str();
        ok(match (request.body["Select"] == "COUNT", after) {
            (true, None) => json!({"Count": 1200, "LastEvaluatedKey": {"id": {"S": "9"}}}),
            (true, _) => json!({"Count": 5}),
            (_, None) => json!({"Items": items(&["1"]), "Count": 1,
                "LastEvaluatedKey": {"id": {"S": "1"}}, "ConsumedCapacity": units(1.0)}),
            _ => json!({"Items": items(&["2"]), "Count": 1}),
        })
    });
    assert_eq!(
        run(&host, r#"Scan {"TableName": "orders"}"#),
        [
            documents("[{id: '1'}]"),
            documents("[{id: '2'}]"),
            message("2 items. The request used 1 read unit."),
        ]
    );
    assert_eq!(
        run(
            &host,
            r#"query {"TableName": "orders", "Limit": 1, "ReturnConsumedCapacity": "NONE"}"#
        ),
        [
            documents("[{id: '1'}]"),
            value("{LastEvaluatedKey: {id: {S: '1'}}}"),
            message("1 item. The request used 1 read unit."),
        ]
    );
    let requests = host.requests("Query");
    assert_eq!(requests.len(), 1);
    assert_eq!(requests[0].body["ReturnConsumedCapacity"], "NONE");
    // The limit is about items, and the answers have none.
    let text = r#"Scan {"TableName": "orders", "Select": "COUNT"}"#;
    assert_eq!(
        run_with(&host, text, 10).unwrap(),
        [message("1,205 items.")]
    );
}

#[test]
fn a_batch_continues_with_the_missing_keys() {
    let host = Host::start(|request| {
        let keys = &request.body["RequestItems"];
        ok(match keys.get("users") {
            Some(_) => json!({
                "Responses": {"orders": items(&["1"]), "users": items(&["7"])},
                "UnprocessedKeys": {"orders": {"Keys": [{"id": {"S": "2"}}]}},
                "ConsumedCapacity": [units(0.5), units(0.5)],
            }),
            None => json!({"Responses": {"orders": items(&["2"])}, "UnprocessedKeys": {},
                "ConsumedCapacity": [units(0.5)]}),
        })
    });
    let text = r#"BatchGetItem {"RequestItems": {"orders": {"Keys": []}, "users": {"Keys": []}}}"#;
    assert_eq!(
        run(&host, text),
        [
            documents("[{id: '1'}]"),
            documents("[{id: '7'}]"),
            documents("[{id: '2'}]"),
            message("3 items: 2 from orders, 1 from users. The request used 1.5 read units."),
        ]
    );
    let request = host.requests("BatchGetItem").pop().unwrap();
    assert_eq!(
        request.body["RequestItems"]["orders"]["Keys"][0]["id"]["S"],
        "2"
    );
}

#[test]
fn an_item_has_its_key_first() {
    let host = Host::start(|request| {
        let item = json!({"a": {"SS": ["x"]}, "id": {"S": "1"}});
        ok(match request.body["Key"]["id"]["S"].as_str() {
            Some("1") => json!({ "Item": item }),
            _ => json!({}),
        })
    });
    let get = |id: &str| {
        let key = format!(r#"{{"id": {{"S": "{id}"}}}}"#);
        run(
            &host,
            &format!(r#"GetItem {{"TableName": "orders", "Key": {key}}}"#),
        )
    };
    assert_eq!(
        get("1"),
        [
            documents("[{id: '1', a: StringSet(['x'])}]"),
            message("1 item.")
        ]
    );
    assert_eq!(get("2"), [documents("[]"), message("0 items.")]);
    // The items teach the names for the suggestions.
    let console = host.store.console();
    let found = console.suggest("SELECT  FROM orders", 7, None);
    let found: Vec<_> = found.candidates.iter().map(|item| &item.insert).collect();
    assert_eq!(found[..2], [r#""id""#, r#""a""#]);
}

#[test]
fn a_change_has_a_message() {
    let host = Host::start(|request| {
        let statement = request.body["Statement"].as_str().unwrap_or_default();
        ok(
            match statement.contains("RETURNING") && !statement.contains("absent") {
                true => json!({"Items": items(&["1"])}),
                false => json!({"Items": []}),
            },
        )
    });
    let returned = documents("[{id: '1'}]");
    for (text, expected) in [
        (
            "INSERT INTO orders VALUE {'id': '1'}",
            vec![message("Inserted 1 item.")],
        ),
        (
            "update orders SET a = 1 WHERE id = '1'",
            vec![message("Updated 1 item.")],
        ),
        (
            "UPDATE orders SET a = 1 WHERE id = '1' RETURNING ALL NEW *",
            vec![returned.clone(), message("Updated 1 item.")],
        ),
        (
            "DELETE FROM orders WHERE id = '1' RETURNING ALL OLD *",
            vec![returned.clone(), message("Deleted 1 item.")],
        ),
        (
            "DELETE FROM orders WHERE id = 'absent' RETURNING ALL OLD *",
            vec![message("Deleted 0 items.")],
        ),
        (
            "DELETE FROM orders WHERE id = '1'",
            vec![message("Deleted the item, if the table contained it.")],
        ),
        (
            r#"ExecuteStatement {"Statement": "UPDATE orders SET a = ? WHERE id = '1'"}"#,
            vec![message("Updated 1 item.")],
        ),
    ] {
        assert_eq!(run(&host, text), expected, "{text}");
    }
}

#[test]
fn another_operation_shows_its_answer() {
    let host = Host::start(|request| {
        ok(match request.operation.as_str() {
            "PutItem" => json!({}),
            _ => json!({"Table": {"ItemCount": 1, "Rate": 1.50}}),
        })
    });
    assert_eq!(run(&host, "PutItem {}"), [message("Done.")]);
    assert_eq!(
        run(&host, "UpdateTable {\"TableName\": \"orders\"}"),
        [value("{Table: {ItemCount: 1, Rate: 1.5}}")]
    );
    assert_eq!(
        run(&host, "listtables"),
        [value("{TableNames: ['orders']}")]
    );
}

#[test]
fn a_protected_connection_sends_no_change() {
    let host = Host::start(|_| ok(json!({"Items": []})));
    host.store.set_allows_changes(false);
    let count = || lock(&host.log).len();
    let before = count();
    for text in [
        "INSERT INTO orders VALUE {'id': '1'}",
        "UPDATE orders SET a = 1 WHERE id = '1'",
        "DELETE FROM orders WHERE id = '1'",
        "EXISTS(SELECT * FROM orders)",
        "/* SELECT */ DELETE FROM orders WHERE id = '1'",
        "-- SELECT * FROM orders\nDELETE FROM orders WHERE id = '1'",
        "PutItem {\"TableName\": \"orders\"}",
        "DeleteTable {\"TableName\": \"orders\"}",
        "DeleteTable /* ListTables */ {\"TableName\": \"orders\"}",
        "DescribeAndDelete {}",
        "TransactWriteItems {\"TransactItems\": []}",
        "ExecuteStatement {\"Statement\": \"DELETE FROM orders WHERE id = '1'\"}",
        "ExecuteStatement {\"Statement\": \"SELECT * FROM orders; DELETE FROM orders\"}",
        "ExecuteStatement {\"Statement\": \"-- SELECT\\nDELETE FROM orders\"}",
        "ExecuteStatement {\"Statement\": \"SELECT 1\", \"Statement\": \"DELETE FROM orders\"}",
        "BatchExecuteStatement {\"Statements\": [{\"Statement\": \"SELECT 1\"}]}",
        "ExecuteTransaction {\"TransactStatements\": []}",
    ] {
        assert_eq!(run_with(&host, text, 10), Err(Error::Protected), "{text}");
    }
    // The access of the caller does not decide.
    let console = host.store.console();
    let mut command = console.plan("DeleteTable {}", 0..14).remove(0);
    assert_eq!(command.access, Access::Write);
    command.access = Access::Read;
    let result = console.run(&command, None, 10, None, &Control::default(), &mut |_| {});
    assert_eq!(result, Err(Error::Protected));
    assert_eq!(count(), before, "{:?}", lock(&host.log));
    // A read still works.
    run(
        &host,
        "SELECT * FROM orders WHERE id = 'x; DELETE FROM orders'",
    );
    assert_eq!(host.requests("ExecuteStatement").len(), 1);
}

#[test]
fn a_mistake_has_its_position() {
    let host = Host::start(|_| {
        let message = "Statement wasn't well formed, can't be processed: Unexpected word at line \
                       2, column 3";
        let kind = "com.amazon.coral.validate#ValidationException";
        Answer::Json(400, json!({"__type": kind, "message": message}))
    });
    let text = "SELECT * /* é\n */ FROM orders -- é\né WHER a";
    let Err(Error::Server(ServerError { position, line, .. })) = run_with(&host, text, 10) else {
        panic!("the statement has no error of the server");
    };
    let expected = text.chars().position(|character| character == 'H').unwrap() - 1;
    assert_eq!((position, line), (Some(expected), Some(2)));
    // The body of an operation is not the text of the user.
    let text = "ExecuteStatement {\"Statement\": \"SELECT a\"}";
    let Err(Error::Server(error)) = run_with(&host, text, 10) else {
        panic!("the operation has no error of the server");
    };
    assert_eq!((error.position, error.line), (None, None));
    // Yorozu finds the mistake without the server.
    let before = host.requests("ExecuteStatement").len();
    let error = run_with(&host, "SELECT 'a", 10).unwrap_err();
    assert!(matches!(error, Error::Syntax(_)), "{error:?}");
    assert_eq!(host.requests("ExecuteStatement").len(), before);
}

#[test]
fn a_failed_condition_has_the_text_of_the_server() {
    let host = Host::start(|_| failed("ConditionalCheckFailedException"));
    let text = "UPDATE orders SET a = 1 WHERE id = '1' AND b = 2";
    let Err(Error::Server(error)) = run_with(&host, text, 10) else {
        panic!("the statement has no error of the server");
    };
    assert_eq!(error.code, "ConditionalCheckFailedException");
    assert_eq!(error.message, "The reason.");
}

#[test]
fn a_change_starts_again_only_with_an_identifier() {
    let host = Host::start(|_| Answer::Close);
    for (text, operation, count) in [
        ("DELETE FROM orders WHERE id = '1'", "ExecuteStatement", 1),
        (
            "TransactWriteItems {\"TransactItems\": []}",
            "TransactWriteItems",
            1,
        ),
        ("SELECT * FROM orders", "ExecuteStatement", 1 + 2),
        (
            "TransactWriteItems {\"ClientRequestToken\": \"a\"}",
            "TransactWriteItems",
            1 + 2,
        ),
    ] {
        let error = run_with(&host, text, 10).unwrap_err();
        assert!(
            matches!(error, Error::ConnectionLost(_)),
            "{text}: {error:?}"
        );
        assert_eq!(host.requests(operation).len(), count, "{text}");
    }
}

#[test]
fn a_cancellation_ends_a_long_selection() {
    let host = Host::start(|request| {
        if request.body["NextToken"] == "b" {
            thread::sleep(Duration::from_secs(10));
        }
        in_parts(request)
    });
    let control = Control::default();
    let work = thread::spawn({
        let (store, control) = (host.store.clone(), control.clone());
        move || {
            let text = "SELECT * FROM orders";
            let command = store.console().plan(text, 0..0).remove(0);
            let on_reply = &mut |_| {};
            store
                .console()
                .run(&command, None, 10, None, &control, on_reply)
        }
    });
    while host.requests("ExecuteStatement").len() < 3 {
        thread::sleep(PAUSE);
    }
    control.cancel();
    assert_eq!(work.join().unwrap(), Err(Error::Canceled));
}
