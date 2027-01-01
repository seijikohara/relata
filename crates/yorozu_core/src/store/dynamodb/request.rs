//! The requests, separated into the ones that only read and the other ones.

use aws_lc_rs::rand;
use serde_json::{Value, json};

use super::{Permit, sign::hexadecimal};
use crate::{Access, Error};

/// The number of names in an answer with tables. The server returns no more.
pub(super) const TABLE_PAGE: usize = 100;
/// The bytes of an identifier that no other request has.
const TOKEN_SIZE: usize = 16;
/// The first word of a statement that only reads.
const SELECT: &str = "SELECT";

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
}

/// A request that changes no item, no table, and no setting.
///
/// The server has no mode that only reads, so this type is the protection. Only the functions
/// of this file create a value, and each one uses a fixed operation.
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

    /// Counts the items of a table or of an index.
    pub fn count(table: &str, index: Option<&str>, part: Part<'_>) -> Self {
        let mut body = scan(table, index, part);
        body["Select"] = "COUNT".into();
        Self::new("Scan", &body)
    }

    /// Runs a statement in PartiQL that starts with `SELECT`. The server accepts only one
    /// statement in a request.
    pub fn statement(text: &str, part: Part<'_>) -> Result<Self, Error> {
        let word = text
            .split(|character: char| !character.is_ascii_alphabetic())
            .next();
        if !word.is_some_and(|word| word.eq_ignore_ascii_case(SELECT)) {
            return Err(Error::Protected);
        }
        let mut body = json!({"Statement": text, "ConsistentRead": part.is_consistent});
        if let Some(limit) = part.limit {
            body["Limit"] = limit.into();
        }
        if let Some(after) = part.after {
            body["NextToken"] = after.clone();
        }
        Ok(Self::new("ExecuteStatement", &body))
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
        Ok(Self(Message {
            operation: "TransactWriteItems".to_owned(),
            body: body.to_string(),
            access: Access::Write,
            is_repeatable: true,
        }))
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
            "",
        ] {
            let error = Read::statement(text, PART).unwrap_err();
            assert_eq!(error, Error::Protected, "{text}");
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
