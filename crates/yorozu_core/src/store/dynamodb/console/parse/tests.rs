use super::{super::super::request::Read, *};
use crate::Access;

fn access(text: &str) -> Access {
    let parsed = parse(text).unwrap_or_else(|problem| panic!("{text}: {problem:?}"));
    Read::rate(&parsed.operation, &parsed.body)
}

#[test]
fn a_statement_loses_its_comments() {
    let text = "SELECT * /* all */ FROM \"a--b\" -- the table\nWHERE c = '/* d */' AND/**/e = 1";
    let parsed = parse(text).unwrap();
    assert_eq!(parsed.operation, EXECUTE_STATEMENT);
    assert_eq!(
        parsed.body,
        json!({"Statement": "SELECT *   FROM \"a--b\"  \nWHERE c = '/* d */' AND e = 1"})
    );
    // The rest of two comments does not become a new one.
    let parsed = parse("SELECT 1 -/* a */- 2").unwrap();
    assert_eq!(parsed.body["Statement"], "SELECT 1 - - 2");
}

#[test]
fn an_operation_has_a_body() {
    for (text, operation, body) in [
        ("ListTables", "ListTables", json!({})),
        ("listtables /* all */;", "ListTables", json!({})),
        (
            "GETITEM -- one\n{\"Key\": /* 1 */ {\"id\": {\"N\": \"1\"}}, -- {\n\"a\": \"-- b\"};",
            "GetItem",
            json!({"Key": {"id": {"N": "1"}}, "a": "-- b"}),
        ),
        ("NewOperation2 {}", "NewOperation2", json!({})),
    ] {
        let parsed = parse(text).unwrap();
        assert_eq!((parsed.operation.as_str(), parsed.body), (operation, body));
    }
}

#[test]
fn only_a_certain_read_is_a_read() {
    for text in [
        "select * from a",
        "/* DELETE FROM a */ SELECT * FROM a -- ; DELETE FROM a",
        "SELECT \"DELETE\" FROM a WHERE b = 'x''; DELETE FROM a'",
        "ListTables",
        "describetable {\"TableName\": \"a\"}",
        "Query {\"KeyConditionExpression\": \"DeleteTable\"}",
        "TransactGetItems {\"TransactItems\": []}",
        "ExecuteStatement {\"Statement\": \"SELECT * FROM a\"}",
    ] {
        assert_eq!(access(text), Access::Read, "{text}");
    }
    for text in [
        "INSERT INTO a VALUE {'id': 'SELECT'}",
        "UPDATE a SET b = 1 WHERE id = '1'",
        "DELETE FROM a WHERE id = '1'",
        "EXISTS(SELECT * FROM a)",
        "/* SELECT * FROM a */ DELETE FROM a WHERE id = '1'",
        "-- SELECT\nDELETE FROM a WHERE id = '1'",
        "/* a */ -- SELECT\n/* SELECT */ UPDATE a SET b = 1",
        "DeleteTable {\"TableName\": \"DescribeTable\"}",
        "DeleteTable -- ListTables\n{}",
        "DescribeAndDelete {}",
        "GetResourcePolicy {}",
        "ExecuteStatement",
        "ExecuteStatement {\"Statement\": \"DELETE FROM a\"}",
        "ExecuteStatement {\"Statement\": \"/* x */ SELECT * FROM a\"}",
        "ExecuteStatement {\"Statement\": \"SELECT * FROM a; DELETE FROM a\"}",
        "ExecuteStatement {\"Statement\": \"\\u0044ELETE FROM a\"}",
        // The server receives only the last one of two equal names.
        "ExecuteStatement {\"Statement\": \"SELECT 1\", \"Statement\": \"DELETE FROM a\"}",
        "ExecuteTransaction {\"TransactStatements\": [{\"Statement\": \"SELECT * FROM a\"}]}",
        "BatchExecuteStatement {\"Statements\": []}",
    ] {
        assert_eq!(access(text), Access::Write, "{text}");
    }
}

#[test]
fn a_wrong_command_has_a_position() {
    for (text, part) in [
        ("SELECT 'é' 'a", "'"),
        ("SELECT \"a", "\""),
        ("SELECT 1 /* a", "/*"),
        ("SELECT 1; DELETE FROM a", "DELETE"),
        ("ListTables\nSELECT 1", "SELECT"),
        ("SELECT * FROM a WHERE b = ? -- c?", "?"),
        ("SELCT * FROM a", "*"),
        ("注文 {}", "注文"),
        ("{\"a\": 1}", "{"),
        ("Scan [1]", "["),
        ("Scan {\"é\": /* é */ 1,}", "}"),
        ("Scan {\"a\" 1}", "1"),
        ("Scan {'a': 1}", "'"),
        ("Scan {\"a\": \"b}", "\""),
        ("Scan {\"a\": {}", ""),
        // The parser of JSON has a private form for a number.
        (
            "Scan {\"$serde_json::private::Number\": /* é */ \"1\"} -- a",
            "{\"$serde_json::private::Number\": /* é */ \"1\"}",
        ),
    ] {
        let problem = parse(text).unwrap_err();
        assert_eq!(&text[problem.range.clone()], part, "{text}: {problem:?}");
    }
    for text in ["", " ", "-- a", ";"] {
        assert!(parse(text).is_err(), "{text}");
    }
}

#[test]
fn a_position_of_the_server_becomes_one_in_the_text() {
    let text = "/* é */ SELECT /* é\n */ \"é\", b -- c\nFROM d WHER e";
    let parsed = parse(text).unwrap();
    let statement = parsed.body["Statement"].as_str().unwrap();
    for part in ["SELECT", "\"é\"", "b", "FROM", "WHER"] {
        let before = &statement[..statement.find(part).unwrap()];
        let line = before.matches('\n').count() + 1;
        let column = before.rsplit('\n').next().unwrap().chars().count() + 1;
        let expected = text.rfind(part);
        assert_eq!(parsed.position(line, column), expected, "{part}");
    }
    let end = parsed.position(99, 99).unwrap();
    assert!(end <= text.len());
    assert_eq!(parse("ListTables").unwrap().position(1, 1), None);
}
