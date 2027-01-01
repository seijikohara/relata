//! The requests, separated into the ones that only read and the other ones.

use aws_lc_rs::rand;
use jiff::SignedDuration;
use serde_json::{Value, json};

use super::{Permit, console::is_selection, sign::hexadecimal, table::text_at};
use crate::{Access, Error};

/// The number of names in an answer with tables. The server returns no more.
pub(super) const TABLE_PAGE: usize = 100;
/// The bytes of an identifier that no other request has.
const TOKEN_SIZE: usize = 16;
/// The largest time between the first copy and the last copy of a change.
///
/// The server ignores a second copy for only ten minutes. The server also refuses a signature
/// that is older than five minutes, so a copy that waits for its connection is not too late.
const MAX_AGE: SignedDuration = SignedDuration::from_mins(5);
/// The largest time between the copies of a transaction with a deletion. An attribute that
/// another user adds after the comparison gets lost, so the last copy follows the comparison soon.
const MAX_DELETION_AGE: SignedDuration = SignedDuration::from_secs(10);
/// The operation that runs a statement in PartiQL. The statement decides whether it only reads.
pub(super) const EXECUTE_STATEMENT: &str = "ExecuteStatement";
const TRANSACTION: &str = "TransactWriteItems";
/// The operations that only read, except [`EXECUTE_STATEMENT`]. The start of a name does not
/// prove that an operation only reads, so the list has each name.
const READING: [&str; 27] = [
    "BatchGetItem",
    "DescribeBackup",
    "DescribeBulkOperation",
    "DescribeContinuousBackups",
    "DescribeContributorInsights",
    "DescribeEndpoints",
    "DescribeExport",
    "DescribeGlobalTable",
    "DescribeGlobalTableSettings",
    "DescribeImport",
    "DescribeKinesisStreamingDestination",
    "DescribeLimits",
    "DescribeTable",
    "DescribeTableReplicaAutoScaling",
    "DescribeTimeToLive",
    "GetItem",
    "ListBackups",
    "ListBulkOperations",
    "ListContributorInsights",
    "ListExports",
    "ListGlobalTables",
    "ListImports",
    "ListTables",
    "ListTagsOfResource",
    "Query",
    "Scan",
    "TransactGetItems",
];

/// A message for the server.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Message {
    /// The name of the operation, such as `DescribeTable`.
    pub operation: String,
    /// JSON.
    pub body: String,
    pub access: Access,
    /// Whether the server performs the message only one time, also if it arrives again.
    pub is_repeatable: bool,
    /// The largest time between the first copy and the last copy of a change.
    pub max_age: SignedDuration,
}

/// A request that changes no item, no table, and no setting.
///
/// The server has no mode that only reads, so the type is the protection. Only the functions
/// of the file create a value. Each one uses a fixed operation or an operation of a fixed list.
#[derive(Clone, Debug)]
pub(super) struct Read(Message);

/// A request that can change something.
#[derive(Clone, Debug)]
pub(super) struct Write(Message);

/// The items that a request reads.
#[derive(Clone, Copy, Debug)]
pub(super) struct Part<'a> {
    /// The number of items that the server examines.
    pub limit: Option<usize>,
    /// Where the last answer ended.
    pub after: Option<&'a Value>,
    /// Whether the answer contains all earlier changes. A global index does not support it.
    pub is_consistent: bool,
}

impl Read {
    fn new(operation: &str, body: &Value) -> Self {
        Self(Message {
            operation: operation.to_owned(),
            body: body.to_string(),
            access: Access::Read,
            is_repeatable: true,
            max_age: MAX_AGE,
        })
    }

    pub fn message(&self) -> &Message {
        &self.0
    }

    /// Lists the names of the tables after another one.
    pub fn tables(limit: usize, after: Option<&str>) -> Self {
        let mut body = json!({ "Limit": limit });
        if let Some(after) = after {
            body["ExclusiveStartTableName"] = after.into();
        }
        Self::new("ListTables", &body)
    }

    /// Describes the keys, the indexes, and the settings of a table.
    pub fn table(name: &str) -> Self {
        Self::new("DescribeTable", &json!({ "TableName": name }))
    }

    /// Describes the attribute with the end of the life of an item.
    pub fn time_to_live(table: &str) -> Self {
        Self::new("DescribeTimeToLive", &json!({ "TableName": table }))
    }

