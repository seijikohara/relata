//! The names in the commands of the MongoDB shell.

use crate::Data;

/// The operations of a collection.
pub(super) const COLLECTION_OPERATIONS: [&str; 24] = [
    "aggregate",
    "bulkWrite",
    "countDocuments",
    "createIndex",
    "createIndexes",
    "deleteMany",
    "deleteOne",
    "distinct",
    "drop",
    "dropIndex",
    "estimatedDocumentCount",
    "find",
    "findOne",
    "findOneAndDelete",
    "findOneAndReplace",
    "findOneAndUpdate",
    "getIndexes",
    "insertMany",
    "insertOne",
    "renameCollection",
    "replaceOne",
    "stats",
    "updateMany",
    "updateOne",
];

/// The operations of a database.
pub(super) const DATABASE_OPERATIONS: [&str; 14] = [
    "adminCommand",
    "createCollection",
    "currentOp",
    "dropDatabase",
    "getCollection",
    "getCollectionInfos",
    "getCollectionNames",
    "getName",
    "getSiblingDB",
    "killOp",
    "runCommand",
    "serverStatus",
    "stats",
    "version",
];

/// Writes the expression for a collection, such as `db.orders`.
pub(super) fn collection(name: &str) -> String {
    let mut parts = name.split('.');
    let is_method = DATABASE_OPERATIONS.contains(&parts.next().unwrap_or_default());
    let is_operation = parts.any(|part| COLLECTION_OPERATIONS.contains(&part));
    if is_method || is_operation || !name.split('.').all(is_identifier) {
        return format!("db.getCollection({})", Data::text(name).to_text());
    }
    format!("db.{name}")
}

/// Returns whether JavaScript permits the name after a point.
fn is_identifier(name: &str) -> bool {
    let is_part = |character: char| character.is_ascii_alphanumeric() || "_$".contains(character);
    !name.is_empty() && name.chars().all(is_part) && !name.starts_with(|c: char| c.is_ascii_digit())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_collection_gets_the_shortest_expression() {
        for (name, expected) in [
            ("orders", "db.orders"),
            ("system.views", "db.system.views"),
            ("a.b_2", "db.a.b_2"),
            ("a-b", r#"db.getCollection("a-b")"#),
            ("2026", r#"db.getCollection("2026")"#),
            ("a.2", r#"db.getCollection("a.2")"#),
            ("a..b", r#"db.getCollection("a..b")"#),
            ("stats", r#"db.getCollection("stats")"#),
            ("a.find", r#"db.getCollection("a.find")"#),
            ("注文\"", r#"db.getCollection("注文\"")"#),
        ] {
            assert_eq!(collection(name), expected);
        }
    }
}
