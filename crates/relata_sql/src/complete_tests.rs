use super::*;
use Dialect::{MySql, Postgres, SqlServer, Sqlite};
use Suggestion::{Column, Function, Keyword, Table};

/// Completes at the mark "|" in the text.
fn at(dialect: Dialect, marked: &str) -> Completion {
    let offset = marked.find('|').unwrap();
    let text = marked.replacen('|', "", 1);
    complete(dialect, &text, offset)
}

fn check(marked: &str, expected: &[Suggestion]) {
    assert_eq!(at(Postgres, marked).suggestions, expected, "{marked}");
}

/// Lists the visible names of the tables.
fn tables(marked: &str) -> Vec<String> {
    let completion = at(Postgres, marked);
    let tables = completion.tables.iter();
    tables
        .map(|table| table.visible_name().to_owned())
        .collect()
}

#[test]
fn the_clause_decides_the_suggestions() {
    let value = [Column, Function, Keyword];
    check("|", &[Keyword]);
    check("SEL|", &[Keyword]);
    check("SELECT 1; |", &[Keyword]);
    check("SELECT |", &value);
    check("SELECT | FROM t", &value);
    check("SELECT a, | FROM t", &value);
    check("SELECT a | FROM t", &[Keyword]);
    check("SELECT * |", &[Keyword]);
    check("SELECT 2 * |", &value);
    check("SELECT count(|) FROM t", &value);
    check("SELECT a AS |", &[]);
    check("SELECT * FROM |", &[Table]);
    check("SELECT * FROM a, |", &[Table]);
    check("SELECT * FROM a JOIN |", &[Table]);
    check("SELECT * FROM a |", &[Keyword]);
    check("SELECT * FROM a JOIN b ON |", &value);
    check("SELECT * FROM a WHERE x = |", &value);
    check("SELECT * FROM a WHERE x = 1 |", &[Keyword]);
    check("SELECT * FROM a ORDER BY |", &value);
    check("SELECT * FROM a WHERE b IN (|)", &value);
    check("SELECT * FROM a WHERE b IN (SELECT c FROM |)", &[Table]);
    check("SELECT extract(year FROM |)", &value);
    check("SELECT a IS DISTINCT FROM |", &[Keyword]);
}

#[test]
fn a_change_suggests_tables_and_columns() {
    check("UPDATE |", &[Table]);
    check("UPDATE | SET a = 1", &[Table]);
    check("UPDATE t SET |", &[Column]);
    check("UPDATE t SET a = 1, |", &[Column]);
    check("UPDATE t SET a = |", &[Column, Function, Keyword]);
    check("INSERT INTO |", &[Table]);
    check("INSERT INTO s.t (a, |) VALUES (1)", &[Column]);
    check("INSERT INTO t (a) VALUES (|)", &[Function, Keyword]);
    check("DELETE FROM |", &[Table]);
    check("DROP TABLE IF EXISTS |", &[Table]);
    check("ALTER TABLE t DROP COLUMN |", &[Column]);
    check("CREATE INDEX i ON |", &[Table]);
    check("CREATE INDEX i ON t (|)", &[Column]);
    check("CALL |", &[Function]);
}

#[test]
fn no_suggestion_in_a_string_a_comment_or_a_number() {
    for marked in [
        "SELECT 'a|'",
        "SELECT 'a|",
        "-- a|",
        "/* a| */",
        "SELECT 12|",
        "SELECT $1|",
    ] {
        check(marked, &[]);
    }
    assert_eq!(complete(Postgres, "é", 1).suggestions, []);
    assert_eq!(complete(Postgres, "a", 5).suggestions, []);
}

#[test]
fn the_word_at_the_position_is_the_prefix() {
    let completion = at(Postgres, "SELECT us|er FROM t");
    assert_eq!(
        (completion.prefix.as_str(), completion.range),
        ("us", 7..11)
    );
    let completion = at(Postgres, "SELECT \"My na|  FROM t");
    assert_eq!(
        (completion.prefix.as_str(), completion.range),
        ("My na", 7..13)
    );
    assert_eq!(completion.tables.len(), 1);
    let completion = at(SqlServer, "SELECT t.[a|");
    assert_eq!((completion.prefix.as_str(), completion.range), ("a", 9..11));
    assert_eq!(completion.qualifiers, ["t"]);
}

