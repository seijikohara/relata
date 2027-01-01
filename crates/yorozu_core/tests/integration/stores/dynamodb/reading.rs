//! Reads items.

use std::collections::HashSet;

use yorozu_core::{Control, Data, DataStore, DocumentQuery, Error, Mark, Place};

use super::{TestServer, all, find, index, parse, read, table};

/// A table with an index that contains only the keys.
const MANY: &str = r#"{"TableName": "many", "BillingMode": "PAY_PER_REQUEST",
    "KeySchema": [{"AttributeName": "id", "KeyType": "HASH"}],
    "AttributeDefinitions": [{"AttributeName": "id", "AttributeType": "S"},
        {"AttributeName": "status", "AttributeType": "S"}],
    "GlobalSecondaryIndexes": [{"IndexName": "by-status",
        "KeySchema": [{"AttributeName": "status", "KeyType": "HASH"}],
        "Projection": {"ProjectionType": "KEYS_ONLY"}}]}"#;

/// Reads all pages, and returns the number of items of each one.
fn read_pages(store: &DataStore, place: &Place, page_size: usize) -> (Vec<usize>, usize) {
    let documents = store.documents().unwrap();
    let query = DocumentQuery { page_size, ..all() };
    let (mut counts, mut ids) = (Vec::new(), HashSet::new());
    let mut next: Option<Mark> = None;
    loop {
        let page = documents.page(place, &query, next.as_ref(), &Control::default());
        let page = page.unwrap();
        counts.push(page.documents.len());
        ids.extend(page.documents.iter().map(|item| item.id.to_text()));
        next = page.next;
        if next.is_none() {
            return (counts, ids.len());
        }
    }
}

#[test]
#[ignore = "needs a server, see docs/development.md"]
fn a_list_continues_after_each_page() {
    let server = TestServer::shared();
    server.call("CreateTable", MANY);
    let place = table("many");
    for id in 0..250 {
        let status = if id % 2 == 0 { "open" } else { "paid" };
        let item = format!(
            r#"{{"id": {{"S": "{id}"}}, "n": {{"N": "{id}"}}, "status": {{"S": "{status}"}}}}"#
        );
        server.put("many", &item);
    }
    let store = server.open();
    assert_eq!(read_pages(&store, &place, 100), (vec![100, 100, 50], 250));
    let index = index("many", "by-status");
    assert_eq!(read_pages(&store, &index, 100), (vec![100, 100, 50], 250));
    // The index contains only the keys, and its items show the key of the table.
    let item = read(&store, &index, &all()).remove(0);
    assert_eq!(item.value.fields().unwrap().len(), 2);
    assert!(item.id.get("id").is_some());

    let documents = store.documents().unwrap();
    let control = Control::default();
    assert_eq!(documents.count(&place, "", &control), Ok(250));
    assert_eq!(documents.count(&index, "", &control), Ok(250));
    assert_eq!(
        documents.count(&place, "status = 'paid'", &control),
        Ok(125)
    );
}

#[test]
#[ignore = "needs a server, see docs/development.md"]
fn a_condition_selects_the_items() {
    let server = TestServer::shared();
    let place = server.create("selected");
    for id in ["1", "2", "42", "it's"] {
        let item = format!(r#"{{"id": {{"S": "{id}"}}, "n": {{"N": "7"}}}}"#);
        server.put("selected", &item);
    }
    let store = server.open();
    let documents = store.documents().unwrap();
    let select = |filter: &str| {
        let query = DocumentQuery {
            filter: filter.to_owned(),
            ..all()
        };
        read(&store, &place, &query).len()
    };
    assert_eq!(select(&documents.example(&place)), 1);
    assert_eq!(select("id = '2'"), 1);
    assert_eq!(select("id = '3'"), 0);
    // Moto reads the value of `n = 7` as a text.
    assert_eq!(select("n >= 7"), 4);
    assert_eq!(select("n > 7"), 0);
    let error = documents.count(&place, "id = '1'; id", &Control::default());
    assert!(matches!(error, Err(Error::Syntax(_))), "{error:?}");
    let error = documents.count(&table("absent"), "id = '1'", &Control::default());
    let Err(Error::Server(error)) = error else {
        panic!("{error:?} is no message of the server");
    };
    assert_eq!(error.code, "ResourceNotFoundException");
}

#[test]
#[ignore = "needs a server, see docs/development.md"]
fn each_type_keeps_its_value() {
    let server = TestServer::shared();
    let place = server.create("types");
    server.put(
        "types",
        r#"{"id": {"S": "1"}, "text": {"S": "受注 \"7\"\n"}, "empty": {"S": ""},
        "number": {"N": "12345678901234567890123456789012345678"},
        "small": {"N": "-0.00000000000000000012345678901234567891"},
        "yes": {"BOOL": true}, "nothing": {"NULL": true}, "binary": {"B": "AAH/"},
        "texts": {"SS": ["a", "b"]}, "numbers": {"NS": ["1", "2.5"]}, "binaries": {"BS": ["AQ=="]},
        "list": {"L": [{"S": "x"}, {"N": "1"}, {"L": []}]},
        "map": {"M": {"z": {"M": {}}, "a": {"SS": ["c"]}}}}"#,
    );
    let store = server.open();
    let item = find(&store, &place, "1").unwrap();
    let expected = parse(
        r#"{"id": "1", "binaries": BinarySet(["AQ=="]), "binary": Binary("AAH/"), "empty": "",
        "list": ["x", 1, []], "map": {"a": StringSet(["c"]), "z": {}}, "nothing": null,
        "number": 12345678901234567890123456789012345678, "numbers": NumberSet([1, 2.5]),
        "small": -0.00000000000000000012345678901234567891,
        "text": "受注 \"7\"\n", "texts": StringSet(["a", "b"]), "yes": true}"#,
    );
    assert_eq!(item.value, expected);
    assert_eq!(item.id, parse(r#"{"id": "1"}"#));
    assert_eq!(item.version, None);

    // The server accepts a copy of each value.
    let Data::Object(mut fields) = item.value.clone() else {
        panic!("{item:?} is no object");
    };
    fields[0].1 = Data::text("2");
    let copy = Data::Object(fields);
    super::changes::insert(&store, &place, copy.clone());
    assert_eq!(find(&store, &place, "2").unwrap().value, copy);
}
