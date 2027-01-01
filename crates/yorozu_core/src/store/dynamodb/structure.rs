//! Describes a table and an index.

use serde_json::{Map, Value, json};

use super::{
    DynamoStore, Place, PlaceKind, Structure,
    request::{Part, Read},
    table::{Index, Key, Table, list_at, text_at},
    value,
    work::Work,
};
use crate::{Access, Control, Data, Error, Listing};

/// The number of items that show the names and the types of the attributes.
const SAMPLE_SIZE: usize = 100;
const KILOBYTE: u64 = 1024;
const UNITS: [&str; 5] = ["bytes", "KB", "MB", "GB", "TB"];
const ESTIMATE: &str = "The server updates the number of items and the size about every 6 hours.";
const ON_DEMAND: &str = "PAY_PER_REQUEST";
/// The fields of a throughput that a request accepts.
const UNIT_FIELDS: [&str; 2] = ["ReadCapacityUnits", "WriteCapacityUnits"];
const ON_DEMAND_FIELDS: [&str; 2] = ["MaxReadRequestUnits", "MaxWriteRequestUnits"];
const VECTOR_FIELDS: [&str; 6] = [
    "Dimensions",
    "DistanceFunction",
    "IndexName",
    "Projection",
    "SearchSchema",
    "VectorAttribute",
];

/// Everything that the server tells about a table. A part is missing if the user does not have
/// the permission.
#[derive(Debug, Default)]
struct Description {
    /// The part `Table` of the answer.
    table: Value,
    time_to_live: Option<Value>,
    backups: Option<Value>,
    sample: Option<Vec<Data>>,
}

impl DynamoStore {
    /// Describes a place.
    pub fn describe(&self, place: &Place, control: &Control) -> Result<Structure, Error> {
        self.api.run(control, Access::Read, async |work| {
            let name = place.root();
            let (table, description) = work.describe(name).await?;
            let index = match place.kind {
                PlaceKind::SecondaryIndex => {
                    let index = table.index(place.name());
                    Some(index.ok_or_else(|| {
                        let name = place.name();
                        Error::NotPossible(format!("The index {name} does not exist any more."))
                    })?)
                }
                _ => None,
            };
            let part = Part {
                limit: Some(SAMPLE_SIZE),
                after: None,
                is_consistent: false,
            };
            let sample = Read::scan(name, index.map(|index| index.name.as_str()), part);
            let sample = work.optional(&sample).await?;
            let keys = table.key_names();
            let items = sample
                .as_ref()
                .map(|sample| list_at(sample, "Items").iter());
            let items = items.map(|items| items.map(|item| value::read_item(item, &keys)));
            let mut description = Description {
                table: description,
                sample: items.map(Iterator::collect).transpose()?,
                ..Description::default()
            };
            if let Some(index) = index {
                return Ok(description.index(&table, index));
            }
            description.time_to_live = work.optional(&Read::time_to_live(name)).await?;
            description.backups = work.optional(&Read::continuous_backups(name)).await?;
            Ok(description.table(&table))
        })
    }
}

impl Work<'_> {
    /// Returns `None` if the server refuses the request.
    async fn optional(&self, request: &Read) -> Result<Option<Value>, Error> {
        match self.read(request).await {
            Ok(answer) => Ok(Some(answer)),
            Err(Error::Server(error)) => {
                log::debug!("A part of the description is unknown: {error}");
                Ok(None)
            }
            Err(error) => Err(error),
        }
    }
}

impl Description {
    fn table(&self, table: &Table) -> Structure {
        let indexes = |is_global| {
            table
                .indexes
                .iter()
                .filter(move |i| i.is_global == is_global)
        };
        let global = indexes(true).map(|index| {
            let description = self.index_value(index);
            vec![
                index.name.clone(),
                key_text(&index.keys),
                projection(description),
                text_at(description, "IndexStatus").to_owned(),
                count_text(index.count),
            ]
        });
        let local = indexes(false).map(|index| {
            vec![
                index.name.clone(),
                key_text(&index.keys),
                projection(self.index_value(index)),
                count_text(index.count),
            ]
        });
        let global_columns = ["Name", "Key", "Attributes", "State", "Items"];
        let local_columns = ["Name", "Key", "Attributes", "Items"];
        let listings = [
            Some(keys(&table.keys)),
            Some(listing(
                "Global secondary indexes",
                global_columns,
                global.collect(),
            )),
            Some(listing(
                "Local secondary indexes",
                local_columns,
                local.collect(),
            )),
            Some(self.settings()),
            self.attributes(),
        ];
        let listings = listings.into_iter().flatten();
        Structure {
            listings: listings
                .filter(|listing| !listing.rows.is_empty())
                .collect(),
            definition: Some(definition(&self.table)),
        }
    }

