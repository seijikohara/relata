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
fn a_statement_keeps_its_names() {
    check_same(&[
        "SELECT \"SessionToken\", \"b\".\"c\"[0].\"d\" FROM \"a\".\"index\" ORDER BY \"b\" DESC",
        "select * from a where sessiontoken is not missing",
    ]);
    check(&[
        (
            "SELECT * FROM \"a\" WHERE \"b\" = 'c' AND \"SessionToken\" = 'REAL'",
            "SELECT * FROM \"a\" WHERE \"b\" = <hidden> AND \"SessionToken\" = <hidden>",
        ),
        (
            "INSERT INTO \"a\" VALUE {'id': '1', 'SecretAccessKey': 'a''REAL', 'b': {'c': -1.5}}",
            "INSERT INTO \"a\" VALUE {'id': <hidden>, 'SecretAccessKey': <hidden>, 'b': {'c': <hidden>}}",
        ),
        (
            "UPDATE a SET \"SessionToken\" = list_append(\"b\", ['REAL']) SET c = <<'d', 'e'>> REMOVE f \
             WHERE g = 1 RETURNING ALL OLD *",
            "UPDATE a SET \"SessionToken\" = list_append(\"b\", [<hidden>]) SET c = <<<hidden>, <hidden>>> REMOVE f \
             WHERE g = <hidden> RETURNING ALL OLD *",
        ),
        (
            "EXISTS(SELECT * FROM a WHERE (b BETWEEN 'c' AND 'd' OR NOT e IN ['f', 'g']) AND \
             begins_with(SessionToken, 'REAL'))",
            "EXISTS(SELECT * FROM a WHERE (b BETWEEN <hidden> AND <hidden> OR NOT e IN [<hidden>, <hidden>]) AND \
             begins_with(SessionToken, <hidden>))",
        ),
    ]);
}

#[test]
fn a_value_is_hidden_at_each_place_of_a_statement() {
    const START: &str = "SELECT * FROM a WHERE ";
    for (condition, expected) in [
        ("\"SessionToken\" == 'REAL'", "\"SessionToken\" == <hidden>"),
        ("'REAL' = \"SessionToken\"", "<hidden> = \"SessionToken\""),
        ("(SessionToken) = 'REAL'", "(SessionToken) = <hidden>"),
        ("SessionToken[0] <> 'REAL'", "SessionToken[0] <> <hidden>"),
        (
            "SessionToken LIKE 'REAL%'",
            "SessionToken <hidden> <hidden>",
        ),
        (
            "SessionToken /* a */ = -- b\n 'REAL'",
            "SessionToken   =  \n <hidden>",
        ),
        ("b = 'c' -- The SessionToken was REAL.\n", "b = <hidden>"),
        // The user forgot the quotation marks, or used the ones of a name.
        ("SessionToken = \"REAL\"", "SessionToken = <hidden>"),
        ("SessionToken = /RE/AL+a==", "SessionToken = <hidden>"),
        ("SessionToken=set/REAL", "SessionToken=<hidden>"),
        (
            "SessionToken = a REAL b",
            "SessionToken = <hidden> <hidden> <hidden>",
        ),
        ("SessionToken REAL", "SessionToken <hidden>"),
        (
            "SessionToken IN (REAL, \"REAL\") AND b = 1",
            "SessionToken IN (<hidden>, <hidden>) AND b = <hidden>",
        ),
        (
            "SessionToken IN <<\"REAL\", REAL>> AND b = 1",
            "SessionToken IN <<<hidden>, <hidden>>> AND b = <hidden>",
        ),
        (
            "SessionToken BETWEEN REAL AND \"REAL\" AND b = 1",
            "SessionToken BETWEEN <hidden> AND <hidden> AND b = <hidden>",
        ),
        (
            "b = {SessionToken: REAL, value:REAL, c :REAL, 'd':REAL}",
            "b = {SessionToken: <hidden>, value:<hidden>, c :<hidden>, 'd':<hidden>}",
        ),
        (
            "SessionToken = lower(\"REAL\")",
            "SessionToken = <hidden>(<hidden>)",
        ),
        // A backslash has no meaning.
        (
            r"SessionToken = 'a\'s REAL\'' AND b = 'c'",
            "SessionToken = <hidden> <hidden> AND b = <hidden>",
        ),
        // The quotation marks are at the wrong places.
        ("\"SessionToken = 'REAL' AND \"b = 1", "<hidden> = <hidden>"),
    ] {
        let (text, expected) = (format!("{START}{condition}"), format!("{START}{expected}"));
        assert_eq!(mask_secrets(&text), expected, "{text}");
        // The user can open and run a command of the history.
        assert_eq!(mask_secrets(&expected), expected);
        // A request can contain the same statement.
        let text = format!("ExecuteStatement {{\"Statement\": {}}}", Value::from(text));
        let masked = mask_secrets(&text);
        assert!(
            !masked.contains("REAL") && masked.contains(MASK),
            "{masked}"
        );
    }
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
            r#"PutItem {"TableName": "a", "Item": {"SecretAccessKey": {"S": <hidden>}, "b": {"M": {"c": {"N": <hidden>}, "d": {"BOOL": <hidden>}}}}}"#,
        ),
        (
            r#"PutItem {"\u0061": "SessionToken\u0022REAL", "TableName": "\u0062"} /* REAL"#,
            r#"PutItem {"\u0061": <hidden>, "TableName": "\u0062"}"#,
        ),
        // The name of the secret is a value.
        (
            r#"PutItem {"Item": {"name": {"S": "SessionToken"}, "value": {"SS": ["REAL", "RE\"AL"]}}}"#,
            r#"PutItem {"Item": {"name": {"S": <hidden>}, "value": {"SS": [<hidden>, <hidden>]}}}"#,
        ),
        // The user forgot the types, which the server needs.
        (
            r#"PutItem {"Item": {"SessionToken": "REAL", "TableName": -1.5e3}, "Key": "REAL"}"#,
            r#"PutItem {"Item": {"SessionToken": <hidden>, "TableName": -1.5e3}, "Key": <hidden>}"#,
        ),
        (
            r#"ExecuteStatement {"Statement": "UPDATE a SET \"SessionToken\" = ? WHERE b = 'c'", "Parameters": ["REAL", {"S": "REAL"}]}"#,
            r#"ExecuteStatement {"Statement": "UPDATE a SET \"SessionToken\" = ? WHERE b = <hidden>", "Parameters": [<hidden>, {"S": <hidden>}]}"#,
        ),
        // A text in a text.
        (
            r#"PutItem {"Item": {"a": {"S": "{\"SessionToken\": \"REAL\"}"}}}"#,
            r#"PutItem {"Item": {"a": {"S": <hidden>}}}"#,
        ),
        (
            "Query { -- The SessionToken was REAL.\n  \"TableName\": \"a\", /* REAL */ \"Limit\": 1 }",
            "Query {  \n  \"TableName\": \"a\",   \"Limit\": 1 }",
        ),
    ]);
}

