use std::time::{Duration, Instant};

use super::*;

/// Returns the texts of the commands, and checks that the cursor and a selection find them.
fn texts(text: &str) -> Vec<&str> {
    let ranges = selected(text, 0..text.len());
    for range in &ranges {
        let cursor = range.start;
        assert_eq!(
            selected(text, cursor..cursor).first(),
            Some(range),
            "{text}"
        );
    }
    ranges.into_iter().map(|range| &text[range]).collect()
}

#[test]
fn a_semicolon_ends_a_statement() {
    let text = "-- first\nSELECT * FROM \"a;\"\"b\" WHERE c = 'it''s; \\' /* ; */ -- ; d\nAND e = 1; ;\n\
                insert into a value {'b': ';'}";
    assert_eq!(
        texts(text),
        [
            "SELECT * FROM \"a;\"\"b\" WHERE c = 'it''s; \\' /* ; */ -- ; d\nAND e = 1",
            "insert into a value {'b': ';'}",
        ]
    );
    assert!(texts(" -- SELECT 1\n/* DELETE FROM a */ ;").is_empty());
}

#[test]
fn a_body_ends_an_operation() {
    let text = "ListTables\nDescribeTable -- the table\n{\"TableName\": \"a}; \\\" -- /* \"} ;\n\
                Query {\"a\": {\"b\": [{}]}} SELECT 1;ListTables;Scan\n/* x */ {} PutItem";
    assert_eq!(
        texts(text),
        [
            "ListTables",
            "DescribeTable -- the table\n{\"TableName\": \"a}; \\\" -- /* \"}",
            "Query {\"a\": {\"b\": [{}]}}",
            "SELECT 1",
            "ListTables",
            "Scan\n/* x */ {}",
            "PutItem",
        ]
    );
}

#[test]
fn a_mistake_stays_in_one_command() {
    for text in [
        "SELCT * FROM a\nWHERE b = 1",
        "WITH a AS (SELECT 1)",
        "{\"TableName\": \"a\"}",
        "DeleteTable {\"TableName\": \"a\nListTables",
        "SELECT 'a; DELETE FROM b",
        "SELECT /* a; DELETE FROM b",
    ] {
        assert_eq!(texts(text), [text]);
    }
}

#[test]
fn the_cursor_selects_a_command() {
    let text = "ListTables  \n\nSELECT 1; -- x\n  Scan {}";
    let at = |cursor: usize| {
        let range = selected(text, cursor..cursor).pop();
        range.map(|range| &text[range])
    };
    assert_eq!(at(0), Some("ListTables"));
    assert_eq!(at(12), Some("ListTables"));
    assert_eq!(at(13), None);
    assert_eq!(at(text.find("-- x").unwrap()), Some("SELECT 1"));
    assert_eq!(at(text.find("  Scan").unwrap()), Some("Scan {}"));
    assert_eq!(at(1000), Some("Scan {}"));
    assert_eq!(selected(text, 2..10).first(), Some(&(2..10)));
}

#[test]
fn a_statement_names_its_table() {
    for (text, expected) in [
        ("SELECT \"from\" FROM \"a\"\"b\".\"c\"", Some("a\"b")),
        ("select * from /* x */ orders where a = 1", Some("orders")),
        ("UPDATE \"注文\" SET a = 1", Some("注文")),
        ("INSERT INTO a VALUE {'FROM': 1}", Some("a")),
        ("DELETE FROM a", Some("a")),
        ("SELECT 1 FROM", None),
        ("SELECT 'FROM b'", None),
    ] {
        let commands = commands(text);
        assert_eq!(commands[0].table(text).as_deref(), expected, "{text}");
    }
}

#[test]
fn a_long_text_does_not_need_much_time() {
    for part in [
        " ",
        "\n",
        "\"",
        "'",
        "/*",
        "--",
        "--\n",
        "{",
        "Scan {",
        "ListTables\n",
        "SELECT 1;",
        "Scan {\"a\": 1}",
        "'a', ",
    ] {
        let text = part.repeat((1 << 20) / part.len());
        let start = Instant::now();
        selected(&text, 0..0);
        selected(&text, 0..text.len());
        // The tests run without optimizations.
        let time = start.elapsed();
        assert!(time < Duration::from_secs(4), "{part}: {time:?}");
    }
}