    /// Describes the backups that the server makes all the time.
    pub fn continuous_backups(table: &str) -> Self {
        Self::new("DescribeContinuousBackups", &json!({ "TableName": table }))
    }

    /// Reads the items of a table or of an index.
    pub fn scan(table: &str, index: Option<&str>, part: Part<'_>) -> Self {
        Self::new("Scan", &scan(table, index, part))
    }

    /// Reads the current version of items by their keys. The server accepts up to 100 keys.
    pub fn items(table: &str, keys: &[Value]) -> Self {
        let items = json!({ table: {"Keys": keys, "ConsistentRead": true} });
        Self::new("BatchGetItem", &json!({ "RequestItems": items }))
    }

    /// Counts the items of a table or of an index.
    pub fn count(table: &str, index: Option<&str>, part: Part<'_>) -> Self {
        let mut body = scan(table, index, part);
        body["Select"] = "COUNT".into();
        Self::new("Scan", &body)
    }

    /// Runs a statement in PartiQL that starts with `SELECT`. The server accepts only one
    /// statement in a request.
    pub fn statement(text: &str, part: Part<'_>) -> Result<Self, Error> {
        let mut body = json!({"Statement": text, "ConsistentRead": part.is_consistent});
        if let Some(limit) = part.limit {
            body["Limit"] = limit.into();
        }
        if let Some(after) = part.after {
            body["NextToken"] = after.clone();
        }
        Self::operation(EXECUTE_STATEMENT, &body)
    }

    /// Returns whether an operation certainly only reads. Each other operation is a change.
    pub fn rate(operation: &str, body: &Value) -> Access {
        let is_reading = match operation {
            EXECUTE_STATEMENT => is_selection(text_at(body, "Statement")),
            operation => READING.contains(&operation),
        };
        match is_reading {
            true => Access::Read,
            false => Access::Write,
        }
    }

    /// Runs an operation of the user, if it certainly only reads.
    pub fn operation(operation: &str, body: &Value) -> Result<Self, Error> {
        match Self::rate(operation, body) {
            Access::Read => Ok(Self::new(operation, body)),
            Access::Write => Err(Error::Protected),
        }
    }
}

fn scan(table: &str, index: Option<&str>, part: Part<'_>) -> Value {
    let mut body = json!({"TableName": table, "ConsistentRead": part.is_consistent});
    if let Some(index) = index {
        body["IndexName"] = index.into();
    }
    if let Some(limit) = part.limit {
        body["Limit"] = limit.into();
    }
    if let Some(after) = part.after {
        body["ExclusiveStartKey"] = after.clone();
    }
    body
}

impl Write {
    pub fn message(&self) -> &Message {
        &self.0
    }

    /// Performs all changes or none. The server ignores a second copy of the request for ten
    /// minutes.
    pub fn transaction(changes: &[&Value], _: Permit) -> Result<Self, Error> {
        let mut token = [0; TOKEN_SIZE];
        rand::fill(&mut token).map_err(|_| {
            Error::NotPossible("macOS supplied no random number. Try it again.".to_owned())
        })?;
        let body = json!({
            "TransactItems": changes,
            "ClientRequestToken": hexadecimal(&token),
        });
        let has_deletion = changes.iter().any(|change| change.get("Delete").is_some());
        Ok(Self(Message {
            operation: TRANSACTION.to_owned(),
            body: body.to_string(),
            access: Access::Write,
            is_repeatable: true,
            max_age: match has_deletion {
                true => MAX_DELETION_AGE,
                false => MAX_AGE,
            },
        }))
    }