    fn index(&self, table: &Table, index: &Index) -> Structure {
        let description = self.index_value(index);
        let kind = if index.is_global { "Global" } else { "Local" };
        let rows = [
            ("Type", Some(kind.to_owned())),
            ("Table", Some(table.name.clone())),
            ("Attributes", Some(projection(description))),
            ("State", text(&description["IndexStatus"])),
            (
                "Capacity",
                index.is_global.then(|| capacity(&self.table, description)),
            ),
            ("Items", index.count.map(|count| count.to_string())),
            (
                "Size",
                description["IndexSizeBytes"].as_u64().map(size_text),
            ),
        ];
        let listings = [
            Some(keys(&index.keys)),
            Some(settings(rows)),
            self.attributes(),
        ];
        let listings = listings.into_iter().flatten();
        Structure {
            listings: listings
                .filter(|listing| !listing.rows.is_empty())
                .collect(),
            definition: None,
        }
    }

    /// Returns the description of an index.
    fn index_value(&self, index: &Index) -> &Value {
        let list = match index.is_global {
            true => "GlobalSecondaryIndexes",
            false => "LocalSecondaryIndexes",
        };
        let mut indexes = list_at(&self.table, list).iter();
        indexes
            .find(|value| text_at(value, "IndexName") == index.name)
            .unwrap_or(&Value::Null)
    }

    fn settings(&self) -> Listing {
        let table = &self.table;
        let switch = |is_on: bool| if is_on { "On" } else { "Off" }.to_owned();
        let stream = &table["StreamSpecification"];
        let stream = match stream["StreamEnabled"].as_bool() {
            Some(true) => format!("On ({})", text_at(stream, "StreamViewType")),
            _ => switch(false),
        };
        let encryption = &table["SSEDescription"];
        let encryption = match text_at(encryption, "KMSMasterKeyArn") {
            "" => "Key of DynamoDB (default)".to_owned(),
            key => format!("{} ({key})", text_at(encryption, "SSEType")),
        };
        let time_to_live = self.time_to_live.as_ref().map(|answer| {
            let description = &answer["TimeToLiveDescription"];
            match text_at(description, "TimeToLiveStatus") {
                "ENABLED" | "ENABLING" => text_at(description, "AttributeName").to_owned(),
                _ => switch(false),
            }
        });
        let recovery = self.backups.as_ref().map(|answer| {
            let recovery =
                &answer["ContinuousBackupsDescription"]["PointInTimeRecoveryDescription"];
            switch(text_at(recovery, "PointInTimeRecoveryStatus") == "ENABLED")
        });
        let class = match text_at(&table["TableClassSummary"], "TableClass") {
            "" => "STANDARD",
            class => class,
        };
        let is_protected = table["DeletionProtectionEnabled"].as_bool();
        settings([
            ("State", text(&table["TableStatus"])),
            ("Capacity", Some(capacity(table, table))),
            ("Table class", Some(class.to_owned())),
            (
                "Items",
                table["ItemCount"].as_u64().map(|count| count.to_string()),
            ),
            ("Size", table["TableSizeBytes"].as_u64().map(size_text)),
            ("Stream", Some(stream)),
            ("Time to live", time_to_live),
            ("Encryption", Some(encryption)),
            (
                "Deletion protection",
                Some(switch(is_protected == Some(true))),
            ),
            ("Point-in-time recovery", recovery),
        ])
    }

