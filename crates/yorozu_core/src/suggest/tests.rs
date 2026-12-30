use super::*;
use crate::{ColumnDefinition, Engine, ForeignKey, Kind, TableName};
use CandidateKind::{Column, CommonTable, Condition, Function, Keyword, Schema, Table};

fn name(schema: &str, name: &str) -> TableName {
    TableName {
        schema: schema.to_owned(),
        name: name.to_owned(),
    }
}

fn definition(name: &str) -> ColumnDefinition {
    ColumnDefinition {
        name: name.to_owned(),
        type_name: "int".to_owned(),
        kind: Kind::Integer,
        is_nullable: true,
        default: None,
        generated: None,
        is_auto_increment: false,
        comment: None,
    }
}

fn key(table: TableName, columns: &[&str], target: TableName, targets: &[&str]) -> ForeignKey {
    let names = |names: &[&str]| names.iter().map(|name| (*name).to_owned()).collect();
    ForeignKey {
        name: String::new(),
        table,
        columns: names(columns),
        target,
        target_columns: names(targets),
        on_update: String::new(),
        on_delete: String::new(),
    }
}

fn catalog(engine: Engine) -> Catalog {
    let mut catalog = Catalog::new(engine, vec!["public".to_owned()]);
    let tables = [
        ("addresses", vec!["id", "city"]),
        ("customers", vec!["id", "name", "Full Name", "address_id"]),
        ("lines", vec!["order_id", "line", "note"]),
        (
            "orders",
            vec!["id", "customer_id", "customer_name", "total"],
        ),
        ("people", vec!["id", "boss_id"]),
        ("shipments", vec!["id", "order_id", "line"]),
        ("order", vec!["sort"]),
    ];
    let tables = tables.map(|(table, columns)| {
        let columns = columns.into_iter().map(definition).collect();
        (name("public", table), columns)
    });
    let table = |table| name("public", table);
    let keys = vec![
        key(
            table("customers"),
            &["address_id"],
            table("addresses"),
            &["id"],
        ),
        key(
            table("orders"),
            &["customer_id"],
            table("customers"),
            &["id"],
        ),
        key(table("lines"), &["order_id"], table("orders"), &["id"]),
        key(table("people"), &["boss_id"], table("people"), &["id"]),
        key(
            table("shipments"),
            &["order_id", "line"],
            table("lines"),
            &["order_id", "line"],
        ),
    ];
    catalog.set_schema("public", tables.into(), keys);
    let logs = vec![(name("audit", "logs"), vec![definition("message")])];
    catalog.set_schema("audit", logs, Vec::new());
    catalog
}

/// Suggests at the mark `|`. Returns the kinds and the inserted texts.
fn suggest(marked: &str) -> Vec<(CandidateKind, String)> {
    suggest_in(Engine::PostgreSql, marked)
}

fn suggest_in(engine: Engine, marked: &str) -> Vec<(CandidateKind, String)> {
    let offset = marked.find('|').unwrap();
    let text = marked.replacen('|', "", 1);
    let suggestions = catalog(engine).suggest(&text, offset);
    let candidates = suggestions.candidates.into_iter();
    candidates.map(|item| (item.kind, item.insert)).collect()
}

/// Returns the inserted texts of one kind.
fn only(kind: CandidateKind, marked: &str) -> Vec<String> {
    let found = suggest(marked)
        .into_iter()
        .filter(|(item, _)| *item == kind);
    found.map(|(_, text)| text).collect()
}

#[test]
fn a_candidate_replaces_the_complete_word() {
    let text = "SELECT * FROM cusXX WHERE 1 = 1";
    let suggestions = catalog(Engine::PostgreSql).suggest(text, 17);
    assert_eq!(&text[suggestions.range], "cusXX");
    let expected = Candidate {
        label: "customers".to_owned(),
        insert: "customers".to_owned(),
        kind: Table,
        detail: "public".to_owned(),
    };
    assert_eq!(suggestions.candidates, [expected]);
}

#[test]
fn a_name_gets_quotation_marks_if_it_needs_them() {
    let insert = |engine, marked| suggest_in(engine, marked).swap_remove(0).1;
    assert_eq!(
        insert(Engine::PostgreSql, "SELECT * FROM order|"),
        "\"order\""
    );
    assert_eq!(insert(Engine::MySql, "SELECT * FROM order|"), "`order`");
    assert_eq!(
        insert(Engine::SqlServer, "SELECT * FROM [order|]"),
        "[order]"
    );
    assert_eq!(
        insert(Engine::Sqlite, "SELECT c.full| FROM customers c"),
        "\"Full Name\""
    );
}

#[test]
fn columns_belong_to_the_tables_of_the_statement() {
    let found = suggest("SELECT | FROM customers c");
    let names = ["id", "name", "\"Full Name\"", "address_id"];
    let expected = names.map(|name| (Column, name.to_owned()));
    assert_eq!(found[..4], expected);
    assert!(found[4..].iter().all(|(kind, _)| *kind != Column));
    assert_eq!(only(Column, "SELECT c.| FROM customers c"), names);
    assert_eq!(
        only(Column, "SELECT x.| FROM customers c"),
        Vec::<String>::new()
    );
    // Several tables have the column.
    assert_eq!(
        only(Column, "SELECT id| FROM customers c JOIN orders ON true"),
        ["c.id", "orders.id", "address_id", "customer_id"]
    );
    // A list of columns accepts no table.
    assert_eq!(only(Column, "INSERT INTO people (|"), ["id", "boss_id"]);
    assert_eq!(only(Column, "UPDATE people SET b|"), ["boss_id"]);
    assert_eq!(
        only(Column, "SELECT 1 FROM shipments JOIN lines USING (|"),
        ["id", "order_id", "line", "note"]
    );
}

