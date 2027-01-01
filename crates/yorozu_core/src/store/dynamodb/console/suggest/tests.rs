use super::*;
use crate::{Place, PlaceKind};

fn known() -> Known {
    let known = Known::default();
    let entry = |kind, path: &[&str]| PlaceEntry {
        place: Place::new(kind, path.iter().copied()),
        count: None,
        is_system: false,
    };
    known.learn_places(&[
        entry(PlaceKind::Table, &["orders"]),
        entry(PlaceKind::SecondaryIndex, &["orders", "by-status"]),
        entry(PlaceKind::Table, &["a\"b"]),
    ]);
    let item = |text: &str| Data::parse(text).unwrap();
    known.learn_items("orders", &[item("{id: 1, status: 2}"), item("{total: 3}")]);
    known.learn_items("users", &[item("{name: 1, state: 2}")]);
    known
}

/// Returns the replaced text, and the texts of the candidates. The sign ^ is the cursor.
fn suggest(marked: &str, selected: Option<&str>) -> (String, Vec<String>) {
    let offset = marked.find('^').unwrap();
    let text = marked.replacen('^', "", 1);
    let keys = |table: &str| match table {
        "orders" => vec!["id".to_owned()],
        _ => Vec::new(),
    };
    let found = known().suggest(&text, offset, selected, &keys);
    let inserts = found.candidates.into_iter().map(|item| item.insert);
    (text[found.range].to_owned(), inserts.collect())
}

fn check(marked: &str, replaced: &str, expected: &[&str]) {
    let (range, found) = suggest(marked, None);
    assert_eq!(range, replaced, "{marked}");
    assert_eq!(found, expected, "{marked}");
}

#[test]
fn a_command_starts_with_a_word_or_an_operation() {
    check("sel^", "sel", &["SELECT"]);
    check(
        "SELECT 1; upd^",
        "upd",
        &[
            "UPDATE",
            "UpdateContinuousBackups",
            "UpdateContributorInsights",
            "UpdateGlobalTable",
            "UpdateGlobalTableSettings",
            "UpdateItem",
            "UpdateKinesisStreamingDestination",
            "UpdateTable",
            "UpdateTableReplicaAutoScaling",
            "UpdateTimeToLive",
        ],
    );
    check("ListTables\nscan^", "scan", &["Scan"]);
    check(
        "Scan {} -- a\nins^ert",
        "insert",
        &[
            "INSERT INTO",
            "DescribeContributorInsights",
            "ListContributorInsights",
            "UpdateContributorInsights",
        ],
    );
    let (_, found) = suggest("^", None);
    assert_eq!(found[0], "SELECT");
    assert!(found.contains(&"CreateTable".to_owned()));
    assert_eq!(suggest("ListTables\n^", None).1, found);
}

#[test]
fn a_table_follows_some_words() {
    let all = [r#""orders""#, r#""orders"."by-status""#, r#""a""b""#];
    check("SELECT * FROM ^", "", &all);
    check("SELECT * FROM \"ord^ers\" WHERE", "\"orders\"", &all[..2]);
    check("SELECT * FROM \"orders\".^", "", &[r#""by-status""#]);
    check("SELECT * FROM orders.\"by^", "\"by", &[r#""by-status""#]);
    check("UPDATE ord^", "ord", &[r#""orders""#]);
    check("INSERT INTO /* x */ ord^", "ord", &[r#""orders""#]);
    check("delete from ^", "", &[r#""orders""#, r#""a""b""#]);
}

#[test]
fn a_statement_has_attributes_and_functions() {
    check("SELECT sta^ FROM \"orders\"", "sta", &[r#""status""#]);
    check("SELECT \"sta^\" FROM \"users\"", "\"sta\"", &[r#""state""#]);
    check("SELECT sta^", "sta", &[r#""state""#, r#""status""#]);
    check("SELECT * FROM orders WHERE beg^", "beg", &["begins_with"]);
    check(
        "SELECT * FROM orders WHERE a is^",
        "is",
        &[
            "IS MISSING",
            "IS NOT MISSING",
            "IS NOT NULL",
            "IS NULL",
            "EXISTS",
            "list_append",
        ],
    );
    // The key comes first.
    let (_, found) = suggest("SELECT ^ FROM orders", None);
    assert_eq!(found[..3], [r#""id""#, r#""status""#, r#""total""#]);
    // The open table decides for a statement without a table.
    let (_, found) = suggest("SELECT sta^", Some("users"));
    assert_eq!(found, [r#""state""#]);
}

#[test]
fn a_body_has_fields_and_names() {
    check("Query {\"KeyC^", "KeyC", &["KeyConditionExpression"]);
    check(
        "Query {\"Limit\": 1, keyc^}",
        "keyc",
        &["\"KeyConditionExpression\""],
    );
    check("Query {\"TableName\": \"^\"}", "", &["orders", "a\\\"b"]);
    check("Query {\"TableName\": \"ord^ers\"}", "orders", &["orders"]);
    check("Query {\"IndexName\": ^", "", &["\"by-status\""]);
    check("X {\"KeySchema\": [{\"KeyT^", "KeyT", &["KeyType"]);
    check("X {\"a\": [1, {}], \"KeyT^", "KeyT", &["KeyType"]);
}

#[test]
fn some_places_have_no_suggestions() {
    for text in [
        "SELECT 'sta^",
        "-- sel^",
        "/* sel^",
        "SELECT 1 -- sta^",
        "SELECT 1 /* sta^",
        "SELECT \"a\".sta^ FROM orders",
        "Scan ^",
        "Scan {\"a\": [1, \"Key^",
        "Scan {\"Limit\": ^",
        "Scan {\"a\" Key^",
        "SELCT * FROM ^",
    ] {
        let (_, found) = suggest(text, None);
        assert!(found.is_empty(), "{text}: {found:?}");
    }
}
