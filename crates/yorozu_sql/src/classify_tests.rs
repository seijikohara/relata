use super::*;
use Dialect::{MySql, Postgres, SqlServer, Sqlite};
use StatementKind::{Definition, Read, Transaction, Unknown, Write};

/// Checks the kind of each statement in the dialects.
fn check(dialects: &[Dialect], kind: StatementKind, statements: &[&str]) {
    for &dialect in dialects {
        for text in statements {
            assert_eq!(classify(dialect, text), kind, "{dialect:?}: {text}");
            let lower = text.to_lowercase();
            assert_eq!(classify(dialect, &lower), kind, "{dialect:?}: {lower}");
        }
    }
}

#[test]
fn queries_read() {
    let common = [
        "SELECT * FROM t",
        "-- DELETE FROM t\nSELECT 'DROP TABLE t'",
        "WITH a AS (SELECT 1) SELECT * FROM a",
        "SELECT REPLACE(a, 'b', 'c') FROM t",
        "SELECT t.update, \"delete\" FROM t",
    ];
    check(&Dialect::ALL, Read, &common);
    check(
        &[Postgres, MySql],
        Read,
        &["(SELECT 1) UNION (SELECT 2)", "TABLE t", "VALUES (1)"],
    );
    check(
        &[MySql],
        Read,
        &[
            "SHOW TABLES",
            "DESC t",
            "SELECT INSERT(a, 1, 1, 'b')",
            "USE a",
        ],
    );
    check(
        &[MySql],
        Read,
        &[
            "SELECT a INTO @a FROM t",
            "SELECT LOWER(REPLACE(a, 'b', 'c'))",
        ],
    );
    check(
        &[SqlServer],
        Read,
        &["SELECT a FROM t INNER MERGE JOIN u ON a = b"],
    );
}

#[test]
fn a_statement_that_changes_data_writes() {
    let common = [
        "INSERT INTO t VALUES (1)",
        "UPDATE t SET a = 1",
        "DELETE FROM t",
        "/* SELECT */ DELETE FROM t",
        "SELECT 1; DELETE FROM t; SELECT 2",
        "WITH a AS (SELECT 1) DELETE FROM t",
    ];
    check(&Dialect::ALL, Write, &common);
    check(
        &[MySql],
        Write,
        &[
            "REPLACE INTO t VALUES (1)",
            "LOAD DATA INFILE 'a' INTO TABLE t",
        ],
    );
    check(
        &[Postgres, SqlServer],
        Write,
        &[
            "TRUNCATE TABLE t",
            "MERGE INTO t USING s ON a = b WHEN MATCHED THEN DELETE",
        ],
    );
}

#[test]
fn a_with_clause_can_write() {
    let statements = [
        "WITH d AS (DELETE FROM t RETURNING *) SELECT * FROM d",
        "WITH d AS MATERIALIZED (UPDATE t SET a = 1 RETURNING *) SELECT * FROM d",
        "WITH d AS (WITH e AS (SELECT 1) DELETE FROM t RETURNING *) SELECT * FROM d",
        "COPY (DELETE FROM t RETURNING *) TO STDOUT",
    ];
    check(&[Postgres], Write, &statements);
}

#[test]
fn a_query_can_write_or_lock() {
    let locks = [
        "SELECT * FROM t FOR UPDATE",
        "SELECT * FROM t WHERE a IN (1) FOR SHARE NOWAIT",
    ];
    check(&[Postgres, MySql], Write, &locks);
    check(
        &[Postgres],
        Write,
        &[
            "SELECT * FROM t FOR NO KEY UPDATE",
            "SELECT * FROM t FOR KEY SHARE",
        ],
    );
    check(&[Postgres, SqlServer], Write, &["SELECT * INTO u FROM t"]);
    check(
        &[MySql],
        Write,
        &[
            "SELECT * FROM t INTO OUTFILE '/a'",
            "SELECT * FROM t LOCK IN SHARE MODE",
        ],
    );
    check(
        &[Postgres],
        Write,
        &[
            "SELECT nextval('s')",
            "SELECT pg_catalog.\"setval\"('s', 1)",
            "SELECT lo_unlink(1)",
        ],
    );
    check(
        &[SqlServer],
        Write,
        &["SELECT NEXT VALUE FOR s", "SELECT * FROM t WITH (UPDLOCK)"],
    );
}

