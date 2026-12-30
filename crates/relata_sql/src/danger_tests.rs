use super::*;
use DangerKind::{AlwaysTrueWhere, Drop, DropColumn, MissingWhere, Truncate};
use Dialect::{MySql, Postgres, SqlServer, Sqlite};

fn kinds(dialect: Dialect, text: &str) -> Vec<DangerKind> {
    let dangers = find_dangers(dialect, text);
    dangers.into_iter().map(|danger| danger.kind).collect()
}

fn reason(dialect: Dialect, text: &str) -> String {
    let [danger] = &find_dangers(dialect, text)[..] else {
        panic!("{text} has not one danger");
    };
    danger.reason.clone()
}

#[test]
fn a_change_without_a_condition_is_dangerous() {
    for dialect in Dialect::ALL {
        for text in [
            "UPDATE t SET a = 1",
            "delete from t",
            "DELETE FROM t -- WHERE a = 1",
        ] {
            assert_eq!(kinds(dialect, text), [MissingWhere], "{dialect:?}: {text}");
        }
        for text in [
            "UPDATE t SET a = 1 WHERE b = 2",
            "DELETE FROM t WHERE a IN (1)",
            "SELECT 1",
        ] {
            assert_eq!(kinds(dialect, text), [], "{dialect:?}: {text}");
        }
        let text = "UPDATE t SET a = (SELECT b FROM u WHERE c = 1)";
        assert_eq!(kinds(dialect, text), [MissingWhere]);
    }
    let with = "WITH d AS (DELETE FROM t RETURNING *) SELECT * FROM d WHERE a = 1";
    assert_eq!(kinds(Postgres, with), [MissingWhere]);
    assert_eq!(
        kinds(Postgres, "SELECT 1; DELETE FROM a; DELETE FROM b"),
        [MissingWhere; 2]
    );
}

#[test]
fn the_reason_names_the_table() {
    let expected = "DELETE has no WHERE clause. The statement removes every row of s.\"t u\".";
    assert_eq!(reason(Postgres, "DELETE FROM ONLY s.\"t u\""), expected);
    let expected = "UPDATE has no WHERE clause. The statement changes every row of dbo.t.";
    assert_eq!(
        reason(SqlServer, "UPDATE TOP (5) dbo.t SET a = 1"),
        expected
    );
    let expected = "UPDATE has no WHERE clause. The statement changes every row of the table.";
    assert_eq!(reason(MySql, "UPDATE"), expected);
}

#[test]
fn a_condition_that_is_always_true_is_dangerous() {
    let always = [
        "1 = 1",
        "1",
        "TRUE",
        "(1=1)",
        "a = 1 OR 1 = 1",
        "1 = 1 AND (2 > 1)",
        "NOT FALSE",
        "a = a",
        "t.a = t.a",
        "'a' = 'a'",
        "a LIKE '%'",
        "1 <> 2 LIMIT 5",
        "((a = 2) OR ((TRUE)))",
    ];
    for condition in always {
        let text = format!("DELETE FROM t WHERE {condition}");
        assert_eq!(kinds(MySql, &text), [AlwaysTrueWhere], "{condition}");
    }
    let depends = [
        "a = 1",
        "1 = 1 AND a = 2",
        "a = b",
        "1 = 0",
        "a BETWEEN 1 AND 2",
        "a",
        "NOT a",
        "a NOT LIKE '%'",
        "rand() = rand()",
        "'a' < 'b'",
        "",
        "(",
        "a IN (1) OR b = 1",
    ];
    for condition in depends {
        let text = format!("DELETE FROM t WHERE {condition}");
        assert_eq!(kinds(MySql, &text), [], "{condition}");
    }
}

#[test]
fn deep_parentheses_do_not_use_the_whole_stack() {
    let nested = format!("{}1{}", "(a OR ".repeat(20_000), ")".repeat(20_000));
    assert_eq!(
        kinds(Postgres, &format!("DELETE FROM t WHERE {nested}")),
        []
    );
}

#[test]
fn a_drop_and_a_truncate_are_dangerous() {
    let expected = "DROP removes the table s.t and all of its rows.";
    assert_eq!(
        reason(Postgres, "DROP TABLE IF EXISTS s.t CASCADE"),
        expected
    );
    assert_eq!(
        reason(Postgres, "DROP MATERIALIZED VIEW v"),
        "DROP removes the materialized view v."
    );
    assert_eq!(
        reason(MySql, "DROP DATABASE d"),
        "DROP removes the database d and all of its content."
    );
    assert_eq!(kinds(Sqlite, "DROP"), [Drop]);
    assert_eq!(
        reason(MySql, "TRUNCATE t"),
        "TRUNCATE removes all rows of t."
    );
    assert_eq!(
        reason(Postgres, "TRUNCATE TABLE s.t"),
        "TRUNCATE removes all rows of s.t."
    );
    assert_eq!(kinds(MySql, "SELECT TRUNCATE(1.23, 1)"), []);
}