    /// Lists the attributes of the sample. A table has no list of its attributes.
    fn attributes(&self) -> Option<Listing> {
        let sample = self.sample.as_ref()?;
        let mut attributes: Vec<(&str, Vec<&str>, usize)> = Vec::new();
        for (name, value) in sample.iter().filter_map(Data::fields).flatten() {
            let position = attributes.iter().position(|(known, ..)| known == name);
            let position = position.unwrap_or_else(|| {
                attributes.push((name, Vec::new(), 0));
                attributes.len() - 1
            });
            let (_, types, count) = &mut attributes[position];
            *count += 1;
            if !types.contains(&value.type_name()) {
                types.push(value.type_name());
            }
        }
        let rows = attributes.into_iter().map(|(name, types, count)| {
            let share = format!("{}%", count * 100 / sample.len());
            vec![name.to_owned(), types.join(", "), share]
        });
        let items = if sample.len() == 1 { "item" } else { "items" };
        Some(Listing {
            note: Some(format!(
                "The attributes come from a sample of {} {items}. Other items can have more \
                 attributes.",
                sample.len()
            )),
            ..listing("Attributes", ["Name", "Types", "Share"], rows.collect())
        })
    }
}

fn listing<const N: usize>(title: &str, columns: [&str; N], rows: Vec<Vec<String>>) -> Listing {
    Listing {
        title: title.to_owned(),
        columns: columns.map(str::to_owned).into(),
        rows,
        note: None,
    }
}

/// Lists the known settings.
fn settings<const N: usize>(rows: [(&str, Option<String>); N]) -> Listing {
    let rows = rows.into_iter();
    let rows = rows.filter_map(|(name, value)| Some(vec![name.to_owned(), value?]));
    Listing {
        note: Some(ESTIMATE.to_owned()),
        ..listing("Settings", ["Name", "Value"], rows.collect())
    }
}

fn keys(keys: &[Key]) -> Listing {
    let rows = keys.iter().map(|key| {
        let role = if key.is_partition {
            "Partition key"
        } else {
            "Sort key"
        };
        vec![
            key.name.clone(),
            key.type_name().to_owned(),
            role.to_owned(),
        ]
    });
    listing("Keys", ["Attribute", "Type", "Role"], rows.collect())
}

/// Describes the key of an index in one line.
fn key_text(keys: &[Key]) -> String {
    let keys = keys.iter().map(|key| match key.is_partition {
        true => format!("{} (partition key)", key.name),
        false => format!("{} (sort key)", key.name),
    });
    keys.collect::<Vec<_>>().join(", ")
}

/// Describes the attributes that an index contains.
fn projection(index: &Value) -> String {
    let projection = &index["Projection"];
    match text_at(projection, "ProjectionType") {
        "ALL" => "All".to_owned(),
        "KEYS_ONLY" => "Keys only".to_owned(),
        "INCLUDE" => {
            let names = list_at(projection, "NonKeyAttributes").iter();
            let names: Vec<&str> = names.filter_map(Value::as_str).collect();
            format!("Keys, {}", names.join(", "))
        }
        other => other.to_owned(),
    }
}

/// Describes how the server limits the requests for a table or for an index.
fn capacity(table: &Value, owner: &Value) -> String {
    if is_on_demand(table) {
        return "On demand".to_owned();
    }
    let throughput = &owner["ProvisionedThroughput"];
    let [read, write] = UNIT_FIELDS.map(|field| throughput[field].as_u64().unwrap_or(0));
    format!("Provisioned ({read} read units, {write} write units)")
}

fn is_on_demand(table: &Value) -> bool {
    text_at(&table["BillingModeSummary"], "BillingMode") == ON_DEMAND
}

fn count_text(count: Option<u64>) -> String {
    count.map_or_else(String::new, |count| count.to_string())
}

fn text(value: &Value) -> Option<String> {
    value.as_str().map(str::to_owned)
}

/// Writes a number of bytes with one decimal place.
fn size_text(bytes: u64) -> String {
    let mut unit = 0;
    let mut divisor = 1;
    while bytes / divisor >= KILOBYTE && unit + 1 < UNITS.len() {
        divisor *= KILOBYTE;
        unit += 1;
    }
    match unit {
        0 => format!("{bytes} {}", UNITS[0]),
        _ => {
            let tenths = bytes / (divisor / KILOBYTE) * 10 / KILOBYTE;
            format!("{}.{} {}", tenths / 10, tenths % 10, UNITS[unit])
        }
    }
}

