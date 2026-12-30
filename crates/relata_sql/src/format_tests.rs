use super::*;
use Dialect::{MySql, Postgres, SqlServer};

fn check(dialect: Dialect, text: &str, expected: &str) {
    let result = format(dialect, text, &FormatOptions::default());
    assert_eq!(result, expected, "\n{result}");
    let again = format(dialect, &result, &FormatOptions::default());
    assert_eq!(again, result, "the second run changed the text\n{again}");
}

#[test]
fn clauses_start_lines() {
    check(
        Postgres,
        "select a,b from t u left join v on u.id=v.id and v.x>1 where a between 1 and 2 and (b=1 or c=2) order by a limit 5 offset 2;",
        "SELECT a, b\nFROM t u\nLEFT JOIN v ON u.id = v.id\n    AND v.x > 1\nWHERE a BETWEEN 1 AND 2\n    AND (b = 1 OR c = 2)\nORDER BY a\nLIMIT 5 OFFSET 2;",
    );
}

#[test]
fn a_long_list_has_one_item_in_each_line() {
    check(
        MySql,
        "SELECT DISTINCT first_column_of_the_table, COUNT(*) AS number_of_rows, t.*, second_column, -1 FROM t",
        "SELECT DISTINCT\n    first_column_of_the_table,\n    COUNT(*) AS number_of_rows,\n    t.*,\n    second_column,\n    -1\nFROM t",
    );
}

#[test]
fn the_options_of_a_query_stay_in_its_first_line() {
    let list = "first_column_of_the_table, second_column_of_the_table, third_column_of_the_table";
    let items = "\n    first_column_of_the_table,\n    second_column_of_the_table,\n    third_column_of_the_table\nFROM t";
    for start in [
        "SELECT TOP (10) PERCENT",
        "SELECT TOP 5",
        "SELECT DISTINCT",
        "SELECT",
    ] {
        check(
            SqlServer,
            &format!("{start} {list} FROM t"),
            &format!("{start}{items}"),
        );
    }
    let start = "SELECT DISTINCT ON (a, b)";
    check(
        Postgres,
        &format!("{start} {list} FROM t"),
        &format!("{start}{items}"),
    );
    check(
        SqlServer,
        "select a from t with(nolock) cross apply f(a) order by a offset 5 rows fetch next 5 rows only option (recompile)",
        "SELECT a\nFROM t WITH (nolock)\nCROSS APPLY f(a)\nORDER BY a\nOFFSET 5 ROWS FETCH NEXT 5 ROWS ONLY\nOPTION (recompile)",
    );
}

#[test]
fn a_long_subquery_and_a_with_clause_have_their_own_lines() {
    check(
        Postgres,
        "with a as (select 1), b as (select 2) select * from a where id in (select id from b) and x = (select max(some_long_column) from another_table where c = 1)",
        "WITH a AS (\n    SELECT 1\n),\nb AS (\n    SELECT 2\n)\nSELECT *\nFROM a\nWHERE id IN (SELECT id FROM b)\n    AND x = (\n        SELECT max(some_long_column)\n        FROM another_table\n        WHERE c = 1\n    )",
    );
}

#[test]
fn changes_and_definitions() {
    check(
        MySql,
        "insert into t(a,b) values (1,2),(3,4) on duplicate key update a=values(a)",
        "INSERT INTO t(a, b)\nVALUES\n    (1, 2),\n    (3, 4)\nON DUPLICATE KEY UPDATE a = VALUES (a)",
    );
    check(
        Postgres,
        "update t set a=1,b=2 where c=3 returning *",
        "UPDATE t\nSET a = 1, b = 2\nWHERE c = 3\nRETURNING *",
    );
    check(
        Postgres,
        "delete from t where a=1",
        "DELETE FROM t\nWHERE a = 1",
    );
    check(
        MySql,
        "create table t (id int primary key, name varchar(10) not null) engine=InnoDB",
        "CREATE TABLE t (\n    id INT PRIMARY KEY,\n    name VARCHAR(10) NOT NULL\n) engine = InnoDB",
    );
}

#[test]
fn a_long_case_has_one_branch_in_each_line() {
    check(
        Postgres,
        "select case when a then 1 else 2 end from t",
        "SELECT CASE WHEN a THEN 1 ELSE 2 END\nFROM t",
    );
    check(
        Postgres,
        "select case when first_condition = 1 and b = 2 then 'first result' when second_condition then 'second result' else 'c' end from t",
        "SELECT CASE\n        WHEN first_condition = 1 AND b = 2 THEN 'first result'\n        WHEN second_condition THEN 'second result'\n        ELSE 'c'\n    END\nFROM t",
    );
}

#[test]
fn comments_stay_at_their_position() {
    check(
        Postgres,
        "-- first\nselect a, -- the a\n  b /* the b */\n-- before from\nfrom t -- end\n;\n\n\n\nselect 1 -- last",
        "-- first\nSELECT\n    a, -- the a\n    b /* the b */\n    -- before from\nFROM t -- end\n;\n\nSELECT 1 -- last",
    );
}

