use scylla::cluster::metadata::{ColumnType, NativeType};

use super::{
    super::super::{
        request::Read,
        table::{Column, Role, TableKind},
    },
    *,
};

fn table(columns: &[&str]) -> Arc<Table> {
    let columns = columns.iter().map(|name| Column {
        name: (*name).to_owned(),
        kind: ColumnType::Native(NativeType::Int),
        role: Role::Regular,
        has_parts: false,
    });
    Arc::new(Table {
        kind: TableKind::Table,
        lifetime: 0,
        columns: columns.collect(),
    })
}

fn learn(names: &Names, keyspace: Option<&str>, found: &[&str]) {
    let read = match keyspace {
        None => Read::schema("system_schema", "keyspaces", &["keyspace_name"], &[]),
        Some(keyspace) => {
            let owner = [("keyspace_name", keyspace)];
            Read::schema("system_schema", "tables", &["table_name"], &owner)
        }
    };
    let rows: Vec<_> = found.iter().map(|name| vec![Data::text(*name)]).collect();
    names.learn(read.list().unwrap(), &rows);
}

/// Returns the replaced text and the suggestions at the sign `^`.
fn suggest(marked: &str) -> (String, Vec<String>) {
    let names = Names::default();
    learn(&names, None, &["shop", "Stock"]);
    learn(&names, Some("shop"), &["orders", "Old orders"]);
    learn(&names, Some("Stock"), &["items"]);
    let tables = [
        (["shop", "orders"], table(&["id", "total", "Zip code"])),
        (["Stock", "items"], table(&["id", "title"])),
    ];
    let tables = tables.map(|(path, table)| (path.map(str::to_owned).to_vec(), table));
    let known = Known {
        names: &names,
        tables: &tables.into_iter().collect(),
        keyspace: Some("shop"),
    };
    let offset = marked.find('^').unwrap();
    let text = marked.replace('^', "");
    let found = known.suggest(&text, offset);
    let inserts = found.candidates.into_iter().map(|item| item.insert);
    (text[found.range].to_owned(), inserts.collect())
}

fn check(marked: &str, replaced: &str, expected: &[&str]) {
    let (range, found) = suggest(marked);
    assert_eq!(range, replaced, "{marked}");
    assert_eq!(found, expected, "{marked}");
}

#[test]
fn a_place_in_a_statement_decides_the_names() {
    check("SEL^", "SEL", &["SELECT", "SELECT JSON"]);
    check("SELECT 1; trunc^", "trunc", &["TRUNCATE"]);
    check("BEGIN BATCH upd^", "upd", &["UPDATE"]);
    let tables = ["\"Old orders\"", "orders", "\"Stock\"", "shop"];
    check("SELECT * FROM ^", "", &tables);
    check(
        "UPDATE ord^ SET a = 1",
        "ord",
        &["orders", "\"Old orders\""],
    );
    check("DROP TABLE IF EXISTS sh^op", "shop", &["shop"]);
    check("DESC ord^", "ord", &["orders", "\"Old orders\""]);
    check("SELECT * FROM shop.^", "", &["\"Old orders\"", "orders"]);
    check("SELECT * FROM \"Stock\".it^", "it", &["items"]);
    check("SELECT * FROM stock.^", "", &[]);
    check("DROP KEYSPACE ^", "", &["\"Stock\"", "shop"]);
    check("SELECT * FROM \"Old^\"", "\"Old\"", &["\"Old orders\""]);
}

#[test]
fn the_tables_of_the_statement_decide_the_columns() {
    check("SELECT titl^ FROM \"Stock\".items", "titl", &["title"]);
    check("SELECT titl^ FROM orders", "titl", &[]);
    check("SELECT titl^; SELECT 1 FROM orders", "titl", &["title"]);
    check("SELECT \"zi^", "\"zi", &["\"Zip code\""]);
    check(
        "SELECT * FROM orders WHERE to^",
        "to",
        &[
            "total",
            "toDate",
            "toTimestamp",
            "token",
            "TO",
            "INSERT INTO",
            "INTO",
        ],
    );
    check(
        "SELECT * FROM orders WHERE a = 1 filt^",
        "filt",
        &["ALLOW FILTERING"],
    );
}

#[test]
fn a_text_and_a_comment_have_no_suggestions() {
    for text in [
        "SELECT 'a^",
        "SELECT $$a^",
        "-- sel^",
        "SELECT 1 // sel^",
        "/* sel^",
    ] {
        assert!(suggest(text).1.is_empty(), "{text}");
    }
    assert!(!suggest("-- a\nSEL^").1.is_empty());
    assert!(!suggest("/* a */SEL^").1.is_empty());
}
