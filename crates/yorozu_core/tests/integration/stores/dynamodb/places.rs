//! Lists and describes the places.

use yorozu_core::{Control, DataStore, Error, Listing, Place, PlaceKind, Structure};

use super::{REGION, TestServer, index, table};

/// The fields for a table with a sort key and both kinds of indexes.
const ORDERS: &str = r#""KeySchema": [{"AttributeName": "customer", "KeyType": "HASH"},
        {"AttributeName": "number", "KeyType": "RANGE"}],
    "AttributeDefinitions": [{"AttributeName": "customer", "AttributeType": "S"},
        {"AttributeName": "number", "AttributeType": "N"},
        {"AttributeName": "status", "AttributeType": "S"},
        {"AttributeName": "created", "AttributeType": "S"}],
    "ProvisionedThroughput": {"ReadCapacityUnits": 5, "WriteCapacityUnits": 3},
    "GlobalSecondaryIndexes": [{"IndexName": "by-status",
        "KeySchema": [{"AttributeName": "status", "KeyType": "HASH"}],
        "Projection": {"ProjectionType": "INCLUDE", "NonKeyAttributes": ["total"]},
        "ProvisionedThroughput": {"ReadCapacityUnits": 2, "WriteCapacityUnits": 1}}],
    "LocalSecondaryIndexes": [{"IndexName": "by-date",
        "KeySchema": [{"AttributeName": "customer", "KeyType": "HASH"},
            {"AttributeName": "created", "KeyType": "RANGE"}],
        "Projection": {"ProjectionType": "ALL"}}]"#;

fn describe(store: &DataStore, place: &Place) -> Structure {
    let structure = store.structure(place, &Control::default());
    structure.unwrap_or_else(|error| panic!("{error}"))
}

fn listing<'a>(structure: &'a Structure, title: &str) -> &'a Listing {
    let mut listings = structure.listings.iter();
    let listing = listings.find(|listing| listing.title == title);
    listing.unwrap_or_else(|| panic!("no {title} in {structure:?}"))
}

fn setting<'a>(structure: &'a Structure, name: &str) -> &'a str {
    let mut rows = listing(structure, "Settings").rows.iter();
    rows.find(|row| row[0] == name).map_or("", |row| &row[1])
}

fn fill(server: &TestServer, name: &str) {
    server.call(
        "CreateTable",
        &format!(r#"{{"TableName": "{name}", {ORDERS}}}"#),
    );
    for (number, status) in [(1, "open"), (2, "paid")] {
        let item = format!(
            r#"{{"customer": {{"S": "a"}}, "number": {{"N": "{number}"}},
            "status": {{"S": "{status}"}}, "created": {{"S": "2026"}}}}"#
        );
        server.put(name, &item);
    }
    // The index does not contain an item without the attribute.
    server.put(name, r#"{"customer": {"S": "b"}, "number": {"N": "3"}}"#);
}

#[test]
#[ignore = "needs a server, see docs/development.md"]
fn a_store_lists_the_tables_with_their_indexes() {
    let server = TestServer::shared();
    fill(&server, "listed");
    // The server returns at most 100 names in one answer.
    for number in 0..105 {
        server.create(&format!("listed-{number:03}"));
    }
    let store = server.open();
    let info = store.info();
    assert_eq!(
        (info.product.as_str(), info.version.as_str()),
        ("DynamoDB", "2012-08-10")
    );
    assert_eq!(info.database.as_deref(), Some(REGION));
    let places = store.places(None, &Control::default()).unwrap();
    let count = |place: &Place| {
        let mut entries = places.iter();
        let entry = entries.find(|entry| &entry.place == place);
        entry.unwrap_or_else(|| panic!("no {place:?}")).count
    };
    assert_eq!(count(&table("listed")), Some(3));
    assert_eq!(count(&table("listed-104")), Some(0));
    let positions = [
        table("listed"),
        index("listed", "by-status"),
        index("listed", "by-date"),
    ];
    let positions = positions.map(|place| places.iter().position(|entry| entry.place == place));
    let first = positions[0].unwrap();
    assert_eq!(positions, [Some(first), Some(first + 1), Some(first + 2)]);
    assert_eq!(places[first + 1].place.kind, PlaceKind::SecondaryIndex);
    let inner = store.places(Some(&table("listed")), &Control::default());
    assert!(inner.unwrap().is_empty());
}

#[test]
#[ignore = "needs a server, see docs/development.md"]
fn a_store_describes_a_table_and_its_indexes() {
    let server = TestServer::shared();
    fill(&server, "described");
    server.call(
        "UpdateTimeToLive",
        r#"{"TableName": "described",
            "TimeToLiveSpecification": {"AttributeName": "end", "Enabled": true}}"#,
    );
    server.call(
        "UpdateContinuousBackups",
        r#"{"TableName": "described",
            "PointInTimeRecoverySpecification": {"PointInTimeRecoveryEnabled": true}}"#,
    );
    let store = server.open();
    let structure = describe(&store, &table("described"));
    assert_eq!(
        listing(&structure, "Keys").rows,
        [
            ["customer", "Text", "Partition key"],
            ["number", "Number", "Sort key"]
        ]
    );
    let global = &listing(&structure, "Global secondary indexes").rows;
    assert_eq!(global[0][..2], ["by-status", "status (partition key)"]);
    let local = &listing(&structure, "Local secondary indexes").rows;
    assert_eq!(
        local[0][..3],
        [
            "by-date",
            "customer (partition key), created (sort key)",
            "All"
        ]
    );
    for (name, expected) in [
        ("State", "ACTIVE"),
        ("Items", "3"),
        ("Stream", "Off"),
        ("Time to live", "end"),
        ("Deletion protection", "Off"),
        ("Point-in-time recovery", "On"),
    ] {
        assert_eq!(setting(&structure, name), expected, "{name}");
    }
    let attributes = listing(&structure, "Attributes");
    assert!(attributes.note.as_ref().unwrap().contains("3 items"));
    let status = attributes.rows.iter().find(|row| row[0] == "status");
    assert_eq!(status.unwrap()[2], "66%");

    let structure = describe(&store, &index("described", "by-status"));
    assert_eq!(listing(&structure, "Keys").rows[0][0], "status");
    assert_eq!(setting(&structure, "Type"), "Global");
    assert_eq!(structure.definition, None);

    let control = Control::default();
    for place in [table("absent"), index("described", "absent")] {
        let error = store.structure(&place, &control).unwrap_err();
        assert!(
            matches!(error, Error::Server(_) | Error::NotPossible(_)),
            "{error:?}"
        );
    }
}

#[test]
#[ignore = "needs a server, see docs/development.md"]
fn the_server_accepts_the_definition_of_a_table() {
    let server = TestServer::shared();
    fill(&server, "defined");
    let store = server.open();
    let definition = describe(&store, &table("defined")).definition.unwrap();
    let body = definition.strip_prefix("CreateTable").unwrap();
    server.call(
        "CreateTable",
        &body.replacen("\"defined\"", "\"defined-copy\"", 1),
    );
    let copy = describe(&store, &table("defined-copy")).definition.unwrap();
    assert_eq!(
        copy.replacen("\"defined-copy\"", "\"defined\"", 1),
        definition
    );
}