/// Returns the fields of an object that a request accepts.
fn pick(value: &Value, names: &[&str]) -> Value {
    let fields = names.iter().filter_map(|name| {
        let value = value.get(name).filter(|value| !value.is_null())?;
        Some(((*name).to_owned(), value.clone()))
    });
    Value::Object(fields.collect::<Map<_, _>>())
}

/// Writes the command that creates the table with its indexes. It contains only the fields that
/// the operation accepts.
fn definition(table: &Value) -> String {
    let is_on_demand = is_on_demand(table);
    let index = |index: &Value, is_global: bool| {
        let mut fields = pick(index, &["IndexName", "KeySchema", "Projection"]);
        if is_global {
            throughput(&mut fields, index, is_on_demand);
        }
        fields
    };
    let indexes = |list: &str, is_global| {
        let indexes = list_at(table, list).iter();
        let indexes: Vec<Value> = indexes.map(|value| index(value, is_global)).collect();
        indexes
    };
    let vectors = list_at(table, "VectorIndexes").iter();
    let vectors: Vec<Value> = vectors.map(|index| pick(index, &VECTOR_FIELDS)).collect();
    let mode = if is_on_demand {
        ON_DEMAND
    } else {
        "PROVISIONED"
    };

    let mut fields = vec![
        ("TableName", table["TableName"].clone()),
        (
            "AttributeDefinitions",
            table["AttributeDefinitions"].clone(),
        ),
        ("KeySchema", table["KeySchema"].clone()),
        (
            "LocalSecondaryIndexes",
            indexes("LocalSecondaryIndexes", false).into(),
        ),
        (
            "GlobalSecondaryIndexes",
            indexes("GlobalSecondaryIndexes", true).into(),
        ),
        ("VectorIndexes", vectors.into()),
        ("BillingMode", mode.into()),
    ];
    let mut limits = json!({});
    throughput(&mut limits, table, is_on_demand);
    for name in ["ProvisionedThroughput", "OnDemandThroughput"] {
        fields.push((name, limits[name].take()));
    }
    fields.push((
        "TableClass",
        table["TableClassSummary"]["TableClass"].clone(),
    ));
    if table["StreamSpecification"]["StreamEnabled"] == true {
        let stream = pick(
            &table["StreamSpecification"],
            &["StreamEnabled", "StreamViewType"],
        );
        fields.push(("StreamSpecification", stream));
    }
    if let Some(key) = table["SSEDescription"]["KMSMasterKeyArn"].as_str() {
        let kind = text_at(&table["SSEDescription"], "SSEType");
        let encryption = json!({"Enabled": true, "SSEType": kind, "KMSMasterKeyId": key});
        fields.push(("SSESpecification", encryption));
    }
    if table["DeletionProtectionEnabled"] == true {
        fields.push(("DeletionProtectionEnabled", true.into()));
    }
    let is_empty = |value: &Value| value.is_null() || value.as_array().is_some_and(Vec::is_empty);
    let fields = fields.into_iter().filter(|(_, value)| !is_empty(value));
    let fields = fields.map(|(name, value)| (name.to_owned(), data(&value)));
    let body = Data::Object(fields.collect());
    format!("CreateTable {}", body.to_pretty_text())
}

/// Adds the limits for the requests.
fn throughput(fields: &mut Value, owner: &Value, is_on_demand: bool) {
    let (name, names) = match is_on_demand {
        true => ("OnDemandThroughput", ON_DEMAND_FIELDS),
        false => ("ProvisionedThroughput", UNIT_FIELDS),
    };
    if owner[name].is_object() {
        fields[name] = pick(&owner[name], &names);
    }
}

/// Translates JSON of the API.
fn data(value: &Value) -> Data {
    match value {
        Value::Null => Data::Null,
        Value::Bool(value) => Data::Bool(*value),
        Value::Number(number) => Data::Number(number.to_string()),
        Value::String(text) => Data::text(text),
        Value::Array(parts) => Data::Array(parts.iter().map(data).collect()),
        Value::Object(fields) => {
            let fields = fields
                .iter()
                .map(|(name, value)| (name.clone(), data(value)));
            Data::Object(fields.collect())
        }
    }
}

#[cfg(test)]
mod tests;