#[test]
fn columns_are_known_before_the_table() {
    assert_eq!(only(Column, "SELECT tot|"), ["total"]);
    assert_eq!(only(Column, "SELECT people.|"), ["id", "boss_id"]);
    assert_eq!(only(Column, "SELECT |"), Vec::<String>::new());
}

#[test]
fn queries_give_columns_too() {
    let text = "WITH recent AS (SELECT id, total AS amount FROM orders) SELECT ";
    let found = only(Column, &format!("{text}r.| FROM recent r"));
    assert_eq!(found, ["id", "amount"]);
    let found = suggest(&format!("{text}1 FROM re|"));
    assert_eq!(found[0], (CommonTable, "recent".to_owned()));
    let found = only(Column, "SELECT s.| FROM (SELECT city FROM addresses) s");
    assert_eq!(found, ["city"]);
}

#[test]
fn a_schema_selects_its_tables() {
    assert_eq!(
        suggest("SELECT * FROM audit.|"),
        [(Table, "logs".to_owned())]
    );
    assert_eq!(
        suggest("SELECT * FROM lo|"),
        [(Table, "audit.logs".to_owned())]
    );
    assert_eq!(
        suggest("SELECT * FROM aud|"),
        [(Schema, "audit".to_owned())]
    );
    assert_eq!(only(Column, "SELECT l.| FROM audit.logs l"), ["message"]);
}

#[test]
fn related_tables_are_first_in_a_join() {
    let found = only(Table, "SELECT * FROM orders o JOIN |");
    assert_eq!(found[..3], ["customers", "lines", "addresses"]);
    let candidates = catalog(Engine::PostgreSql)
        .suggest("SELECT * FROM orders o JOIN ", 28)
        .candidates;
    let details: Vec<&str> = candidates[..3].iter().map(|item| &*item.detail).collect();
    let expected = [
        "o.customer_id = customers.id",
        "lines.order_id = o.id",
        "public",
    ];
    assert_eq!(details, expected);
}

#[test]
fn conditions_are_first_after_on() {
    let first = |marked: &str| only(Condition, marked);
    let marked = "SELECT * FROM orders JOIN customers ON |";
    let condition = "orders.customer_id = customers.id";
    assert_eq!(suggest(marked)[0], (Condition, condition.to_owned()));
    assert_eq!(first(marked), [condition]);
    // Only the conditions of the joined table fit.
    let from = "SELECT * FROM orders o JOIN lines l ON true JOIN customers c";
    assert_eq!(first(&format!("{from} ON |")), ["o.customer_id = c.id"]);
    assert_eq!(first(&format!("{from} ON (|")), ["o.customer_id = c.id"]);
    assert_eq!(first(&format!("{from} ON o.|")), ["customer_id = c.id"]);
    assert_eq!(first(&format!("{from} ON c.|")), ["id = o.customer_id"]);
    assert_eq!(
        first(&format!("{from} ON true WHERE |")),
        Vec::<String>::new()
    );
    // A table can refer to itself, and a key can have two columns.
    assert_eq!(
        first("SELECT * FROM people a JOIN people b ON |"),
        ["a.boss_id = b.id", "b.boss_id = a.id"]
    );
    assert_eq!(
        first("SELECT * FROM lines JOIN shipments AS \"S 1\" ON |"),
        ["\"S 1\".order_id = lines.order_id AND \"S 1\".line = lines.line"]
    );
}

#[test]
fn the_best_fit_is_first() {
    let found = suggest("SELECT na| FROM customers JOIN orders ON true");
    let texts: Vec<&str> = found.iter().map(|(_, text)| text.as_str()).collect();
    assert_eq!(texts[0], "name");
    let place = |text| texts.iter().position(|item| *item == text).unwrap();
    assert!(place("name") < place("NATURAL"));
    assert!(place("NATURAL") < place("customer_name"));
}

#[test]
fn words_belong_to_the_dialect() {
    assert!(suggest("SELECT COAL|").contains(&(Function, "COALESCE".to_owned())));
    assert!(suggest("SEL|").contains(&(Keyword, "SELECT".to_owned())));
    assert_eq!(suggest("SELECT 'cus|"), []);
    assert_eq!(suggest("CALL |"), []);
}

#[test]
fn an_answer_has_a_limit() {
    let mut catalog = Catalog::new(Engine::MySql, vec!["shop".to_owned()]);
    catalog.add_schema("other");
    let tables = (0..1_000).map(|number| (name("shop", &format!("t{number:03}")), Vec::new()));
    catalog.set_schema("shop", tables.collect(), Vec::new());
    let candidates = catalog.suggest("SELECT * FROM ", 14).candidates;
    assert_eq!(candidates.len(), MAX_CANDIDATES);
    assert_eq!(candidates[0].insert, "t000");
    assert_eq!(candidates[199].insert, "t199");
}

#[test]
fn no_position_fails() {
    let text = "SELECT é.\"a FROM orders ö JOIN \"x\" ON ö.] ON \" ON ` ( .";
    let catalog = catalog(Engine::PostgreSql);
    for offset in 0..=text.len() + 1 {
        let range = catalog.suggest(text, offset).range;
        assert!(range.start <= range.end);
    }
}