#[test]
fn the_case_of_names_types_and_functions_stays() {
    check(
        SqlServer,
        "select [select], Date as Value from dbo.Users",
        "SELECT [select], Date AS Value\nFROM dbo.Users",
    );
    let options = FormatOptions {
        keyword_case: KeywordCase::Lower,
        ..FormatOptions::default()
    };
    assert_eq!(
        format(MySql, "SELECT A FROM T", &options),
        "select A\nfrom T"
    );
    let options = FormatOptions {
        keyword_case: KeywordCase::Preserve,
        indent: 2,
        line_width: 10,
    };
    assert_eq!(
        format(MySql, "Select A, Bcd fROM T", &options),
        "Select\n  A,\n  Bcd\nfROM T"
    );
}

#[test]
fn a_body_keeps_its_lines() {
    let text = "create procedure p()\nbegin\n  select  1;\nend";
    check(
        MySql,
        text,
        "CREATE PROCEDURE p()\nBEGIN\n  SELECT  1;\nEND",
    );
    let text = "DELIMITER //\ncreate procedure p() begin select 1; end//\nDELIMITER ;\nselect 1;\n";
    check(
        MySql,
        text,
        "DELIMITER //\nCREATE PROCEDURE p() BEGIN SELECT 1; END//\nDELIMITER ;\nSELECT 1;\n",
    );
    check(
        SqlServer,
        "select 1\ngo\nselect 2\nGO 2\n",
        "SELECT 1\ngo\nSELECT 2\nGO 2\n",
    );
}

#[test]
fn white_space_with_a_meaning_stays() {
    // PostgreSQL joins two strings only over a line break.
    check(Postgres, "SELECT 'a'\n'b'", "SELECT 'a'\n'b'");
    // MySQL reads the name of a function only without a space.
    check(
        MySql,
        "SELECT count (1), count(1)",
        "SELECT count (1), count(1)",
    );
    check(
        MySql,
        "SELECT 1 - -1, - -1, a-1",
        "SELECT 1 - -1, - -1, a - 1",
    );
    check(
        Postgres,
        "SELECT a::int, b[1], c->>'d', e.f, ARRAY[1, 2]",
        "SELECT a::int, b[1], c->>'d', e.f, ARRAY[1, 2]",
    );
}

/// Statements with constructs that a formatter can break.
const SAMPLES: [&str; 14] = [
    "SELECT a FROM t WHERE b = 'x' -- end\n AND c = 1 /* d\n e */ OR f",
    "SELECT CASE a WHEN 1 THEN (SELECT 1 FROM b) END, ((1 + 2) * -3) FROM (SELECT * FROM (SELECT 1) x) y;;",
    "INSERT INTO t SELECT * FROM u UNION ALL SELECT 1; DELETE t FROM t JOIN u USING (a)",
    "SELECT a, /* b */ /* c */ -- d\n -- e\n f FROM g",
    "SELECT EXTRACT(year FROM a), SUM(b) OVER (PARTITION BY c ORDER BY d ROWS BETWEEN 1 PRECEDING AND CURRENT ROW) FROM e",
    "CREATE TABLE a.t (a int DEFAULT (1), -- b\n c text REFERENCES u (d) ON DELETE SET NULL); CREATE VIEW v AS SELECT 1",
    "SELECT ')' , \"(\", $$a;b$$, `c`, [d], @e, :f, ?, $1 FROM g",
    "SELECT ) END END ) FROM ( ( CASE , , WHEN",
    "SELECT 1 GO\nGO\nSELECT 2 -- GO\nGO 3\n",
    "/*!40101 SET NAMES utf8 */; /*!50000 SELECT */ 1",
    "MERGE INTO t USING s ON a = b WHEN MATCHED THEN DELETE; BEGIN; COMMIT",
    "SELECT a<-1, b<@c, d- -e, f--g\n, h*/*i*/j, k!=~l, 1..2, .5+.5",
    "WITH RECURSIVE a (b) AS (VALUES (1) UNION SELECT b + 1 FROM a) SELECT * FROM a FOR UPDATE",
    "DELIMITER ;;\nSELECT 1; SELECT 2;;\nDELIMITER ;\nSELECT # x\n 'a' 'b' 'c'",
];

#[test]
fn the_formatter_keeps_the_tokens_of_each_text_and_prefix() {
    for dialect in Dialect::ALL {
        for sample in SAMPLES {
            for (end, _) in sample.char_indices().chain([(sample.len(), ' ')]) {
                let text = &sample[..end];
                let options = FormatOptions {
                    line_width: 20,
                    ..FormatOptions::default()
                };
                let result = Printer::format(dialect, text, &options);
                assert!(
                    has_same_tokens(dialect, text, &result),
                    "{dialect:?}\n{text}\n--\n{result}"
                );
            }
        }
    }
}
