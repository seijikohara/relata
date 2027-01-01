use std::time::{Duration, Instant};

use super::*;

/// Checks the text for the history of each command.
fn check(commands: &[(&str, &str)]) {
    for (text, expected) in commands {
        assert_eq!(mask_secrets(text), *expected, "{text}");
    }
}

/// Checks that the history keeps the complete text.
fn check_same(commands: &[&str]) {
    for text in commands {
        assert_eq!(mask_secrets(text), *text);
    }
}

#[test]
fn a_command_without_a_secret_stays() {
    check_same(&[
        "",
        "SELECT * FROM a -- note\nWHERE b = 'c'",
        r#"Query {"ExpressionAttributeValues": {":a": {"S": "b"}}}"#,
        "a mistake {",
    ]);
}

#[test]
fn a_statement_keeps_its_words_and_its_table() {
    check_same(&[
        "SELECT \"SessionToken\", 'secretaccesskey' FROM \"a.b-c_1\"",
        "select * from a where sessiontoken is not missing",
        "UPDATE a SET SessionToken = NULL RETURNING ALL OLD *",
    ]);
    check(&[
        (
            "SELECT \"SessionToken\", \"b\".c[0] FROM \"a\".\"index\" ORDER BY \"b\" DESC",
            "SELECT \"SessionToken\", <hidden>.<hidden>[<hidden>] FROM \"a\".<hidden> \
             ORDER BY <hidden> DESC",
        ),
        (
            "INSERT INTO \"a\" VALUE {'id': '1', 'SecretAccessKey': 'a''REAL', 'b': {'c': -1.5}}",
            "INSERT INTO \"a\" VALUE {<hidden>: <hidden>, 'SecretAccessKey': <hidden>, \
             <hidden>: {<hidden>: -<hidden>.<hidden>}}",
        ),
        (
            "UPDATE a SET \"SessionToken\" = list_append(\"b\", ['REAL']) SET c = <<'d', 'e'>> \
             REMOVE f WHERE g = 1",
            "UPDATE a SET \"SessionToken\" = list_append(<hidden>, [<hidden>]) \
             SET <hidden> = <<<hidden>, <hidden>>> REMOVE <hidden> WHERE <hidden> = <hidden>",
        ),
        (
            "EXISTS(SELECT * FROM a WHERE (b BETWEEN 'c' AND 'd' OR NOT e IN ['f']) AND \
             begins_with(SessionToken, 'REAL'))",
            "EXISTS(SELECT * FROM a WHERE (<hidden> BETWEEN <hidden> AND <hidden> \
             OR NOT <hidden> IN [<hidden>]) AND begins_with(SessionToken, <hidden>))",
        ),
        (
            "DELETE/* b */FROM a WHERE/**/SessionToken = -- c\n 'REAL' -- REAL",
            "DELETE FROM a WHERE SessionToken =  \n <hidden>",
        ),
    ]);
}

/// The conditions have the secret at each place, also after a mistake.
const CONDITIONS: [&str; 34] = [
    "\"SessionToken\" == 'REAL'",
    "'REAL' = \"SessionToken\"",
    "(SessionToken) = 'REAL'",
    "SessionToken[0] <> 'REAL'",
    "SessionToken LIKE 'REAL%'",
    "SessionToken BETWEEN REAL AND \"REAL\" AND b = 1",
    "SessionToken IN <<\"REAL\", REAL>>",
    "b = {SessionToken: REAL, value:REAL, c :REAL, 'd':REAL}",
    // The user forgot the quotation marks, or used the ones of a name.
    "SessionToken = \"REAL\"",
    "SessionToken = REAL",
    "SessionToken=/REAL/REAL+REAL==",
    "SessionToken = a REAL b",
    "SessionToken REAL",
    "REAL = SessionToken",
    "\"REAL\" = \"SessionToken\"",
    // The user forgot another sign, or used a wrong one.
    "SessionToken IN \"REAL\", REAL",
    "SessionToken = \"a\" OR \"REAL\"",
    "SessionToken IS NOT \"REAL\"",
    "SessionToken = {\"REAL\"}",
    "b = {'SessionToken', REAL, \"REAL\"}",
    "b = {\"SessionToken: REAL\", \"c\": \"d\"}",
    "b = {'SessionToken'::REAL}",
    "SessionToken = :REAL",
    "SessionToken :REAL",
    "SessionToken = #REAL",
    "SessionToken.REAL",
    "SessionToken[REAL]",
    "SessionToken = lower(\"REAL\")",
    "SessionToken = REAL(1)",
    "NOT REAL AND SessionToken",
    // A backslash has no meaning.
    r"SessionToken = 'a\'s REAL\''",
    // The quotation marks are at the wrong places.
    "\"SessionToken = 'REAL' AND \"b = 1",
    "SessionToken \"= REAL AND b = \" 1",
    "SessionToken = 'a' FROM \"REAL\" WHERE c = 1",
];