    /// Runs an operation of the user.
    pub fn operation(operation: &str, body: &Value, _: Permit) -> Self {
        // Only a transaction with an identifier has the promise of the server to perform it once.
        let has_token = !text_at(body, "ClientRequestToken").is_empty();
        Self(Message {
            operation: operation.to_owned(),
            body: body.to_string(),
            access: Access::Write,
            is_repeatable: operation == TRANSACTION && has_token,
            max_age: MAX_AGE,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const PART: Part<'_> = Part {
        limit: Some(10),
        after: None,
        is_consistent: true,
    };

    fn body(request: &Read) -> Value {
        serde_json::from_str(&request.message().body).unwrap()
    }

    #[test]
    fn a_scan_continues_after_a_key() {
        let key = json!({"id": {"S": "1"}});
        let part = Part {
            after: Some(&key),
            is_consistent: false,
            ..PART
        };
        assert_eq!(
            body(&Read::scan("orders", Some("by-status"), part)),
            json!({"TableName": "orders", "IndexName": "by-status", "ConsistentRead": false,
                "Limit": 10, "ExclusiveStartKey": {"id": {"S": "1"}}})
        );
        let count = body(&Read::count(
            "orders",
            None,
            Part {
                limit: None,
                ..PART
            },
        ));
        assert_eq!(
            count,
            json!({"TableName": "orders", "ConsistentRead": true, "Select": "COUNT"})
        );
    }

    #[test]
    fn only_a_selection_is_a_statement_that_reads() {
        let token = json!("next");
        let part = Part {
            after: Some(&token),
            ..PART
        };
        let request = Read::statement("select * FROM \"a\"", part).unwrap();
        assert_eq!(request.message().operation, "ExecuteStatement");
        assert_eq!(body(&request)["NextToken"], "next");
        for text in [
            "DELETE FROM \"a\" WHERE \"id\" = '1'",
            "INSERT INTO \"a\" VALUE {'id': '1'}",
            "UPDATE \"a\" SET b = 1 WHERE id = '1'",
            "SELECTED",
            "/* SELECT */ DELETE FROM a",
            "EXISTS(SELECT * FROM a)",
            "-- a\nSELECT * FROM a",
            "SELECT * FROM a; DELETE FROM a",
            "SELECT * FROM a WHERE b = '\\'; DELETE FROM a WHERE c = ''",
            "SELECT * FROM a /* ; DELETE FROM a */",
            "SELECT * FROM a -- b",
            "SELECT * FROM a WHERE b = 'c",
            "",
        ] {
            let error = Read::statement(text, PART).unwrap_err();
            assert_eq!(error, Error::Protected, "{text}");
        }
    }

    #[test]
    fn a_text_in_a_selection_can_contain_all_signs() {
        for text in [
            "SELECT * FROM a;",
            "SELECT * FROM \"a;b\" WHERE c = 'it''s; -- /* DELETE'",
            "\n select(a) FROM b",
        ] {
            let request = Read::statement(text, PART).unwrap();
            assert_eq!(body(&request)["Statement"], text);
        }
    }

    #[test]
    fn only_the_operations_of_the_list_read() {
        let empty = json!({});
        for operation in READING {
            let request = Read::operation(operation, &empty).unwrap();
            assert_eq!(request.message().operation, operation);
            assert_eq!(request.message().access, Access::Read);
        }
        for operation in [
            "",
            "DescribeTables",
            "DescribeAndDeleteTable",
            "ListTablesAndDelete",
            "GetItems",
            "GetResourcePolicy",
            "listtables",
            "Scan ",
            "ExecuteStatement",
            "ExecuteTransaction",
            "BatchExecuteStatement",
            "PutItem",
            "UpdateTable",
        ] {
            let error = Read::operation(operation, &empty).unwrap_err();
            assert_eq!(error, Error::Protected, "{operation}");
        }
        let change = json!({"Statement": "DELETE FROM a WHERE id = '1'"});
        assert!(Read::operation(EXECUTE_STATEMENT, &change).is_err());
    }

    #[test]
    fn only_a_transaction_with_an_identifier_can_start_again() {
        let token = json!({"ClientRequestToken": "a"});
        for (operation, body, expected) in [
            ("TransactWriteItems", &token, true),
            ("TransactWriteItems", &json!({}), false),
            ("ExecuteTransaction", &token, false),
            ("PutItem", &token, false),
        ] {
            let request = Write::operation(operation, body, Permit(()));
            assert_eq!(request.message().is_repeatable, expected, "{operation}");
            assert_eq!(request.message().access, Access::Write);
        }
    }

    #[test]
    fn each_transaction_has_an_identifier_of_its_own() {
        let create = || {
            let change = json!({"Put": {}});
            let request = Write::transaction(&[&change], Permit(())).unwrap();
            let body: Value = serde_json::from_str(&request.message().body).unwrap();
            body["ClientRequestToken"].as_str().unwrap().to_owned()
        };
        let (first, second) = (create(), create());
        assert_eq!(first.len(), 32);
        assert_ne!(first, second);
    }
}
