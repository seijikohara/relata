//! Short commands for an empty console.

use yorozu_core::StoreKind;

/// A command that only reads.
pub(super) struct Example {
    /// What the command does.
    pub title: &'static str,
    pub text: String,
}

/// Returns the examples in the language of a database. `collection` is a collection of the
/// database, if the app knows one.
pub(super) fn examples(kind: StoreKind, collection: Option<&str>) -> [Example; 3] {
    let example = |title, text: &str| Example {
        title,
        text: text.to_owned(),
    };
    match kind {
        StoreKind::MongoDb => {
            let collection = collection.map_or_else(|| "db.orders".to_owned(), reference);
            [
                Example {
                    title: "Read the documents of a collection",
                    text: format!("{collection}.find({{}})"),
                },
                Example {
                    title: "Count the documents",
                    text: format!("{collection}.countDocuments({{}})"),
                },
                Example {
                    title: "Count the documents with a pipeline",
                    text: format!("{collection}.aggregate([{{ $count: \"documents\" }}])"),
                },
            ]
        }
        StoreKind::Neo4j => [
            example("Read some nodes", "MATCH (n) RETURN n LIMIT 25"),
            example(
                "Show how the nodes are connected",
                "MATCH p = (a)-[r]->(b) RETURN p LIMIT 25",
            ),
            example("Count the nodes", "MATCH (n) RETURN count(n) AS nodes"),
        ],
        StoreKind::Redis => [
            example("Count the keys", "DBSIZE"),
            example("Find keys", "SCAN 0 MATCH * COUNT 20"),
            example("Describe the server", "INFO server"),
        ],
        StoreKind::Search => {
            // The path uses the sign for its codes. No other sign of a name needs a code.
            let index = collection.unwrap_or("orders").replace('%', "%25");
            [
                Example {
                    title: "Search the documents of an index",
                    text: format!(
                        "GET /{index}/_search\n{{\n  \"query\": {{ \"match_all\": {{}} }}\n}}"
                    ),
                },
                example("List the indexes", "GET /_cat/indices"),
                example("Show the state of the cluster", "GET /_cluster/health"),
            ]
        }
        StoreKind::DynamoDb => {
            let table = collection.unwrap_or("orders");
            // A name of a table has only letters, digits, and the signs `_`, `-`, and `.`.
            [
                Example {
                    title: "Read the items of a table",
                    text: format!("SELECT * FROM \"{table}\""),
                },
                Example {
                    title: "Describe a table",
                    text: format!("DescribeTable {{\"TableName\": \"{table}\"}}"),
                },
                example("List the tables", "ListTables"),
            ]
        }
        StoreKind::Cassandra => {
            let table = collection.unwrap_or("orders").replace('"', "\"\"");
            [
                Example {
                    title: "Read some rows of a table",
                    text: format!("SELECT * FROM \"{table}\" LIMIT 25;"),
                },
                Example {
                    title: "Show the statement that creates a table",
                    text: format!("DESCRIBE TABLE \"{table}\";"),
                },
                example("List the keyspaces", "DESCRIBE KEYSPACES;"),
            ]
        }
    }
}

/// Writes a collection in the language of the shell. A name with other characters needs a
/// function.
fn reference(collection: &str) -> String {
    let is_plain = |character: char| character.is_ascii_alphanumeric() || character == '_';
    let starts_with_letter = collection.starts_with(|first: char| first.is_ascii_alphabetic());
    if starts_with_letter && collection.chars().all(is_plain) {
        format!("db.{collection}")
    } else {
        let name = yorozu_core::Data::text(collection).to_text();
        format!("db.getCollection({name})")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_strange_name_of_a_collection_needs_a_function() {
        assert_eq!(reference("orders"), "db.orders");
        assert_eq!(reference("a-b"), "db.getCollection(\"a-b\")");
        assert_eq!(reference("1\"x"), "db.getCollection(\"1\\\"x\")");
    }

    #[test]
    fn a_search_has_the_name_of_an_index() {
        let texts = |index| examples(StoreKind::Search, index).map(|example| example.text);
        let search = "GET /logs%252026/_search\n{\n  \"query\": { \"match_all\": {} }\n}";
        assert_eq!(texts(Some("logs%2026"))[0], search);
        assert!(texts(None)[0].starts_with("GET /orders/_search\n"));
    }

    #[test]
    fn every_language_has_different_examples() {
        let kinds = [
            StoreKind::MongoDb,
            StoreKind::Neo4j,
            StoreKind::Redis,
            StoreKind::Search,
            StoreKind::DynamoDb,
            StoreKind::Cassandra,
        ];
        for kind in kinds {
            let examples = examples(kind, Some("orders"));
            assert!(examples.iter().all(|example| !example.text.is_empty()));
            assert_ne!(examples[0].text, examples[1].text);
        }
    }
}
