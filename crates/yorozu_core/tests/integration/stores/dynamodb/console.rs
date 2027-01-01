//! The statements and the operations of the user.

use yorozu_core::{Access, Control, Data, DataStore, Error, Reply};

use super::{TestServer, contents, parse, table};

const LIMIT: usize = 100;

/// Runs one command. A protected store gives no permission.
fn try_run(store: &DataStore, text: &str, limit: usize) -> Result<Vec<Reply>, Error> {
    let console = store.console();
    let commands = console.plan(text, 0..text.len());
    assert_eq!(commands.len(), 1, "{text}");
    let mut replies = Vec::new();
    let permit = store.permit().ok();
    let on_reply = &mut |reply| replies.push(reply);
    let control = Control::default();
    console.run(&commands[0], None, limit, permit, &control, on_reply)?;
    Ok(replies)
}

fn run(store: &DataStore, text: &str) -> Vec<Reply> {
    try_run(store, text, LIMIT).unwrap_or_else(|error| panic!("{text}: {error}"))
}

/// Returns all items of a result in the order of their texts, and checks the message about their
/// number.
fn items(store: &DataStore, text: &str) -> Vec<String> {
    let mut replies = run(store, text);
    let Some(Reply::Message(message)) = replies.pop() else {
        panic!("{text}: the result has no message");
    };
    let items = replies.into_iter().flat_map(|reply| match reply {
        Reply::Documents(items) => items,
        other => panic!("{text}: {other:?}"),
    });
    let mut items: Vec<String> = items.map(|item| item.to_text()).collect();
    items.sort_unstable();
    let noun = if items.len() == 1 { "item" } else { "items" };
    let start = format!("{} {noun}", items.len());
    assert!(message.starts_with(&start), "{text}: {message}");
    items
}

/// Returns the only value of a result.
fn value(store: &DataStore, text: &str) -> Data {
    match run(store, text).as_slice() {
        [Reply::Value(value)] => value.clone(),
        other => panic!("{text}: {other:?}"),
    }
}

fn message(text: &str) -> [Reply; 1] {
    [Reply::Message(text.to_owned())]
}

#[test]
#[ignore = "needs a server, see docs/development.md"]
fn each_statement_has_its_result() {
    let server = TestServer::shared();
    let place = server.create("stated");
    let store = server.open();
    for id in ["1", "2"] {
        let text = format!(
            "-- a new item\nINSERT INTO \"stated\" /* ; */ VALUE {{'id': '{id}', 'name': 'a;b'}}"
        );
        assert_eq!(run(&store, &text), message("Inserted 1 item."));
    }
    assert_eq!(
        items(&store, "SELECT * FROM \"stated\" -- all"),
        [
            r#"{"id": "1", "name": "a;b"}"#,
            r#"{"id": "2", "name": "a;b"}"#
        ]
    );
    assert_eq!(
        items(&store, "select * from \"stated\" where \"name\" = 'c'"),
        Vec::<String>::new()
    );
    let text = "UPDATE \"stated\" SET \"name\" = 'c' WHERE \"id\" = '1'";
    assert_eq!(run(&store, text), message("Updated 1 item."));
    let expected = [r#"{"id": "1", "name": "c"}"#];
    assert_eq!(
        items(&store, "SELECT * FROM \"stated\" WHERE \"name\" = 'c'"),
        expected
    );
    let text = "DELETE FROM \"stated\" WHERE \"id\" = '2'";
    assert_eq!(
        run(&store, text),
        message("Deleted the item, if the table contained it.")
    );
    assert_eq!(contents(&store, &place), expected);

    let error = try_run(&store, "SELECT * FROM \"absent\"", LIMIT).unwrap_err();
    let Error::Server(error) = error else {
        panic!("{error:?} is no message of the server");
    };
    assert_eq!(error.code, "ResourceNotFoundException");
}

#[test]
#[ignore = "needs a server, see docs/development.md"]
fn each_operation_has_its_result() {
    let server = TestServer::shared();
    let place = server.create("operated");
    let store = server.open();
    // The definition of a table creates a copy of it.
    let structure = store.structure(&place, &Control::default()).unwrap();
    let definition = structure.definition.unwrap();
    let copy = definition.replace("\"operated\"", "\"operated-copy\"");
    let created = value(&store, &copy);
    let name = created.get("TableDescription").unwrap().get("TableName");
    assert_eq!(name, Some(&Data::text("operated-copy")));
    let Some(Data::Array(names)) = value(&store, "listtables").get("TableNames").cloned() else {
        panic!("the answer has no names");
    };
    assert!(names.contains(&Data::text("operated-copy")), "{names:?}");

    for table in ["operated", "operated-copy"] {
        let text = format!(
            "PutItem {{\"TableName\": \"{table}\", -- one\n\"Item\": {{\"id\": {{\"S\": \"--1\"}}, \
             \"a\": {{\"NS\": [\"1\"]}}}}}};"
        );
        assert_eq!(run(&store, &text), message("Done."));
    }
    let item = r#"{"id": "--1", "a": NumberSet([1])}"#;
    for text in [
        r#"Scan {"TableName": "operated"}"#,
        r#"Query {"TableName": "operated", "KeyConditionExpression": "id = :id",
            "ExpressionAttributeValues": {":id": {"S": "--1"}}}"#,
        r#"GetItem {"TableName": "operated", "Key": {"id": {"S": "--1"}}}"#,
    ] {
        assert_eq!(items(&store, text), [item], "{text}");
    }
    let text = r#"BatchGetItem {"RequestItems": {"operated": {"Keys": [{"id": {"S": "--1"}}]},
        "operated-copy": {"Keys": [{"id": {"S": "--1"}}]}}}"#;
    assert_eq!(items(&store, text), [item, item]);
    let text = r#"TransactWriteItems {"TransactItems": [
        {"Delete": {"TableName": "operated", "Key": {"id": {"S": "--1"}}}}]}"#;
    let commands = store.console().plan(text, 0..0);
    assert_eq!(
        commands[0].danger.as_deref(),
        Some("The request deletes 1 item.")
    );
    run(&store, text);
    assert!(contents(&store, &place).is_empty());

    let setting = value(
        &store,
        r#"UpdateTimeToLive {"TableName": "operated", "TimeToLiveSpecification":
            {"Enabled": true, "AttributeName": "end"}}"#,
    );
    assert!(setting.get("TimeToLiveSpecification").is_some());
    value(&store, r#"DeleteTable {"TableName": "operated-copy"}"#);
    let text = r#"DescribeTable {"TableName": "operated-copy"}"#;
    let error = try_run(&store, text, LIMIT).unwrap_err();
    assert!(matches!(error, Error::Server(_)), "{error:?}");
}

