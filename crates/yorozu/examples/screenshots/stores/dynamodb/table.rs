//! A table with its items and its indexes.

use std::{cmp::Ordering, collections::BTreeMap};

use serde_json::{Value, json};

use super::{
    super::shop::{self, DAY, NOW},
    REGION, condition,
    failure::{self, Failure},
};

/// An account that exists only in examples.
const ACCOUNT: &str = "123456789012";
const CREATED_AT: i64 = NOW - 700 * DAY;

/// The attributes of an item in the JSON of the server, such as `{"S": "paid"}`.
pub type Item = BTreeMap<String, Value>;

/// The type of a key.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Text,
    Number,
}

#[derive(Clone, Debug)]
pub struct Key {
    pub name: &'static str,
    kind: Kind,
}

impl Key {
    pub fn new(name: &'static str, kind: Kind) -> Self {
        Self { name, kind }
    }

    /// Returns the field of the JSON that contains the value.
    fn kind(&self) -> &'static str {
        match self.kind {
            Kind::Text => "S",
            Kind::Number => "N",
        }
    }
}

/// Another order of the items. Each index contains all attributes.
#[derive(Clone, Debug)]
pub struct Index {
    pub name: &'static str,
    pub keys: Vec<Key>,
}

#[derive(Clone)]
pub struct Table {
    pub name: String,
    /// The partition key, and the sort key.
    pub keys: Vec<Key>,
    pub indexes: Vec<Index>,
    /// The attribute with the time after which the server deletes an item.
    pub time_to_live: Option<&'static str>,
    pub items: Vec<Item>,
}

impl Table {
    pub fn new(name: &str, keys: Vec<Key>, items: impl Iterator<Item = Item>) -> Self {
        Self {
            name: name.to_owned(),
            keys,
            indexes: Vec::new(),
            time_to_live: None,
            items: items.collect(),
        }
    }

    /// Returns the keys of the table or of an index.
    pub fn keys_of(&self, index: Option<&str>) -> Result<&[Key], Failure> {
        let Some(name) = index else {
            return Ok(&self.keys);
        };
        let index = self.indexes.iter().find(|index| index.name == name);
        index.map(|index| index.keys.as_slice()).ok_or_else(|| {
            let message = format!("The table does not have the specified index: {name}");
            failure::invalid(&message)
        })
    }

    /// Returns the items in the order of the table or of an index. An index contains only the
    /// items that have its keys.
    pub fn sorted(&self, index: Option<&str>) -> Result<Vec<&Item>, Failure> {
        let keys = self.keys_of(index)?;
        let items = self.items.iter();
        let mut items: Vec<&Item> = items
            .filter(|item| keys.iter().all(|key| item.contains_key(key.name)))
            .collect();
        items.sort_by(|left, right| {
            let order = compare(keys, left, right);
            order.then_with(|| compare(&self.keys, left, right))
        });
        Ok(items)
    }

    /// Returns the position of the item with the same key.
    pub fn position(&self, key: &Item) -> Option<usize> {
        let is_same = |item: &Item| {
            let mut keys = self.keys.iter();
            keys.all(|name| match (item.get(name.name), key.get(name.name)) {
                (Some(left), Some(right)) => condition::is_equal(left, right),
                _ => false,
            })
        };
        self.items.iter().position(is_same)
    }

    /// Returns the present items with the keys of a request.
    pub fn find(&self, keys: &Value) -> Vec<&Item> {
        let keys = keys.as_array().into_iter().flatten();
        let positions = keys.filter_map(|key| {
            let key: Item = serde_json::from_value(key.clone()).ok()?;
            self.position(&key)
        });
        positions.map(|position| &self.items[position]).collect()
    }

    /// Returns whether a key has all attributes of the table, with the types of the table.
    pub fn is_complete(&self, key: &Item) -> bool {
        let mut keys = self.keys.iter();
        keys.all(|part| {
            let value = key.get(part.name);
            value.is_some_and(|value| value.get(part.kind()).is_some())
        })
    }

    pub fn scan(&self, request: &Value) -> Result<Value, Failure> {
        let index = request["IndexName"].as_str();
        if index.is_some() && request["ConsistentRead"] == true {
            return Err(inconsistent_index());
        }
        let keys = self.keys_of(index)?;
        let mut items = self.sorted(index)?;
        if let Ok(start) = serde_json::from_value::<Item>(request["ExclusiveStartKey"].clone()) {
            items.retain(|item| {
                let order = compare(keys, item, &start);
                order
                    .then_with(|| compare(&self.keys, item, &start))
                    .is_gt()
            });
        }
        let limit = request["Limit"].as_u64().map(|limit| limit as usize);
        let end = limit.filter(|limit| *limit <= items.len());
        items.truncate(end.unwrap_or(items.len()));
        let mut answer = json!({ "Count": items.len(), "ScannedCount": items.len() });
        if let Some(last) = items.last().filter(|_| end.is_some()) {
            let names = keys.iter().chain(&self.keys).map(|key| key.name);
            let key: Item = names
                .map(|name| (name.to_owned(), last[name].clone()))
                .collect();
            answer["LastEvaluatedKey"] = json!(key);
        }
        if request["Select"] != "COUNT" {
            answer["Items"] = json!(items);
        }
        Ok(answer)
    }

