use super::*;

const TEXT: &str = "// a; b\nMATCH (n) RETURN 'x;y';\n\nCREATE (`a;b`); RETURN 1\n;;";

fn texts(selection: Range<usize>) -> Vec<&'static str> {
    let ranges = selected(TEXT, selection).into_iter();
    ranges.map(|range| &TEXT[range]).collect()
}

#[test]
fn the_cursor_selects_a_statement() {
    let all = ["MATCH (n) RETURN 'x;y'", "CREATE (`a;b`)", "RETURN 1"];
    assert_eq!(texts(0..TEXT.len()), all);
    let at = |part: &str| {
        let position = TEXT.find(part).unwrap();
        texts(position..position)
    };
    assert_eq!(at("x;y"), all[..1]);
    assert_eq!(at("\n\n"), all[..1]);
    assert_eq!(at("\nCREATE"), [""; 0]);
    assert_eq!(at("CREATE"), all[1..2]);
    assert_eq!(at("RETURN 1"), all[2..]);
    assert_eq!(texts(0..0), [""; 0]);
    let start = TEXT.find("(n)").unwrap();
    assert_eq!(texts(start..start + 10), ["(n) RETURN"]);
    for cursor in [8, 99] {
        let range = selected("RETURN 1", cursor..cursor).remove(0);
        assert_eq!(range, 0..8);
    }
}

fn access(text: &str) -> Access {
    rate(text).access
}

#[test]
fn a_statement_that_reads() {
    for text in [
        "MATCH (n) RETURN n",
        "MATCH (n) WHERE n.set = 1 AND n:Create RETURN {delete: 1, x: n.`merge`}",
        "RETURN 'CREATE', \"SET\", `DELETE` // DROP\n/* MERGE */",
        "SHOW DATABASES",
        "SHOW TRANSACTIONS YIELD transactionId",
        "MATCH (start)-[r]->(stop) RETURN start.name, stop",
        "CALL db.labels()",
        "CALL db . Labels",
        "call dbms.components() YIELD name, versions",
        "CALL db.index.fulltext.queryNodes('names', 'a') YIELD node RETURN node",
        "CALL { MATCH (n) RETURN n LIMIT 1 } RETURN n",
        "MATCH (n) CALL (n) { MATCH (n)--(m) RETURN m } RETURN m",
        "MATCH (n) WHERE n.x IN transactions RETURN n",
        "EXPLAIN CREATE (n)",
        "CYPHER 25 EXPLAIN MERGE (n)",
        "PROFILE MATCH (n) RETURN n",
        "WITH $create AS x RETURN x",
        "USE shop MATCH (start) RETURN start.name",
        "USE stop RETURN 1",
        "USE graph.byName('start') MATCH (n) RETURN n",
        "USE system SHOW USERS",
        "",
    ] {
        assert_eq!(access(text), Access::Read, "{text}");
    }
}

#[test]
fn a_statement_that_is_not_certain_to_read() {
    for text in [
        "CREATE (n)",
        "INSERT (n)",
        "MATCH (n) SET n.x = 1",
        "MATCH (n) SET n:Set",
        "MATCH (n) remove n.x",
        "MATCH (n) NODETACH DELETE n",
        "MATCH (n) FOREACH (x IN [1] | SET n.x = x)",
        "PROFILE CREATE (n)",
        "CYPHER 25 runtime=slotted PROFILE MERGE (n)",
        "CYPHER runtime=slotted START DATABASE shop",
        "STOP DATABASE shop",
        "ALTER USER neo4j SET PASSWORD 'x'",
        "GRANT ROLE a TO b",
        "TERMINATE TRANSACTIONS 'neo4j-transaction-1'",
        "SHOW TRANSACTIONS YIELD transactionId AS id TERMINATE TRANSACTIONS id",
        "LOAD CSV FROM 'file:///a.csv' AS row RETURN row",
        "CALL dbms.killConnection('bolt-1')",
        "CALL apoc.create.node([], {})",
        "CALL `db.labels`()",
        "CALL db.labels.more()",
        "CALL { MATCH (n) RETURN n } IN TRANSACTIONS RETURN 1",
        "CALL { RETURN 1 AS n } IN 3 CONCURRENT TRANSACTIONS RETURN 1",
        "CALL (n) { CREATE (m) } RETURN 1",
        "RETURN '\\u0027 CREATE (n) //'",
        // Some versions of Cypher do not replace the code before they look for texts.
        "RETURN '\\u0027' CREATE (n) //'",
        "RETURN 'not finished",
        "USE system STOP DATABASE shop",
        "USE `sys``tem` START DATABASE shop",
        "CYPHER 25 USE system GRANT ROLE a TO b",
        "PROFILE USE system ALTER DATABASE a WAIT",
        "USE GRAPH system STOP DATABASE shop",
        "USE graph STOP DATABASE shop",
        "USE (system) RENAME USER a TO b",
        "USE shop.eu DENY ACCESS ON DATABASE x TO y",
        "USE graph.byName('system') REVOKE ROLE a FROM b",
        "USE graph.byElementId(start) ENABLE SERVER 'x'",
        "USE system DRYRUN REALLOCATE DATABASES",
        "SHOW TRANSACTIONS YIELD transactionId AS a$ TERMINATE TRANSACTIONS a$",
        "PROFILE EXPLAIN TERMINATE TRANSACTIONS 'neo4j-transaction-1'",
        "EXPLAIN CYPHER 25 PROFILE MATCH (n) RETURN n",
    ] {
        assert_eq!(access(text), Access::Write, "{text}");
    }
}