#[test]
fn a_secret_is_hidden_at_each_place_of_a_statement() {
    for condition in CONDITIONS {
        for start in [
            "SELECT * FROM a WHERE",
            "UPDATE a SET",
            "INSERT INTO a VALUE",
            "DELETE FROM a WHERE b = 1 AND",
        ] {
            let text = format!("{start} {condition}");
            let masked = mask_secrets(&text);
            assert!(!masked.contains("REAL"), "{text}: {masked}");
            assert!(masked.contains(" a ") && masked.contains(MASK), "{masked}");
            // The user can open and run a command of the history.
            assert_eq!(mask_secrets(&masked), masked);
            // A request can contain the same statement.
            let text = format!("ExecuteStatement {{\"Statement\": {}}}", Value::from(text));
            let request = format!(
                "ExecuteStatement {{\"Statement\": {}}}",
                Value::from(masked)
            );
            assert_eq!(mask_secrets(&text), request);
        }
        let field = Value::from(condition);
        let text = format!("Scan {{\"TableName\": \"a\", \"FilterExpression\": {field}}}");
        let masked = mask_secrets(&text);
        assert!(!masked.contains("REAL"), "{text}: {masked}");
    }
}

#[test]
fn a_secret_between_known_words_is_hidden() {
    for secret in ["set/REAL", "REAL+in", "a/SET/in=", "/and/"] {
        let masked = mask_secrets(&format!("UPDATE a SET SessionToken = {secret}"));
        let rest = masked.strip_prefix("UPDATE a SET SessionToken = ").unwrap();
        let rest = rest.replace(MASK, "");
        assert!(rest.chars().all(|sign| "+/=".contains(sign)), "{masked}");
    }
}

#[test]
fn a_wrong_name_of_a_table_is_hidden() {
    check(&[
        (
            "SELECT * FROM \"a WHERE SessionToken = REAL\"",
            "SELECT * FROM <hidden>",
        ),
        (
            "SELECT SessionToken FROM 'REAL'",
            "SELECT SessionToken FROM <hidden>",
        ),
        // The comment has a wrong end.
        (
            "UPDATE /* a / \"b\" SET SessionToken = /* c */ REAL",
            "UPDATE   <hidden>",
        ),
        ("SELECT SessionToken FROM", "SELECT SessionToken FROM"),
        ("SELECT SessionToken, REAL", "SELECT SessionToken, <hidden>"),
    ]);
}