    pub fn describe(&self) -> Value {
        let mut attributes: BTreeMap<&str, &str> = BTreeMap::new();
        let keys = self.indexes.iter().flat_map(|index| &index.keys);
        attributes.extend(
            self.keys
                .iter()
                .chain(keys)
                .map(|key| (key.name, key.kind())),
        );
        let attributes = attributes
            .into_iter()
            .map(|(name, kind)| json!({ "AttributeName": name, "AttributeType": kind }));
        let address = format!("arn:aws:dynamodb:{REGION}:{ACCOUNT}:table/{}", self.name);
        let units = json!({
            "NumberOfDecreasesToday": 0, "ReadCapacityUnits": 0, "WriteCapacityUnits": 0,
        });
        let indexes = self.indexes.iter().map(|index| {
            let items = self.items.iter();
            let items =
                items.filter(|item| index.keys.iter().all(|key| item.contains_key(key.name)));
            json!({
                "IndexName": index.name,
                "IndexArn": format!("{address}/index/{}", index.name),
                "IndexStatus": "ACTIVE",
                "ItemCount": items.count(),
                "IndexSizeBytes": self.size(),
                "KeySchema": schema(&index.keys),
                "Projection": { "ProjectionType": "ALL" },
                "ProvisionedThroughput": units,
            })
        });
        let indexes: Vec<Value> = indexes.collect();
        let mut description = json!({
            "TableName": self.name,
            "TableArn": address,
            "TableStatus": "ACTIVE",
            "CreationDateTime": CREATED_AT,
            "ItemCount": self.items.len(),
            "TableSizeBytes": self.size(),
            "AttributeDefinitions": attributes.collect::<Vec<Value>>(),
            "KeySchema": schema(&self.keys),
            "BillingModeSummary": {
                "BillingMode": "PAY_PER_REQUEST",
                "LastUpdateToPayPerRequestDateTime": CREATED_AT,
            },
            "ProvisionedThroughput": units,
            "DeletionProtectionEnabled": false,
        });
        if !indexes.is_empty() {
            description["GlobalSecondaryIndexes"] = indexes.into();
        }
        description
    }

    /// Returns the size of the items in bytes. The JSON is longer than the stored form, and
    /// the difference has no meaning for a sample.
    fn size(&self) -> usize {
        self.items.iter().map(size).sum()
    }

    pub fn time_to_live(&self) -> Value {
        let description = match self.time_to_live {
            Some(name) => json!({ "TimeToLiveStatus": "ENABLED", "AttributeName": name }),
            None => json!({ "TimeToLiveStatus": "DISABLED" }),
        };
        json!({ "TimeToLiveDescription": description })
    }

    pub fn backups(&self) -> Value {
        json!({ "ContinuousBackupsDescription": {
            "ContinuousBackupsStatus": "ENABLED",
            "PointInTimeRecoveryDescription": { "PointInTimeRecoveryStatus": "ENABLED" },
        }})
    }
}

pub fn inconsistent_index() -> Failure {
    failure::invalid("Consistent reads are not supported on global secondary indexes")
}

pub fn size(item: &Item) -> usize {
    json!(item).to_string().len()
}

fn schema(keys: &[Key]) -> Value {
    let kinds = ["HASH", "RANGE"];
    let keys = keys.iter().zip(kinds);
    keys.map(|(key, kind)| json!({ "AttributeName": key.name, "KeyType": kind }))
        .collect()
}

/// Compares the keys of two items. The partition keys have the order of a hash function.
fn compare(keys: &[Key], left: &Item, right: &Item) -> Ordering {
    let orders = keys.iter().enumerate().map(|(position, key)| {
        let (Some(left), Some(right)) = (left.get(key.name), right.get(key.name)) else {
            return Ordering::Equal;
        };
        let order = condition::compare(left, right).unwrap_or(Ordering::Equal);
        match position {
            0 => hash(left).cmp(&hash(right)).then(order),
            _ => order,
        }
    });
    orders.fold(Ordering::Equal, Ordering::then)
}

fn hash(value: &Value) -> u64 {
    let text = value.to_string();
    let bytes = text.bytes();
    bytes.fold(0, |hash, byte| shop::mix(hash as usize ^ usize::from(byte)))
}
