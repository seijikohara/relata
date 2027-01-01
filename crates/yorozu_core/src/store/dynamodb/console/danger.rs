//! Describes what an operation can destroy.

use serde_json::Value;

use super::{
    super::table::{list_at, text_at},
    answer::counted,
    parse::Parsed,
};

/// The lists of `UpdateTable` with the indexes.
const INDEX_LISTS: [&str; 2] = ["GlobalSecondaryIndexUpdates", "VectorIndexUpdates"];

/// Returns a sentence for the question before the operation runs.
pub(super) fn danger(parsed: &Parsed) -> Option<String> {
    let body = &parsed.body;
    let table = text_at(body, "TableName");
    match parsed.operation.as_str() {
        "DeleteTable" => Some(format!(
            "The request deletes the table {table} with all items."
        )),
        "DeleteBackup" => Some(format!(
            "The request deletes the backup {}. Nobody can restore it afterwards.",
            text_at(body, "BackupArn")
        )),
        "UpdateTable" => {
            let indexes = INDEX_LISTS
                .iter()
                .flat_map(|list| deleted(body, list, "IndexName"));
            let indexes: Vec<String> = indexes.collect();
            let replicas = deleted(body, "ReplicaUpdates", "RegionName");
            let parts = [
                objects(&indexes, "the index", "the indexes"),
                objects(&replicas, "the replica in", "the replicas in"),
            ];
            let parts: Vec<String> = parts.into_iter().flatten().collect();
            (!parts.is_empty()).then(|| {
                let parts = parts.join(" and ");
                format!("The request deletes {parts} of the table {table}.")
            })
        }
        "UpdateTimeToLive" => {
            let setting = &body["TimeToLiveSpecification"];
            (setting["Enabled"] != Value::Bool(false)).then(|| {
                format!(
                    "The server deletes each item of the table {table} after the time in the \
                     attribute {}.",
                    text_at(setting, "AttributeName")
                )
            })
        }
        "BatchWriteItem" => {
            let tables = body["RequestItems"].as_object().into_iter().flatten();
            let requests = tables.flat_map(|(_, requests)| requests.as_array().into_iter());
            deletion(requests.flatten(), "DeleteRequest")
        }
        "TransactWriteItems" => deletion(list_at(body, "TransactItems").iter(), "Delete"),
        _ => None,
    }
}

/// Returns the names of the objects that a list of changes deletes.
fn deleted(body: &Value, list: &str, name: &str) -> Vec<String> {
    let changes = list_at(body, list)
        .iter()
        .filter_map(|change| change.get("Delete"));
    changes
        .map(|change| text_at(change, name).to_owned())
        .collect()
}

fn objects(names: &[String], singular: &str, plural: &str) -> Option<String> {
    let start = match names.len() {
        0 => return None,
        1 => singular,
        _ => plural,
    };
    Some(format!("{start} {}", names.join(", ")))
}

fn deletion<'a>(changes: impl Iterator<Item = &'a Value>, name: &str) -> Option<String> {
    let count = changes.filter(|change| change.get(name).is_some()).count();
    (count > 0).then(|| {
        let items = counted(count as u64, "item", "items");
        format!("The request deletes {items}.")
    })
}

#[cfg(test)]
mod tests {
    use super::{super::parse::parse, *};

    fn text(command: &str) -> Option<String> {
        danger(&parse(command).unwrap())
    }

    #[test]
    fn a_loss_of_data_has_a_warning() {
        for (command, expected) in [
            (
                r#"deletetable {"TableName": "orders"}"#,
                "The request deletes the table orders with all items.",
            ),
            (
                r#"DeleteBackup {"BackupArn": "arn:1"}"#,
                "The request deletes the backup arn:1. Nobody can restore it afterwards.",
            ),
            (
                r#"UpdateTable {"TableName": "orders", "GlobalSecondaryIndexUpdates":
                    [{"Delete": {"IndexName": "a"}}]}"#,
                "The request deletes the index a of the table orders.",
            ),
            (
                r#"UpdateTable {"TableName": "orders", "GlobalSecondaryIndexUpdates":
                    [{"Delete": {"IndexName": "a"}}, {"Update": {"IndexName": "b"}}],
                    "VectorIndexUpdates": [{"Delete": {"IndexName": "c"}}],
                    "ReplicaUpdates": [{"Delete": {"RegionName": "eu-west-1"}}]}"#,
                "The request deletes the indexes a, c and the replica in eu-west-1 of the table \
                 orders.",
            ),
            (
                r#"UpdateTimeToLive {"TableName": "orders", "TimeToLiveSpecification":
                    {"Enabled": true, "AttributeName": "end"}}"#,
                "The server deletes each item of the table orders after the time in the \
                 attribute end.",
            ),
            (
                r#"BatchWriteItem {"RequestItems": {"a": [{"DeleteRequest": {}}, {"PutRequest": {}}],
                    "b": [{"DeleteRequest": {}}]}}"#,
                "The request deletes 2 items.",
            ),
            (
                r#"TransactWriteItems {"TransactItems": [{"Put": {}}, {"Delete": {}}]}"#,
                "The request deletes 1 item.",
            ),
        ] {
            assert_eq!(text(command).as_deref(), Some(expected), "{command}");
        }
    }

    #[test]
    fn other_operations_have_no_warning() {
        for command in [
            "ListTables",
            r#"DescribeTable {"TableName": "DeleteTable"}"#,
            r#"UpdateTable {"TableName": "a", "GlobalSecondaryIndexUpdates": [{"Create": {}}]}"#,
            r#"UpdateTimeToLive {"TableName": "a", "TimeToLiveSpecification": {"Enabled": false}}"#,
            r#"BatchWriteItem {"RequestItems": {"a": [{"PutRequest": {}}]}}"#,
            r#"TransactWriteItems {"TransactItems": []}"#,
            r#"RestoreTableFromBackup {"TargetTableName": "a", "BackupArn": "b"}"#,
            r#"DELETE FROM "a" WHERE "id" = '1'"#,
        ] {
            assert_eq!(text(command), None, "{command}");
        }
    }
}