#[test]
fn explain_runs_the_statement_only_for_analyze() {
    check(&[Postgres, MySql, Sqlite], Read, &["EXPLAIN DELETE FROM t"]);
    check(&[Sqlite], Read, &["EXPLAIN QUERY PLAN DELETE FROM t"]);
    check(
        &[Postgres, MySql],
        Write,
        &["EXPLAIN ANALYZE DELETE FROM t"],
    );
    check(&[Postgres, MySql], Read, &["EXPLAIN ANALYZE SELECT 1"]);
    let runs = [
        "EXPLAIN (ANALYZE, BUFFERS) UPDATE t SET a = 1",
        "EXPLAIN (COSTS OFF, ANALYZE TRUE) DELETE FROM t",
        "EXPLAIN ANALYZE VERBOSE WITH d AS (DELETE FROM t) SELECT 1",
        "ANALYZE t",
    ];
    check(&[Postgres], Write, &runs);
    check(
        &[Postgres],
        Read,
        &[
            "EXPLAIN (ANALYZE FALSE) DELETE FROM t",
            "EXPLAIN (COSTS) DELETE FROM t",
        ],
    );
    check(&[Postgres], Unknown, &["EXPLAIN ANALYZE EXECUTE p"]);
    check(
        &[MySql],
        Write,
        &[
            "ANALYZE UPDATE t SET a = 1",
            "ANALYZE TABLE t",
            "EXPLAIN FORMAT=TREE ANALYZE DELETE FROM t",
        ],
    );
    check(
        &[MySql],
        Read,
        &[
            "ANALYZE FORMAT=JSON SELECT 1",
            "EXPLAIN FORMAT=JSON DELETE FROM t",
        ],
    );
}

#[test]
fn definitions() {
    let common = [
        "CREATE TABLE t (a int)",
        "ALTER TABLE t ADD a int",
        "DROP TABLE t",
    ];
    check(&Dialect::ALL, Definition, &common);
    check(
        &[Postgres, MySql, SqlServer],
        Definition,
        &["GRANT SELECT ON t TO u"],
    );
}

#[test]
fn transactions() {
    check(
        &[Postgres, MySql, Sqlite],
        Transaction,
        &["BEGIN", "COMMIT", "ROLLBACK", "SAVEPOINT a"],
    );
    check(
        &[Postgres, MySql],
        Transaction,
        &["START TRANSACTION READ ONLY", "SET TRANSACTION READ ONLY"],
    );
    check(
        &[SqlServer],
        Transaction,
        &[
            "BEGIN TRAN",
            "COMMIT",
            "SET TRANSACTION ISOLATION LEVEL SNAPSHOT",
        ],
    );
    // The statements let the next statement write in a read-only session.
    let allow = ["START TRANSACTION READ WRITE", "SET TRANSACTION READ WRITE"];
    check(&[Postgres, MySql], Unknown, &allow);
    check(&[Postgres], Unknown, &["COMMIT PREPARED 'a'"]);
}

#[test]
fn a_statement_with_a_hidden_effect_is_unknown() {
    check(
        &[MySql, Postgres],
        Unknown,
        &["CALL p()", "EXECUTE p", "DO $$ BEGIN END $$"],
    );
    check(
        &[SqlServer],
        Unknown,
        &[
            "EXEC p",
            "p 1",
            "SELECT 1 EXEC p",
            "EXEC('DELETE FROM t')",
            "DBCC CHECKDB",
        ],
    );
    check(
        &Dialect::ALL,
        Unknown,
        &["", "-- nothing", "SELEC 1", "'a'"],
    );
    check(
        &[SqlServer],
        Unknown,
        &[
            "BEGIN DIALOG @a FROM SERVICE b TO SERVICE 'c'",
            "SELECT * FROM OPENQUERY(a, 'b')",
            "WAITFOR (RECEIVE * FROM q)",
        ],
    );
}

