use super::*;
use Dialect::{MySql, Postgres, SqlServer, Sqlite};

fn split(dialect: Dialect, text: &str) -> Vec<&str> {
    let statements = split_statements(dialect, text);
    statements.into_iter().map(|s| &text[s.range]).collect()
}

/// Checks that the text is one statement.
fn is_one(dialect: Dialect, text: &str) {
    assert_eq!(split(dialect, text), [text], "{dialect:?}");
}

#[test]
fn a_semicolon_ends_a_statement() {
    for dialect in Dialect::ALL {
        assert_eq!(
            split(dialect, "SELECT 1;\n SELECT 2 ;;"),
            ["SELECT 1", "SELECT 2"]
        );
        assert_eq!(split(dialect, " ; \n -- nothing"), [""; 0]);
        assert_eq!(split(dialect, ""), [""; 0]);
        is_one(dialect, "SELECT ';' /* ; */");
    }
}

#[test]
fn a_comment_belongs_to_the_statement_it_describes() {
    let text = "SELECT 1; -- one\n-- two\nSELECT 2; /* end */";
    assert_eq!(split(Postgres, text), ["SELECT 1", "-- two\nSELECT 2"]);
}

#[test]
fn a_postgres_body_is_one_statement() {
    let function =
        "CREATE FUNCTION f() RETURNS int AS $f$ BEGIN RETURN 1; END; $f$ LANGUAGE plpgsql";
    assert_eq!(
        split(Postgres, &format!("{function}; SELECT 1")),
        [function, "SELECT 1"]
    );
    let atomic =
        "CREATE FUNCTION f() RETURNS int BEGIN ATOMIC SELECT CASE WHEN a THEN 1 END; SELECT 2; END";
    assert_eq!(
        split(Postgres, &format!("{atomic}; SELECT 1")),
        [atomic, "SELECT 1"]
    );
    is_one(
        Postgres,
        "CREATE RULE r AS ON INSERT TO t DO ALSO (DELETE FROM a; DELETE FROM b)",
    );
}

#[test]
fn begin_is_a_statement_outside_a_body() {
    for dialect in Dialect::ALL {
        let text = "BEGIN; DELETE FROM t; COMMIT";
        assert_eq!(split(dialect, text), ["BEGIN", "DELETE FROM t", "COMMIT"]);
    }
    let text = "CREATE TABLE t (id int); BEGIN; SELECT 1; END; SELECT 2";
    assert_eq!(split(Sqlite, text).len(), 5);
}

#[test]
fn a_sqlite_trigger_is_one_statement() {
    let trigger = "CREATE TEMP TRIGGER t AFTER INSERT ON a BEGIN \
        UPDATE b SET c = CASE WHEN d THEN 1 ELSE 2 END; DELETE FROM e; END";
    assert_eq!(
        split(Sqlite, &format!("{trigger};SELECT 1")),
        [trigger, "SELECT 1"]
    );
}

#[test]
fn a_mysql_body_needs_no_delimiter() {
    let procedure = "CREATE DEFINER=`root`@`%` PROCEDURE p() BEGIN \
        IF a THEN SELECT 1; END IF; \
        CASE b WHEN 1 THEN SELECT 2; END CASE; \
        BEGIN SELECT CASE WHEN c THEN 1 END; END; \
        WHILE d DO SELECT 3; END WHILE; END";
    assert_eq!(
        split(MySql, &format!("{procedure};\nSELECT 1")),
        [procedure, "SELECT 1"]
    );
}

#[test]
fn a_delimiter_replaces_the_semicolon() {
    let text = "DELIMITER //\nCREATE PROCEDURE p() BEGIN SELECT 1; END//\nSELECT 2; //\nDELIMITER ;\nSELECT 3;";
    let expected = [
        "CREATE PROCEDURE p() BEGIN SELECT 1; END",
        "SELECT 2;",
        "SELECT 3",
    ];
    assert_eq!(split(MySql, text), expected);
}

#[test]
fn a_dump_of_mysql_gives_the_conditional_statements() {
    let text = "/*!40101 SET NAMES utf8 */;\nDELIMITER ;;\n/*!50003 CREATE TRIGGER t BEFORE INSERT ON a FOR EACH ROW BEGIN SET @a = 1; END */;;\nDELIMITER ;";
    let statements = split(MySql, text);
    assert_eq!(statements.len(), 2);
    assert!(statements[1].ends_with("END */"));
}

#[test]
fn go_separates_batches() {
    let text = "SELECT 1; SELECT 2\nGO 3\nSELECT 3\ngo";
    let statements = split_statements(SqlServer, text);
    let numbers: Vec<_> = statements.iter().map(|s| (s.batch, s.repeat)).collect();
    assert_eq!(numbers, [(0, 3), (0, 3), (1, 1)]);
    assert_eq!(split(SqlServer, text), ["SELECT 1", "SELECT 2", "SELECT 3"]);
}

#[test]
fn a_sql_server_body_and_a_variable_continue_to_the_end_of_the_batch() {
    let procedure = "CREATE OR ALTER PROC p AS SELECT 1; SELECT 2;";
    let text = format!("{procedure}\nGO\nSELECT 0; DECLARE @a int = 1; SELECT @a;\nGO");
    let expected = [procedure, "SELECT 0", "DECLARE @a int = 1; SELECT @a;"];
    assert_eq!(split(SqlServer, &text), expected);
}

#[test]
fn a_sql_server_block_is_one_statement() {
    is_one(
        SqlServer,
        "IF 1 = 1 BEGIN SELECT 1; SELECT 2; END; ELSE SELECT 3",
    );
    is_one(
        SqlServer,
        "BEGIN TRY SELECT 1; END TRY BEGIN CATCH THROW; END CATCH",
    );
    let text = "BEGIN TRAN; SELECT 1; COMMIT";
    assert_eq!(split(SqlServer, text).len(), 3);
}

#[test]
fn the_cursor_finds_the_statement() {
    let text = "SELECT 1; -- one\n\n  SELECT 2;";
    let at = |offset| statement_at(Postgres, text, offset).map(|s| &text[s.range]);
    assert_eq!(at(0), Some("SELECT 1"));
    // The positions after the separator and in the comment.
    assert_eq!(at(9), Some("SELECT 1"));
    assert_eq!(at(16), Some("SELECT 1"));
    // The blank line.
    assert_eq!(at(17), None);
    // The indentation.
    assert_eq!(at(18), Some("SELECT 2"));
    assert_eq!(at(text.len()), Some("SELECT 2"));
    assert_eq!(at(text.len() + 1), None);
    assert_eq!(statement_at(Postgres, "", 0), None);
}

#[test]
fn unfinished_text_gives_statements() {
    assert_eq!(
        split(Postgres, "SELECT 1; SELECT 'a; SELECT 2"),
        ["SELECT 1", "SELECT 'a; SELECT 2"]
    );
    is_one(Postgres, "CREATE");
    is_one(MySql, "CREATE PROCEDURE p() BEGIN SELECT 1;");
}