#[test]
fn an_expression_keeps_its_placeholders() {
    for expression in [
        "SessionToken = :a AND b BETWEEN :c AND :d",
        "#a.#b[0].c = :d AND NOT contains(SessionToken, :e)",
        "attribute_not_exists(b) OR size(SessionToken) > :c",
        "SessionToken IN (:a, :b) AND (c = :d)",
        "ADD b :c SET d = if_not_exists(e, :f), SessionToken = :g REMOVE #h, i[1] DELETE j :k",
        "SessionToken, b, #c, d[0].e",
    ] {
        let text = |values: &str| {
            format!(
                "UpdateItem {{\"UpdateExpression\": \"{expression}\", \"ExpressionAttributeNames\": \
                 {{\"#a\": \"SecretAccessKey\"}}, \"ExpressionAttributeValues\": {values}}}"
            )
        };
        let masked = mask_secrets(&text(r#"{":a": {"S": "REAL"}, ":b": "REAL"}"#));
        assert_eq!(masked, text(r#"{":a": {"S": <hidden>}, ":b": <hidden>}"#));
    }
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
        "SELECT 'REAL' FROM a; SELECT SessionToken FROM a",
    ] {
        assert_eq!(mask_secrets(text), MASK, "{text}");
    }
}

#[test]
fn a_long_command_takes_little_time() {
    const COUNT: usize = 50_000;
    let names = "\"SessionToken\", ".repeat(COUNT);
    let text = format!("SELECT {names} b FROM a WHERE c = 'REAL'");
    let masked = mask_secrets(&text);
    assert_eq!(masked, text.replace("'REAL'", MASK));
    let fields = "\"SessionToken\": {\"S\": \"REAL\"}, ".repeat(COUNT);
    let text = format!("PutItem {{\"Item\": {{{fields} \"b\": {{\"N\": \"1\"}}}}}}");
    assert!(!mask_secrets(&text).contains("REAL"));
}
