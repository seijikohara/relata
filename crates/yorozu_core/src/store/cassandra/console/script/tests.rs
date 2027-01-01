use super::*;

fn parts(text: &str) -> Vec<&str> {
    let ranges = statements(text).into_iter();
    ranges.map(|range| &text[range]).collect()
}

#[test]
fn a_semicolon_ends_a_statement() {
    for (text, expected) in [
        ("", vec![]),
        (" ; ;\n-- only a comment", vec![]),
        ("SELECT 1; SELECT 2 ;", vec!["SELECT 1", "SELECT 2"]),
        (
            "INSERT INTO t (a) VALUES ('a;''b;');SELECT $$;'$$",
            vec!["INSERT INTO t (a) VALUES ('a;''b;')", "SELECT $$;'$$"],
        ),
        ("SELECT \"a;\"\"b\"; x", vec!["SELECT \"a;\"\"b\"", "x"]),
        (
            "-- first;\nSELECT 1 -- a; b\n + 2; // c;\n/* d; */ SELECT /* ; */ 3 /* e */",
            vec!["SELECT 1 -- a; b\n + 2", "SELECT /* ; */ 3"],
        ),
        ("SELECT 'a; SELECT 2", vec!["SELECT 'a; SELECT 2"]),
        ("SELECT 1; /* a; SELECT 2", vec!["SELECT 1"]),
    ] {
        assert_eq!(parts(text), expected, "{text}");
    }
}

#[test]
fn a_batch_is_one_statement() {
    for block in [
        "BEGIN BATCH INSERT INTO a (b) VALUES (1); DELETE FROM a WHERE b = 2; APPLY BATCH",
        "begin unlogged batch\nUPDATE a SET b = 1 WHERE c = 2;\napply /* ; */ batch",
        "BEGIN COUNTER BATCH USING TIMESTAMP 1 UPDATE a SET b = b + 1 WHERE c = 2 APPLY BATCH",
        "BEGIN TRANSACTION LET a = (SELECT b FROM c WHERE d = 1); SELECT 1; COMMIT TRANSACTION",
    ] {
        let text = format!("SELECT 1; {block}; SELECT 2");
        assert_eq!(parts(&text), ["SELECT 1", block, "SELECT 2"]);
    }
    // The statements of a block without an end must not run alone.
    let text = "BEGIN BATCH DELETE FROM a WHERE b = 1; DELETE FROM a WHERE b = 2;";
    assert_eq!(parts(text), [text]);
    // The word inside of a text does not end the block.
    let text = "BEGIN BATCH INSERT INTO a (b) VALUES ('APPLY BATCH'); DELETE FROM a WHERE b = 1;";
    assert_eq!(parts(text), [text]);
}

#[test]
fn the_cursor_selects_a_statement() {
    let text = "SELECT 1;  -- one\n\nSELECT 2;";
    let at = |cursor: usize| {
        let ranges = selected(text, cursor..cursor).into_iter();
        ranges.map(|range| &text[range]).collect::<Vec<_>>()
    };
    assert_eq!(at(0), ["SELECT 1"]);
    assert_eq!(at(12), ["SELECT 1"]);
    assert_eq!(at(18), [""; 0]);
    assert_eq!(at(text.len()), ["SELECT 2"]);
    let ranges = selected(text, 3..text.len());
    let found: Vec<&str> = ranges.into_iter().map(|range| &text[range]).collect();
    assert_eq!(found, ["ECT 1", "SELECT 2"]);
}

#[test]
fn only_a_certain_statement_reads() {
    for text in [
        "SELECT * FROM a",
        "select json * from a;;",
        "SELECT 'DROP TABLE a; --' FROM a",
        "SELECT \"drop; table\" FROM a -- ; DROP TABLE a\n WHERE b = $$; DROP$$",
        "/* DROP TABLE a; */ SELECT /* ; */ * FROM a",
        "DESCRIBE KEYSPACES",
        "desc table a",
        "LIST ROLES OF a",
        "LIST USERS",
        "LIST ALL PERMISSIONS ON a OF b",
    ] {
        assert!(reads(text), "{text}");
    }
    for text in [
        "",
        "-- SELECT * FROM a",
        "/* SELECT */ DROP TABLE a",
        "-- SELECT * FROM a\nTRUNCATE a",
        "// SELECT\rDROP TABLE a",
        "SELECT * FROM a; DROP TABLE a",
        "SELECT * FROM a /* ; */; DROP TABLE a",
        "SELECT 'it''s' FROM a; DROP TABLE a -- '",
        // The text has no end, so its parts are not certain.
        "SELECT 'a",
        "SELECT \"a",
        "SELECT $$a",
        "SELECT * FROM a /* b",
        "\"SELECT\" * FROM a",
        "'SELECT' DROP TABLE a",
        "$$SELECT$$ DROP TABLE a",
        "SELECTED * FROM a",
        "ＳＥＬＥＣＴ * FROM a",
        "(SELECT * FROM a)",
        "INSERT INTO a (b) VALUES (1)",
        "UPDATE a SET b = 1 WHERE c = 2",
        "DELETE FROM a WHERE b = 1",
        "TRUNCATE a",
        "CREATE TABLE a (b int PRIMARY KEY)",
        "CREATE MATERIALIZED VIEW a AS SELECT * FROM b",
        "ALTER TABLE a ADD b int",
        "DROP TABLE a",
        "GRANT SELECT ON a TO b",
        "REVOKE SELECT ON a FROM b",
        "USE a",
        "BEGIN BATCH APPLY BATCH",
        "BEGIN TRANSACTION SELECT * FROM a WHERE b = 1; COMMIT TRANSACTION",
        "BEGIN TRANSACTION SELECT * FROM a COMMIT TRANSACTION",
        "LIST",
        "LIST a",
        "LIST ; PERMISSIONS",
        "CONSISTENCY QUORUM",
    ] {
        assert!(!reads(text), "{text}");
    }
}

#[test]
fn the_server_receives_a_complete_word() {
    let sent = Sent::new("-- a\n desc /* b */ TABLE c ; -- d");
    assert_eq!(sent.text, "DESCRIBE /* b */ TABLE c ;");
    // The position of `TABLE` in both texts.
    assert_eq!(sent.position(17), 19);
    assert_eq!(sent.position(0), 6);
    assert_eq!(sent.position(6), 10);
    let sent = Sent::new("  SELECT 1 // x");
    assert_eq!((sent.text.as_str(), sent.position(7)), ("SELECT 1", 9));
    assert_eq!(Sent::new("-- a").text, "");
    assert_eq!(Sent::new("DESCENDING").text, "DESCENDING");
}

#[test]
fn a_name_has_its_keyspace() {
    let words = Words::new("Shop . \"Or\"\"ders\" x");
    let name = words.name(0).unwrap();
    assert_eq!(name.keyspace.as_deref(), Some("shop"));
    assert_eq!((name.name.as_str(), name.next), ("Or\"ders", 3));
    assert_eq!(&words.text[name.range], "Shop . \"Or\"\"ders\"");
    assert_eq!(words.name(1), None);
    assert_eq!(words.name(3).unwrap().keyspace, None);
}