#[test]
fn a_qualifier_selects_the_table() {
    let completion = at(
        MySql,
        "SELECT u.| FROM shop.users AS u JOIN orders o ON o.id = u.id",
    );
    assert_eq!(completion.suggestions, [Column]);
    let expected = TableReference {
        qualifiers: vec!["shop".into()],
        name: "users".into(),
        alias: Some("u".into()),
        columns: None,
    };
    assert_eq!(completion.column_tables(), [&expected]);
    assert_eq!(completion.tables.len(), 2);

    let completion = at(Postgres, "SELECT s.t.na| FROM s.t WHERE a = 1");
    assert_eq!(completion.suggestions, [Column]);
    assert_eq!(completion.column_tables()[0].name, "t");
    // The name can be a schema.
    check("SELECT x.| FROM t", &[Table, Function]);
    check("SELECT * FROM s.| WHERE a = 1", &[Table]);
    assert!(tables("SELECT * FROM s.| WHERE a = 1").is_empty());
}

#[test]
fn the_tables_belong_to_the_query_around_the_position() {
    assert_eq!(tables("SELECT | FROM a UNION SELECT b FROM b"), ["a"]);
    assert_eq!(tables("SELECT a FROM a UNION SELECT | FROM b"), ["b"]);
    assert_eq!(
        tables("SELECT * FROM a WHERE x IN (SELECT | FROM b)"),
        ["b", "a"]
    );
    assert_eq!(
        tables("SELECT * FROM a JOIN (SELECT | FROM b) c ON 1 = 1"),
        ["b"]
    );
    assert_eq!(
        tables("SELECT | FROM a, b x LEFT JOIN (c JOIN d ON 1 = 1) ON 1 = 1"),
        ["a", "x", "c", "d"]
    );
    assert_eq!(
        tables("SELECT 1 FROM z; SELECT | FROM a; SELECT 1 FROM y"),
        ["a"]
    );
    assert_eq!(tables("UPDATE a SET | FROM b"), ["a", "b"]);
    assert_eq!(tables("INSERT INTO a (|) SELECT * FROM b"), ["a"]);
    assert_eq!(tables("DELETE FROM a USING b WHERE |"), ["a", "b"]);
    assert_eq!(tables("SELECT | FROM"), [""; 0]);
}

#[test]
fn a_query_in_the_statement_shows_its_columns() {
    let marked = "WITH a AS (SELECT id, b.name, count(*) AS total, x + 1 FROM b), c (d) AS (SELECT 1) \
        SELECT | FROM a JOIN (SELECT e, f g FROM h) i ON 1 = 1";
    let completion = at(Postgres, marked);
    let columns = |table: &TableReference| table.columns.clone().unwrap();
    assert_eq!(columns(&completion.tables[0]), ["id", "name", "total"]);
    assert_eq!(columns(&completion.tables[1]), ["e", "g"]);
    assert_eq!(completion.common_tables[1].name, "c");
    assert_eq!(columns(&completion.common_tables[1]), ["d"]);
    // A query sees only the tables before it.
    let completion = at(
        Postgres,
        "WITH a AS (SELECT 1), b AS (SELECT * FROM |), c AS (SELECT 1) SELECT 1",
    );
    let names: Vec<_> = completion
        .common_tables
        .iter()
        .map(|table| &table.name)
        .collect();
    assert_eq!(names, ["a"]);
}

#[test]
fn a_body_has_suggestions() {
    let completion = at(
        Postgres,
        "CREATE FUNCTION f() AS $$ BEGIN x = 1; SELECT na| FROM t; END $$",
    );
    assert_eq!(completion.suggestions, [Column, Function, Keyword]);
    assert_eq!(
        (completion.prefix.as_str(), completion.range),
        ("na", 46..48)
    );
    assert_eq!(completion.tables[0].name, "t");
    let completion = at(
        MySql,
        "DELIMITER //\nCREATE PROCEDURE p() BEGIN SELECT 1; SELECT * FROM |; END//",
    );
    assert_eq!(completion.suggestions, [Table]);
}

#[test]
fn every_position_in_unfinished_text_has_a_result() {
    let text = "WITH a (b AS (SELECT ) c.d. \"e FROM ( ( x JOIN , [y] ON ((SELECT INTO t (z AS 'é' $$ q. $$ ; `";
    for dialect in Dialect::ALL {
        for (end, _) in text.char_indices() {
            for offset in 0..=end {
                let _ = complete(dialect, &text[..end], offset);
            }
        }
    }
    assert_eq!(at(Sqlite, "SELECT ) | FROM t").suggestions, [Keyword]);
}