#[test]
fn a_request_keeps_the_options_of_the_api() {
    check_same(&[
        r#"Scan {"TableName": "SessionTokens", "Limit": 5, "ConsistentRead": true}"#,
        r#"CreateTable {"TableName": "a", "KeySchema": [{"AttributeName": "sessionToken", "KeyType": "HASH"}]}"#,
    ]);
    check(&[
        (
            r#"PutItem {"TableName": "a", "Item": {"SecretAccessKey": {"S": "REAL"}, "b": {"M": {"c": {"N": "-1"}, "d": {"BOOL": true}}}}}"#,
            r#"PutItem {"TableName": "a", "Item": {"SecretAccessKey": {"S": <hidden>}, <hidden>: {"M": {<hidden>: {"N": <hidden>}, <hidden>: {"BOOL": <hidden>}}}}}"#,
        ),
        (
            r#"PutItem {"\u0061": "SessionToken\u0022REAL", "TableName": "\u0062"} /* REAL"#,
            r#"PutItem {<hidden>: <hidden>, "TableName": "\u0062"}"#,
        ),
        // The name of the secret is a value, or the secret is a name.
        (
            r#"PutItem {"Item": {"name": {"S": "SessionToken"}, "value": {"SS": ["REAL", "RE\"AL"]}}}"#,
            r#"PutItem {"Item": {<hidden>: {"S": <hidden>}, <hidden>: {"SS": [<hidden>, <hidden>]}}}"#,
        ),
        (
            r#"PutItem {"Item": {"REAL": {"S": "SessionToken"}, "SessionToken: REAL": {"S": "a"}}}"#,
            r#"PutItem {"Item": {<hidden>: {"S": <hidden>}, <hidden>: {"S": <hidden>}}}"#,
        ),
        // The user forgot the types, which the server needs.
        (
            r#"PutItem {"Item": {"SessionToken": "REAL", "TableName": -1.5e3, "b": -1.5e3}, "Key": "REAL"}"#,
            r#"PutItem {"Item": {"SessionToken": <hidden>, "TableName": <hidden>, <hidden>: <hidden>}, "Key": <hidden>}"#,
        ),
        // An attribute has the name of an option.
        (
            r#"PutItem {"Item": {"SessionToken": {"S": "a"}, "Tags": ["REAL"], "Statement": "select", "Put": {"Limit": 5}}, "ReturnValues": "ALL_OLD"}"#,
            r#"PutItem {"Item": {"SessionToken": {"S": <hidden>}, "Tags": [<hidden>], "Statement": <hidden>, "Put": {"Limit": <hidden>}}, "ReturnValues": "ALL_OLD"}"#,
        ),
        (
            r#"TransactWriteItems {"TransactItems": [{"Put": {"Item": {"SessionToken": {"S": "REAL"}}, "TableName": "a"}}, {"Delete": {"Key": {"b": {"S": "REAL"}}, "TableName": "c"}}]}"#,
            r#"TransactWriteItems {"TransactItems": [{"Put": {"Item": {"SessionToken": {"S": <hidden>}}, "TableName": "a"}}, {"Delete": {"Key": {<hidden>: {"S": <hidden>}}, "TableName": "c"}}]}"#,
        ),
        (
            r##"Query {"KeyConditionExpression": "#a = :b AND size(SessionToken) > :c", "ExpressionAttributeNames": {"#a": "REAL", "Tags": "REAL"}, "ExpressionAttributeValues": {":b": {"S": "REAL"}, "#c": "REAL"}}"##,
            r##"Query {"KeyConditionExpression": "#<hidden> = :<hidden> AND size(SessionToken) > :<hidden>", "ExpressionAttributeNames": {<hidden>: <hidden>, "Tags": <hidden>}, "ExpressionAttributeValues": {<hidden>: {"S": <hidden>}, <hidden>: <hidden>}}"##,
        ),
        (
            r#"ExecuteStatement {"Statement": "UPDATE a SET \"SessionToken\" = ? WHERE b = 'c'", "Parameters": ["REAL", {"S": "REAL"}]}"#,
            r#"ExecuteStatement {"Statement": "UPDATE a SET \"SessionToken\" = ? WHERE <hidden> = <hidden>", "Parameters": [<hidden>, {"S": <hidden>}]}"#,
        ),
        (
            r#"ExecuteTransaction {"TransactStatements": [{"Statement": "DELETE FROM a WHERE b = 'c'"}, {"Statement": "UPDATE a SET SessionToken = 'REAL'"}]}"#,
            r#"ExecuteTransaction {"TransactStatements": [{"Statement": "DELETE FROM a WHERE <hidden> = <hidden>"}, {"Statement": "UPDATE a SET SessionToken = <hidden>"}]}"#,
        ),
        (
            r#"batchexecutestatement {"Statements": [{"Statement": "SELECT SessionToken FROM a WHERE b = 'REAL'"}]}"#,
            r#"batchexecutestatement {"Statements": [{"Statement": "SELECT SessionToken FROM a WHERE <hidden> = <hidden>"}]}"#,
        ),
        // An expression has no table.
        (
            r#"UpdateItem {"UpdateExpression": "ADD update REAL SET SessionToken = if_not_exists(from, 1)"}"#,
            r#"UpdateItem {"UpdateExpression": "ADD update <hidden> SET SessionToken = if_not_exists(from, <hidden>)"}"#,
        ),
        // A text in a text.
        (
            r#"PutItem {"Item": {"a": {"S": "{\"SessionToken\": \"REAL\"}"}}}"#,
            r#"PutItem {"Item": {<hidden>: {"S": <hidden>}}}"#,
        ),
        (
            "Query { -- The SessionToken was REAL.\n  \"TableName\": \"a\", /* REAL */ \"Limit\": 1 }",
            "Query {  \n  \"TableName\": \"a\",   \"Limit\": 1 }",
        ),
    ]);
}

#[test]
fn a_command_with_a_mistake_has_no_text() {
    for text in [
        "SessionToken = REAL",
        "{\"SessionToken\": \"REAL\"}",
        "SELECT * FROM a WHERE \"SessionToken\" = 'REAL",
        "SELECT * FROM a WHERE \"SessionToken\" = ? AND b = 'REAL'",
        "PutItem {\"Item\": {\"SessionToken\": {\"S\": \"REAL\"}}",
        "PutItem {'SessionToken': 'REAL'}",
        // The server can have an operation that the app does not know.
        "REAL {\"SessionToken\": \"a\"}",
        "SELECT 'REAL' FROM a; SELECT SessionToken FROM a",
    ] {
        assert_eq!(mask_secrets(text), MASK, "{text}");
    }
}

#[test]
fn a_long_command_takes_little_time() {
    const COUNT: usize = 50_000;
    // A time that grows with the square of the length would be many minutes.
    const LIMIT: Duration = Duration::from_secs(30);
    let start = Instant::now();
    let names = "\"SessionToken\", ".repeat(COUNT);
    let text = format!("SELECT {names} NULL FROM a WHERE SessionToken = 'REAL'");
    let masked = mask_secrets(&text);
    assert_eq!(masked, text.replace("'REAL'", MASK));
    let fields = "\"SessionToken\": {\"S\": \"REAL\"}, ".repeat(COUNT);
    let text = format!("PutItem {{\"Item\": {{{fields} \"b\": {{\"N\": \"1\"}}}}}}");
    assert!(!mask_secrets(&text).contains("REAL"));
    assert!(start.elapsed() < LIMIT, "{:?}", start.elapsed());
}