#[test]
fn settings_of_the_session_read() {
    check(
        &[Postgres],
        Read,
        &["SET search_path = a", "SHOW search_path"],
    );
    check(&[MySql], Read, &["SET @a = 1", "SET NAMES utf8mb4"]);
    check(&[SqlServer], Read, &["SET NOCOUNT ON"]);
    check(
        &[Postgres],
        Unknown,
        &[
            "SET default_transaction_read_only = off",
            "SET SESSION CHARACTERISTICS AS TRANSACTION READ WRITE",
        ],
    );
    check(
        &[MySql],
        Unknown,
        &[
            "SET GLOBAL a = 1",
            "SET @@global.a = 1",
            "SET SESSION transaction_read_only = 0",
        ],
    );
    check(
        &[MySql],
        Unknown,
        &["SET STATEMENT max_statement_time=1 FOR DELETE FROM t"],
    );
}

#[test]
fn pragmas() {
    check(
        &[Sqlite],
        Read,
        &[
            "PRAGMA table_info(t)",
            "PRAGMA main.user_version",
            "PRAGMA journal_mode",
        ],
    );
    check(
        &[Sqlite],
        Unknown,
        &[
            "PRAGMA user_version = 1",
            "PRAGMA query_only(0)",
            "PRAGMA main.journal_mode = WAL",
        ],
    );
    check(&[Sqlite], Write, &["PRAGMA optimize"]);
    check(&[Sqlite], Unknown, &["ATTACH 'a' AS b"]);
}

#[test]
fn sql_server_needs_no_separator() {
    check(
        &[SqlServer],
        Write,
        &[
            "SELECT 1 DELETE FROM t",
            "IF 1 = 1 UPDATE t SET a = 1",
            "DECLARE @a int; INSERT INTO t VALUES (@a)",
        ],
    );
    check(&[SqlServer], Definition, &["SELECT 1 DROP TABLE t"]);
    check(
        &[SqlServer],
        Read,
        &[
            "DECLARE @a int = 1; SELECT @a",
            "BEGIN SELECT 1; SELECT 2 END",
            "WAITFOR DELAY '00:00:01'",
        ],
    );
}

/// The settings of SQL Server that end without a separator before the next
/// statement.
const SETTINGS: [&str; 14] = [
    "SET NOCOUNT ON",
    "SET NOCOUNT OFF",
    "SET XACT_ABORT ON",
    "SET STATISTICS IO ON",
    "SET STATISTICS IO, TIME ON",
    "SET ANSI_NULLS, QUOTED_IDENTIFIER ON",
    "SET NOCOUNT /* DELETE */ ON -- WHERE",
    "SET NOCOUNT ON SET XACT_ABORT ON",
    "SET ROWCOUNT 5",
    "SET LANGUAGE us_english",
    "SET DEADLOCK_PRIORITY -5",
    "SET @a = 1",
    "SET @a = (SELECT 1)",
    "SET TRANSACTION ISOLATION LEVEL READ COMMITTED",
];

#[test]
fn a_statement_after_a_setting_of_sql_server_counts() {
    for setting in SETTINGS {
        for (kind, statement) in [
            (Write, "DELETE FROM orders"),
            (Write, "UPDATE orders SET a = 1"),
            (Write, "INSERT INTO orders VALUES (1)"),
            (
                Write,
                "MERGE INTO orders USING s ON a = b WHEN MATCHED THEN DELETE;",
            ),
            (Write, "TRUNCATE TABLE orders"),
            (Write, "IF 1 = 1 BEGIN DELETE FROM orders END"),
            (
                Write,
                "BEGIN TRY UPDATE orders SET a = 1; END TRY BEGIN CATCH END CATCH",
            ),
            (Write, "WITH a AS (SELECT 1 AS b) DELETE FROM a"),
            (Definition, "DROP TABLE orders"),
            (Unknown, "EXEC p"),
        ] {
            for text in [
                format!("{setting}\n{statement}"),
                format!("{setting}\n-- a comment\n{statement}"),
                format!("{setting}\nGO\n{statement}"),
                format!("IF 1 = 1 BEGIN {setting}\n{statement} END"),
            ] {
                check(&[SqlServer], kind, &[&text]);
            }
        }
    }
}