#[test]
#[ignore = "needs a server, see docs/development.md"]
fn a_scan_reads_all_parts_until_the_limit() {
    let server = TestServer::shared();
    server.create("parts");
    // One answer of the server has at most 1 MB.
    let long = "x".repeat(300_000);
    for id in 0..5 {
        let item = format!(r#"{{"id": {{"S": "{id}"}}, "a": {{"S": "{long}"}}}}"#);
        server.put("parts", &item);
    }
    let store = server.open();
    assert_eq!(items(&store, r#"Scan {"TableName": "parts"}"#).len(), 5);
    let replies = try_run(&store, r#"Scan {"TableName": "parts"}"#, 4).unwrap();
    assert!(replies.contains(&Reply::Truncated));
    let replies = run(&store, r#"Scan {"TableName": "parts", "Limit": 2}"#);
    let [
        Reply::Documents(items),
        Reply::Value(mark),
        Reply::Message(_),
    ] = replies.as_slice()
    else {
        panic!("the result has other parts");
    };
    assert_eq!(items.len(), 2);
    assert!(mark.get("LastEvaluatedKey").is_some(), "{mark:?}");
}

#[test]
#[ignore = "needs a server, see docs/development.md"]
fn a_protected_connection_runs_only_reads() {
    let server = TestServer::shared();
    let place = server.create("guarded");
    server.put("guarded", r#"{"id": {"S": "1"}}"#);
    let store = server.open();
    store.set_allows_changes(false);
    for text in [
        "INSERT INTO \"guarded\" VALUE {'id': '2'}",
        "/* SELECT */ DELETE FROM \"guarded\" WHERE \"id\" = '1'",
        r#"DeleteItem {"TableName": "guarded", "Key": {"id": {"S": "1"}}}"#,
        r#"DeleteTable {"TableName": "guarded"}"#,
        r#"ExecuteStatement {"Statement": "DELETE FROM \"guarded\" WHERE \"id\" = '1'"}"#,
    ] {
        let access = store.console().plan(text, 0..0)[0].access;
        assert_eq!(access, Access::Write, "{text}");
        assert_eq!(try_run(&store, text, LIMIT), Err(Error::Protected));
    }
    let expected = [r#"{"id": "1"}"#];
    assert_eq!(contents(&store, &place), expected);
    assert_eq!(items(&store, "SELECT * FROM \"guarded\""), expected);
    let description = value(&store, r#"DescribeTable {"TableName": "guarded"}"#);
    let name = description.get("Table").unwrap().get("TableName");
    assert_eq!(name, Some(&parse("'guarded'")));

    // The names of the region help to write the next statement.
    store.places(None, &Control::default()).unwrap();
    let found = store.console().suggest("SELECT * FROM guar", 18, None);
    assert_eq!(found.candidates[0].insert, "\"guarded\"");
    assert_eq!(table("guarded"), place);
}
