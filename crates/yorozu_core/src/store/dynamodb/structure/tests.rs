use super::*;

/// The fields follow the example of the documentation for `DescribeTable`.
fn description() -> Value {
    json!({
        "TableName": "orders", "TableStatus": "ACTIVE", "ItemCount": 1200,
        "TableSizeBytes": 1_572_864, "CreationDateTime": 1.3e9, "TableId": "1",
        "TableArn": "arn:aws:dynamodb:us-east-1:123456789012:table/orders",
        "AttributeDefinitions": [{"AttributeName": "id", "AttributeType": "S"},
            {"AttributeName": "status", "AttributeType": "S"}],
        "KeySchema": [{"AttributeName": "id", "KeyType": "HASH"}],
        "ProvisionedThroughput": {"NumberOfDecreasesToday": 0, "ReadCapacityUnits": 5,
            "WriteCapacityUnits": 6},
        "GlobalSecondaryIndexes": [{"IndexName": "by-status", "IndexStatus": "ACTIVE",
            "IndexSizeBytes": 10, "ItemCount": 3, "IndexArn": "arn",
            "KeySchema": [{"AttributeName": "status", "KeyType": "HASH"}],
            "Projection": {"ProjectionType": "INCLUDE", "NonKeyAttributes": ["a", "b"]},
            "ProvisionedThroughput": {"NumberOfDecreasesToday": 0, "ReadCapacityUnits": 1,
                "WriteCapacityUnits": 2}}],
        "LocalSecondaryIndexes": [],
        "StreamSpecification": {"StreamEnabled": true, "StreamViewType": "KEYS_ONLY"},
        "SSEDescription": {"Status": "ENABLED", "SSEType": "KMS",
            "KMSMasterKeyArn": "arn:key"},
        "DeletionProtectionEnabled": true
    })
}

fn rows<'a>(structure: &'a Structure, title: &str) -> &'a [Vec<String>] {
    let mut listings = structure.listings.iter();
    let listing = listings.find(|listing| listing.title == title);
    listing.map_or(&[], |listing| &listing.rows)
}

#[test]
fn a_table_has_its_keys_indexes_and_settings() {
    let item = |text: &str| Data::parse(text).unwrap();
    let description = Description {
        table: description(),
        time_to_live: Some(json!({"TimeToLiveDescription":
            {"TimeToLiveStatus": "ENABLED", "AttributeName": "expires"}})),
        backups: None,
        sample: Some(vec![
            item("{id: '1', total: 1}"),
            item("{id: '2', total: '1'}"),
            item("{id: '3'}"),
        ]),
    };
    let table = Table::read(&description.table);
    let structure = description.table(&table);
    assert_eq!(rows(&structure, "Keys"), [["id", "Text", "Partition key"]]);
    assert_eq!(
        rows(&structure, "Global secondary indexes"),
        [[
            "by-status",
            "status (partition key)",
            "Keys, a, b",
            "ACTIVE",
            "3"
        ]]
    );
    let titles = structure
        .listings
        .iter()
        .map(|listing| listing.title.as_str());
    assert!(
        titles
            .into_iter()
            .all(|title| title != "Local secondary indexes")
    );
    let settings: Vec<String> = rows(&structure, "Settings")
        .iter()
        .map(|row| row.join(": "))
        .collect();
    assert_eq!(
        settings,
        [
            "State: ACTIVE",
            "Capacity: Provisioned (5 read units, 6 write units)",
            "Table class: STANDARD",
            "Items: 1200",
            "Size: 1.5 MB",
            "Stream: On (KEYS_ONLY)",
            "Time to live: expires",
            "Encryption: KMS (arn:key)",
            "Deletion protection: On",
        ]
    );
    assert_eq!(
        rows(&structure, "Attributes"),
        [["id", "Text", "100%"], ["total", "Number, Text", "66%"]]
    );

    let structure = description.index(&table, table.index("by-status").unwrap());
    assert_eq!(
        rows(&structure, "Keys"),
        [["status", "Text", "Partition key"]]
    );
    assert_eq!(
        rows(&structure, "Settings")[4],
        ["Capacity", "Provisioned (1 read units, 2 write units)"]
    );
    assert_eq!(structure.definition, None);
}

#[test]
fn the_definition_has_only_the_fields_of_a_request() {
    let text = definition(&description());
    let body: Value = serde_json::from_str(text.strip_prefix("CreateTable ").unwrap()).unwrap();
    assert_eq!(
        body,
        json!({
            "TableName": "orders",
            "AttributeDefinitions": [{"AttributeName": "id", "AttributeType": "S"},
                {"AttributeName": "status", "AttributeType": "S"}],
            "KeySchema": [{"AttributeName": "id", "KeyType": "HASH"}],
            "GlobalSecondaryIndexes": [{"IndexName": "by-status",
                "KeySchema": [{"AttributeName": "status", "KeyType": "HASH"}],
                "Projection": {"ProjectionType": "INCLUDE", "NonKeyAttributes": ["a", "b"]},
                "ProvisionedThroughput": {"ReadCapacityUnits": 1, "WriteCapacityUnits": 2}}],
            "BillingMode": "PROVISIONED",
            "ProvisionedThroughput": {"ReadCapacityUnits": 5, "WriteCapacityUnits": 6},
            "StreamSpecification": {"StreamEnabled": true, "StreamViewType": "KEYS_ONLY"},
            "SSESpecification": {"Enabled": true, "SSEType": "KMS",
                "KMSMasterKeyId": "arn:key"},
            "DeletionProtectionEnabled": true
        })
    );
}

#[test]
fn a_table_on_demand_has_no_provisioned_capacity() {
    let mut table = description();
    table["BillingModeSummary"] = json!({"BillingMode": "PAY_PER_REQUEST"});
    table["OnDemandThroughput"] = json!({"MaxReadRequestUnits": 9});
    let text = definition(&table);
    assert!(!text.contains("ProvisionedThroughput"), "{text}");
    assert!(
        text.contains(r#""OnDemandThroughput": {"MaxReadRequestUnits": 9}"#),
        "{text}"
    );
    assert_eq!(capacity(&table, &table), "On demand");
}

#[test]
fn a_size_has_a_unit() {
    for (bytes, expected) in [
        (0, "0 bytes"),
        (1023, "1023 bytes"),
        (1024, "1.0 KB"),
        (1_048_575, "1023.9 KB"),
        (5_368_709_120, "5.0 GB"),
        (u64::MAX, "16777215.9 TB"),
    ] {
        assert_eq!(size_text(bytes), expected);
    }
}