#[test]
fn a_query_after_a_setting_of_sql_server_reads() {
    for setting in SETTINGS {
        // The setting of the isolation level controls the transactions.
        let kind = if setting.starts_with("SET TRANSACTION") {
            Transaction
        } else {
            Read
        };
        for query in [
            "SELECT * FROM t JOIN u ON t.a = u.a",
            "WITH a AS (SELECT 1 AS b) SELECT * FROM a",
            "(SELECT 1)",
            "IF 1 = 1 SELECT 1 ELSE PRINT 'a'",
            "DECLARE @b int = 1; SELECT @b",
            "SELECT * FROM t LEFT JOIN u ON REPLACE(t.a, 'b', '') = u.a",
        ] {
            check(&[SqlServer], kind, &[&format!("{setting}\n{query}")]);
        }
    }
}

#[test]
fn an_unclear_statement_after_a_setting_of_sql_server_is_unknown() {
    let statements = [
        "SET NOCOUNT ON SEND ON CONVERSATION @a",
        "SET STATISTICS IO, TIME ON RECEIVE * FROM q",
        "SET IDENTITY_INSERT dbo.t ON",
        "SET IDENTITY_INSERT t ON SELECT 1",
    ];
    check(&[SqlServer], Unknown, &statements);
    let writes = [
        "SET IDENTITY_INSERT [my db].dbo.t ON INSERT INTO t (a) VALUES (1)",
        "SET IDENTITY_INSERT t ON\nDELETE FROM t",
    ];
    check(&[SqlServer], Write, &writes);
}

#[test]
fn a_conditional_comment_counts_with_and_without_its_text() {
    let statements = [
        "/*!50000 DELETE FROM t */",
        "/*!99999 EXPLAIN */ DELETE FROM t",
        "SELECT 1 /*!50000 INTO OUTFILE '/a' */",
    ];
    check(&[MySql], Write, &statements);
}

#[test]
fn the_body_after_a_delimiter_counts() {
    // The caller passes a statement that ended with another delimiter.
    check(&[MySql], Write, &["SELECT 1; DELETE FROM t"]);
    assert!(Write.may_write() && Unknown.may_write() && Definition.may_write());
    assert!(!Read.may_write() && !Transaction.may_write());
}

#[test]
fn only_a_change_of_the_structure_changes_the_names() {
    for dialect in Dialect::ALL {
        for text in [
            "CREATE TABLE t (a INT)",
            "-- a\ncreate view v AS SELECT 1",
            "ALTER TABLE t RENAME TO u",
            "DROP TABLE t",
            "TRUNCATE TABLE t",
            "SELECT 1; DROP TABLE t",
        ] {
            assert!(changes_names(dialect, text), "{dialect:?}: {text}");
        }
        for text in [
            "",
            "SELECT 'DROP TABLE t'",
            "INSERT INTO t VALUES ('CREATE')",
            "UPDATE t SET a = 1 -- DROP TABLE t",
            "DELETE FROM t",
            "GRANT SELECT ON t TO a",
            "COMMIT",
        ] {
            assert!(!changes_names(dialect, text), "{dialect:?}: {text}");
        }
    }
    assert!(changes_names(MySql, "RENAME TABLE t TO u"));
    assert!(changes_names(MySql, "/*!50000 DROP TABLE t */"));
    // SQL Server needs no separator between two statements.
    let text = "IF OBJECT_ID('t') IS NULL CREATE TABLE t (a INT)";
    assert!(changes_names(SqlServer, text));
    assert!(!changes_names(SqlServer, "SELECT [drop], rename FROM t"));
}