#[test]
fn a_removed_column_is_dangerous() {
    let expected = "DROP removes the column a and all of its values.";
    for dialect in Dialect::ALL {
        assert_eq!(reason(dialect, "ALTER TABLE t DROP COLUMN a"), expected);
        assert_eq!(kinds(dialect, "ALTER TABLE t DROP CONSTRAINT a"), []);
        assert_eq!(kinds(dialect, "ALTER TABLE t ADD a int"), []);
    }
    assert_eq!(reason(MySql, "ALTER TABLE t ADD b int, DROP a"), expected);
    assert_eq!(
        reason(Postgres, "ALTER TABLE t DROP COLUMN IF EXISTS a"),
        expected
    );
    assert_eq!(
        kinds(Postgres, "ALTER TABLE t ALTER COLUMN a DROP NOT NULL"),
        []
    );
    assert_eq!(
        kinds(Postgres, "ALTER TABLE t DROP a, DROP b"),
        [DropColumn; 2]
    );
    assert_eq!(kinds(MySql, "ALTER TABLE t DROP PARTITION p"), [Drop]);
    assert_eq!(
        kinds(MySql, "ALTER TABLE t TRUNCATE PARTITION p"),
        [Truncate]
    );
}

#[test]
fn a_statement_that_does_not_run_is_not_dangerous() {
    assert_eq!(kinds(Postgres, "EXPLAIN DELETE FROM t"), []);
    assert_eq!(
        kinds(Postgres, "EXPLAIN ANALYZE DELETE FROM t"),
        [MissingWhere]
    );
    assert_eq!(kinds(SqlServer, "CREATE PROC p AS DELETE FROM t"), []);
    assert_eq!(
        kinds(
            MySql,
            "CREATE TABLE t (a int, FOREIGN KEY (a) REFERENCES u (a) ON DELETE CASCADE)"
        ),
        []
    );
    assert_eq!(
        kinds(
            MySql,
            "INSERT INTO t VALUES (1) ON DUPLICATE KEY UPDATE a = 1"
        ),
        []
    );
    assert_eq!(
        kinds(
            Postgres,
            "INSERT INTO t VALUES (1) ON CONFLICT (a) DO UPDATE SET a = 1"
        ),
        []
    );
    assert_eq!(kinds(Postgres, "SELECT * FROM t FOR UPDATE"), []);
}

#[test]
fn a_condition_of_the_next_statement_does_not_count_in_sql_server() {
    let text = "DELETE FROM t SELECT * FROM u WHERE a = 1";
    assert_eq!(kinds(SqlServer, text), [MissingWhere]);
    let text = "IF 1 = 1 DELETE FROM t WITH (TABLOCK) WHERE a = 1 ELSE DROP TABLE t";
    assert_eq!(kinds(SqlServer, text), [Drop]);
    let text = "MERGE INTO t USING s ON a = b WHEN MATCHED THEN DELETE WHEN NOT MATCHED THEN INSERT (a) VALUES (1);";
    assert_eq!(kinds(SqlServer, text), []);
}

#[test]
fn a_change_after_a_setting_of_sql_server_is_dangerous() {
    for setting in [
        "SET NOCOUNT ON",
        "SET NOCOUNT OFF",
        "SET XACT_ABORT ON",
        "SET STATISTICS IO, TIME ON",
        "SET ANSI_NULLS, QUOTED_IDENTIFIER ON",
        "SET IDENTITY_INSERT dbo.t ON",
        "SET NOCOUNT ON -- a comment\n",
        "SET ROWCOUNT 5",
        "SET @a = 1",
        "ALTER DATABASE d SET AUTO_CLOSE ON",
        "ALTER TABLE u ADD a int",
        "SET NOCOUNT ON\nGO",
        "SELECT * FROM u AS after",
    ] {
        for (kind, statement) in [
            (MissingWhere, "DELETE FROM t"),
            (MissingWhere, "UPDATE t SET a = 1"),
            (AlwaysTrueWhere, "DELETE FROM t WHERE 1 = 1"),
            (Drop, "DROP TABLE t"),
            (Truncate, "TRUNCATE TABLE t"),
            (MissingWhere, "IF 1 = 1 BEGIN DELETE FROM t END"),
        ] {
            let text = format!("{setting}\n{statement}");
            assert_eq!(kinds(SqlServer, &text), [kind], "{text}");
        }
        let text = format!("{setting}\nDELETE FROM t WHERE a = 1");
        assert_eq!(kinds(SqlServer, &text), [], "{text}");
    }
}

#[test]
fn an_action_of_a_foreign_key_is_not_dangerous() {
    for action in ["CASCADE", "NO ACTION", "SET NULL", "SET DEFAULT"] {
        let text = format!(
            "ALTER TABLE t ADD FOREIGN KEY (a) REFERENCES u (a) \
             ON UPDATE {action} ON DELETE {action}"
        );
        assert_eq!(kinds(SqlServer, &text), [], "{text}");
    }
}

#[test]
fn a_word_inside_a_statement_of_sql_server_does_not_end_it() {
    for text in [
        "UPDATE t SET a = CASE WHEN b = 1 THEN 1 ELSE 2 END WHERE c = 1",
        "UPDATE t SET a = CASE b WHEN 1 THEN CASE WHEN c = 1 THEN 1 END ELSE 2 END WHERE c = 1",
        "GRANT DELETE ON t TO u",
        "DENY UPDATE ON t TO u",
    ] {
        assert_eq!(kinds(SqlServer, text), [], "{text}");
    }
    let text = "BEGIN UPDATE t SET a = CASE WHEN b = 1 THEN 1 END END SELECT 1 WHERE 1 = 2";
    assert_eq!(kinds(SqlServer, text), [MissingWhere]);
    let text = "IF 1 = 1 UPDATE t SET a = 1 ELSE SELECT 1 WHERE 1 = 2";
    assert_eq!(kinds(SqlServer, text), [MissingWhere]);
}
