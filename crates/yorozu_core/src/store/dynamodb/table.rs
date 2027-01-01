//! The keys and the indexes of a table.

use serde_json::Value;

/// The description of a table.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(super) struct Table {
    pub name: String,
    /// The partition key, and then the sort key. The list is empty if the user cannot read the
    /// description.
    pub keys: Vec<Key>,
    /// The global indexes, and then the local ones.
    pub indexes: Vec<Index>,
    /// The number of items, which the server counts every few hours.
    pub count: Option<u64>,
}

/// An attribute of a key.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Key {
    pub name: String,
    /// The type as in the API: `S`, `N`, or `B`.
    pub kind: String,
    /// Whether the attribute selects the partition. The other keys order the items.
    pub is_partition: bool,
}

/// An index with a key of its own.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Index {
    pub name: String,
    /// Whether the index has partitions of its own. Such an index receives a change later than
    /// the table.
    pub is_global: bool,
    pub keys: Vec<Key>,
    pub count: Option<u64>,
}

impl Table {
    /// Reads the part `Table` of a description.
    pub fn read(table: &Value) -> Self {
        let indexes = |list: &str, is_global| {
            let indexes = list_at(table, list).iter();
            indexes.map(move |index| Index {
                name: text_at(index, "IndexName").to_owned(),
                is_global,
                keys: keys(table, index),
                count: index["ItemCount"].as_u64(),
            })
        };
        Self {
            name: text_at(table, "TableName").to_owned(),
            keys: keys(table, table),
            indexes: indexes("GlobalSecondaryIndexes", true)
                .chain(indexes("LocalSecondaryIndexes", false))
                .collect(),
            count: table["ItemCount"].as_u64(),
        }
    }

    pub fn key_names(&self) -> Vec<String> {
        self.keys.iter().map(|key| key.name.clone()).collect()
    }

    pub fn index(&self, name: &str) -> Option<&Index> {
        self.indexes.iter().find(|index| index.name == name)
    }
}

impl Key {
    /// Returns the name of the type for the screen.
    pub fn type_name(&self) -> &str {
        type_name(&self.kind)
    }
}

fn type_name(kind: &str) -> &str {
    match kind {
        "S" => "Text",
        "N" => "Number",
        "B" => "Binary",
        other => other,
    }
}

/// Reads the keys of a table or of an index. The description of the table has the types.
fn keys(table: &Value, owner: &Value) -> Vec<Key> {
    let attributes = list_at(table, "AttributeDefinitions");
    let keys = list_at(owner, "KeySchema").iter().map(|key| {
        let name = text_at(key, "AttributeName");
        let mut attributes = attributes.iter();
        let attribute = attributes.find(|attribute| text_at(attribute, "AttributeName") == name);
        Key {
            name: name.to_owned(),
            kind: attribute
                .map_or("", |attribute| text_at(attribute, "AttributeType"))
                .to_owned(),
            is_partition: text_at(key, "KeyType") == "HASH",
        }
    });
    keys.collect()
}

/// Returns the elements of a list, or nothing if the field is missing.
pub(super) fn list_at<'a>(value: &'a Value, name: &str) -> &'a [Value] {
    value[name].as_array().map_or(&[], Vec::as_slice)
}

/// Returns a text, or an empty one if the field is missing.
pub(super) fn text_at<'a>(value: &'a Value, name: &str) -> &'a str {
    value[name].as_str().unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn a_description_contains_the_keys() {
        let table = Table::read(&json!({
            "TableName": "orders", "ItemCount": 7,
            "AttributeDefinitions": [
                {"AttributeName": "status", "AttributeType": "S"},
                {"AttributeName": "id", "AttributeType": "N"},
                {"AttributeName": "line", "AttributeType": "B"}],
            "KeySchema": [
                {"AttributeName": "id", "KeyType": "HASH"},
                {"AttributeName": "line", "KeyType": "RANGE"}],
            "GlobalSecondaryIndexes": [{"IndexName": "by-status", "ItemCount": 3,
                "KeySchema": [{"AttributeName": "status", "KeyType": "HASH"}]}],
            "LocalSecondaryIndexes": [{"IndexName": "local", "KeySchema": []}],
        }));
        assert_eq!((table.name.as_str(), table.count), ("orders", Some(7)));
        assert_eq!(table.key_names(), ["id", "line"]);
        let kinds: Vec<(&str, bool)> = table
            .keys
            .iter()
            .map(|key| (key.type_name(), key.is_partition))
            .collect();
        assert_eq!(kinds, [("Number", true), ("Binary", false)]);
        let index = table.index("by-status").unwrap();
        assert!(index.is_global);
        assert_eq!((index.keys[0].type_name(), index.count), ("Text", Some(3)));
        assert!(!table.index("local").unwrap().is_global);
        assert_eq!(table.index("other"), None);
    }
}