#[test]
fn a_statement_can_save_its_changes_in_parts() {
    for (text, has_parts) in [
        ("CALL { CREATE (n) } IN TRANSACTIONS", true),
        ("CALL () { CREATE (n) } in 3 concurrent transactions", true),
        (
            "CALL () { CREATE (n) } IN $count CONCURRENT TRANSACTIONS OF 5 ROWS",
            true,
        ),
        (
            "CALL () { CREATE (n) } IN (1 + $count) CONCURRENT TRANSACTIONS",
            true,
        ),
        ("CREATE (n) // CALL { } IN TRANSACTIONS", false),
        ("CREATE (n {a: '} IN TRANSACTIONS'})", false),
        ("EXPLAIN CALL { CREATE (n) } IN TRANSACTIONS", false),
    ] {
        assert_eq!(rate(text).has_parts, has_parts, "{text}");
    }
}

#[test]
fn a_danger_has_a_sentence() {
    let danger = |text: &str| rate(text).danger;
    for (text, part) in [
        ("DROP DATABASE shop", "the database shop with all its data"),
        (
            "DROP COMPOSITE DATABASE a.`b c`",
            "the database a.`b c` with",
        ),
        ("DROP DATABASE $name", "the database with all its data"),
        ("DROP INDEX names IF EXISTS", "the index names."),
        ("DROP CONSTRAINT c", "the constraint c."),
        ("DROP ALIAS a FOR DATABASE", "the alias a."),
        ("CREATE OR REPLACE DATABASE shop", "the database shop with"),
        ("CREATE OR REPLACE USER leo", "the user leo, if it exists"),
        ("MATCH (n) DELETE n", "no WHERE"),
        ("MATCH (n) DETACH DELETE n", "It has no WHERE"),
        (
            "MATCH (n) WHERE n.x = 1 DETACH DELETE n",
            "their relationships",
        ),
    ] {
        let sentence = danger(text).unwrap_or_default();
        assert!(sentence.contains(part), "{text}: {sentence}");
    }
    for text in [
        "MATCH (n) WHERE n.x = 1 DELETE n",
        "CREATE (n:Drop {detach: 1})",
        "EXPLAIN MATCH (n) DETACH DELETE n",
        "CREATE INDEX IF NOT EXISTS FOR (n:A) ON (n.x)",
    ] {
        assert_eq!(danger(text), None, "{text}");
    }
}

#[test]
fn a_mode_leaves_the_statement() {
    let (mode, text) = without_mode("CYPHER 25 profile MATCH (n) RETURN n.explain");
    assert_eq!(
        (mode, text.as_str()),
        (
            Mode::Profile,
            "CYPHER 25         MATCH (n) RETURN n.explain"
        )
    );
    let (mode, text) = without_mode("RETURN 1");
    assert_eq!((mode, text.as_str()), (Mode::Run, "RETURN 1"));
    assert_eq!(without_mode("explain RETURN 1").0, Mode::Explain);
}

#[test]
fn a_condition_has_no_clause() {
    for text in [
        "",
        "// everything",
        "n.total > 100",
        "n.name STARTS WITH 'A' OR n.name ends with \")\"",
        "n.`or` = 1 AND n.limit IN [1, 2] AND n.order <> {return: 1}.return",
        "EXISTS { MATCH (n)--(m) WHERE m.x = 1 RETURN m } // done",
        "COUNT { (n)-->() } > (2 /* ( */)",
        "n:Customer|`Match`",
        "any(x IN n.tags WHERE x = 'a') AND [x IN n.tags WHERE x > 1] = []",
    ] {
        assert_eq!(check(text), Ok(()), "{text}");
    }
}

#[test]
fn a_problem_of_a_condition_has_a_position() {
    for (text, part) in [
        ("n.x = 1 RETURN n", "RETURN"),
        ("n.x = 1 WITH n", "WITH"),
        ("n.x = 1) RETURN (n", ")"),
        ("(n.x = 1", "("),
        ("[1}", "}"),
        ("n.x = 'a", "'"),
        ("n.x = 1 /* a", "/"),
        ("n.x = 1;", ";"),
        ("true UNION MATCH (m)", "UNION"),
        ("true DELETE n", "DELETE"),
        ("EXISTS { CREATE (m) }", "CREATE"),
        ("EXISTS { CALL dbms.killConnection('a') }", "CALL"),
        ("true ORDER BY n.x", "ORDER"),
        ("true WHERE n.x", "WHERE"),
    ] {
        let problem = check(text).unwrap_err();
        assert_eq!(&text[problem.range], part, "{text}");
    }
    let text = "n.x = '\\u0027) RETURN n //'";
    assert_eq!(check(text).unwrap_err().range, 0..text.len());
    let text = "n.x = '\\u0027' DELETE n //'";
    assert_eq!(&text[check(text).unwrap_err().range], "DELETE");
}
