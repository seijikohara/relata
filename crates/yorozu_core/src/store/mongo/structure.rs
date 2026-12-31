//! The description of a collection.

use mongodb::bson::{Bson, Document, doc};

use super::{
    channel::{Channel, documents_of},
    failure::{self, Failure},
    fields::Fields,
    hub::Hub,
    names, places, values,
};
use crate::{
    Control, Data, Error,
    store::{Listing, Place, PlaceKind, Structure},
};

/// The number of documents of the sample.
const SAMPLE: usize = 1_000;
/// The size of the sample in bytes. The largest document has 16 MB.
const SAMPLE_BYTES: usize = 32 << 20;
/// The time for the sample in milliseconds. A view can calculate each document.
const SAMPLE_TIME: i64 = 10_000;
/// The number of documents in each answer of the server.
const BATCH: u32 = 1_000;
/// The name of the index that every collection has.
const ID_INDEX: &str = "_id_";
/// The fields of an index that are not options of `createIndex`.
const INDEX_INTERNALS: [&str; 5] = ["v", "key", "ns", "textIndexVersion", "2dsphereIndexVersion"];

/// Everything that the server tells about a collection.
struct Description {
    collection: Document,
    fields: Result<Fields, Failure>,
    indexes: Vec<Document>,
    statistics: Vec<Document>,
}

impl Hub {
    /// Describes a collection. A database has no description.
    pub fn structure(&self, place: &Place, control: &Control) -> Result<Structure, Error> {
        let [database, name] = place.path.as_slice() else {
            return Ok(Structure::default());
        };
        let description = self.read(control, |channel| {
            describe(channel, database.clone(), name.clone())
        })?;
        if let Ok(fields) = &description.fields {
            self.known.learn_fields(place, fields.paths());
        }
        Ok(description.structure(name))
    }
}

async fn describe(
    mut channel: Channel,
    database: String,
    name: String,
) -> Result<Description, Failure> {
    let command = doc! { "listCollections": 1, "filter": { "name": &name } };
    let mut collections = channel.all(&database, command, BATCH).await?;
    let Some(collection) = collections.pop() else {
        let text = format!("The collection {name} does not exist any more. Reload the list.");
        return Err(Error::NotPossible(text).into());
    };
    let kind = places::kind(collection.get_str("type").unwrap_or_default());
    let (mut indexes, mut statistics) = (Vec::new(), Vec::new());
    // A view stores nothing.
    if kind != PlaceKind::View {
        let command = doc! { "listIndexes": &name };
        indexes = channel.all(&database, command, BATCH).await?;
        let stage = doc! { "$collStats": { "storageStats": {} } };
        let command = doc! { "aggregate": &name, "pipeline": [stage], "cursor": {} };
        statistics = match channel.all(&database, command, BATCH).await {
            Ok(statistics) => statistics,
            // Reading the documents and reading the sizes are different privileges.
            Err(failure) if failure.code == failure::UNAUTHORIZED => Vec::new(),
            Err(failure) => return Err(failure),
        };
    }
    let fields = match sample(&mut channel, &database, &name).await {
        Err(failure) if failure.can_repeat || failure.error == Error::Canceled => {
            return Err(failure);
        }
        fields => fields,
    };
    Ok(Description {
        collection,
        fields,
        indexes,
        statistics,
    })
}

/// Reads documents from random positions of the collection.
async fn sample(channel: &mut Channel, database: &str, name: &str) -> Result<Fields, Failure> {
    let size = i64::try_from(SAMPLE).unwrap_or_default();
    let command = doc! {
        "aggregate": name,
        "pipeline": [{ "$sample": { "size": size } }],
        "cursor": {},
        "allowDiskUse": true,
        "maxTimeMS": SAMPLE_TIME,
    };
    let mut cursor = channel.read(database, command, BATCH).await?;
    let mut fields = Fields::default();
    let mut bytes = 0;
    while bytes < SAMPLE_BYTES
        && let Some(batch) = channel.next(&mut cursor).await?
    {
        for document in documents_of(&batch)? {
            let document = document?;
            bytes += document.as_bytes().len();
            fields.add(document);
        }
    }
    Ok(fields)
}

impl Description {
    fn structure(&self, name: &str) -> Structure {
        let mut listings = vec![self.fields()];
        if !self.indexes.is_empty() {
            let rows = self.indexes.iter().map(index_row).collect();
            listings.push(listing("Indexes", &["Name", "Keys", "Properties"], rows));
        }
        let options = self.collection.get_document("options");
        let options = options.cloned().unwrap_or_default();
        if !options.is_empty() {
            let rows = options
                .iter()
                .map(|(name, value)| vec![name.clone(), text(value)]);
            listings.push(listing("Options", &["Option", "Value"], rows.collect()));
        }
        let sizes = self.sizes();
        if !sizes.is_empty() {
            listings.push(listing("Statistics", &["Name", "Value"], sizes));
        }
        Structure {
            listings,
            definition: Some(definition(name, &options, &self.indexes)),
        }
    }

    fn fields(&self) -> Listing {
        let columns = ["Field", "Types", "Documents"];
        let (rows, note) = match &self.fields {
            Ok(fields) => {
                let mut note = format!(
                    "The fields come from a sample of {} documents. Other documents can have more \
                     fields.",
                    fields.documents
                );
                if fields.is_limited {
                    note += " The list shows only the first fields.";
                }
                (fields.rows(), note)
            }
            Err(failure) => (
                Vec::new(),
                format!("The server did not return a sample: {}", failure.error),
            ),
        };
        Listing {
            note: Some(note),
            ..listing("Fields", &columns, rows)
        }
    }

    /// Adds the sizes of all shards.
    fn sizes(&self) -> Vec<Vec<String>> {
        let sum = |name: &str| {
            let sizes = self.statistics.iter().filter_map(|part| {
                let sizes = part.get_document("storageStats").ok()?;
                sizes.get(name).and_then(values::as_count)
            });
            sizes.reduce(|a, b| a + b)
        };
        let count = sum("count");
        let average = match (sum("size"), count) {
            (Some(size), Some(count)) if count > 0 => Some(size / count),
            _ => None,
        };
        let rows = [
            ("Documents", count.map(|count| count.to_string())),
            ("Size of the documents", sum("size").map(size)),
            ("Average size of a document", average.map(size)),
            ("Size on the disk", sum("storageSize").map(size)),
            ("Size of the indexes", sum("totalIndexSize").map(size)),
        ];
        let rows = rows.into_iter();
        rows.filter_map(|(name, value)| Some(vec![name.to_owned(), value?]))
            .collect()
    }
}

fn listing(title: &str, columns: &[&str], rows: Vec<Vec<String>>) -> Listing {
    Listing {
        title: title.to_owned(),
        columns: columns.iter().map(|name| (*name).to_owned()).collect(),
        rows,
        note: None,
    }
}

fn text(value: &Bson) -> String {
    values::from_bson(value).map_or_else(|error| error.to_string(), |value| value.to_text())
}

fn document_text(document: &Document) -> String {
    text(&Bson::Document(document.clone()))
}

/// Writes a number of bytes, such as `1.5 MB`.
fn size(bytes: u64) -> String {
    const STEP: f64 = 1_000.0;
    // The text has one decimal place, so the inexact conversion has no effect.
    let mut size = bytes as f64;
    for unit in ["bytes", "KB", "MB", "GB"] {
        if size < STEP {
            return match unit {
                "bytes" => format!("{bytes} bytes"),
                unit => format!("{size:.1} {unit}"),
            };
        }
        size /= STEP;
    }
    format!("{size:.1} TB")
}

fn index_row(index: &Document) -> Vec<String> {
    let is_set = |name: &str| index.get_bool(name).unwrap_or_default();
    let mut properties = Vec::new();
    for (name, label) in [
        ("unique", "unique"),
        ("sparse", "sparse"),
        ("hidden", "hidden"),
        ("clustered", "clustered"),
    ] {
        if is_set(name) {
            properties.push(label.to_owned());
        }
    }
    if let Some(seconds) = index.get("expireAfterSeconds") {
        properties.push(format!("expires after {} seconds", text(seconds)));
    }
    if let Some(filter) = index.get("partialFilterExpression") {
        properties.push(format!("partial: {}", text(filter)));
    }
    if let Some(fields) = index.get("wildcardProjection") {
        properties.push(format!("fields: {}", text(fields)));
    }
    if let Ok(collation) = index.get_document("collation") {
        let locale = collation.get_str("locale").unwrap_or_default();
        properties.push(format!("collation: {locale}"));
    }
    vec![
        index.get_str("name").unwrap_or_default().to_owned(),
        document_text(&index_keys(index)),
        properties.join(", "),
    ]
}

/// Returns the keys as the user wrote them. A text index stores other keys.
fn index_keys(index: &Document) -> Document {
    let keys = index.get_document("key").cloned().unwrap_or_default();
    let Ok(weights) = index.get_document("weights") else {
        return keys;
    };
    let mut written = Document::new();
    for (name, value) in keys {
        match name.as_str() {
            "_fts" => written.extend(weights.keys().map(|name| (name.clone(), "text".into()))),
            "_ftsx" => {}
            _ => {
                written.insert(name, value);
            }
        }
    }
    written
}

/// Writes the commands that create the collection with its indexes.
fn definition(name: &str, options: &Document, indexes: &[Document]) -> String {
    let quoted = Data::text(name).to_text();
    let mut lines = vec![match options.is_empty() {
        true => format!("db.createCollection({quoted});"),
        false => format!("db.createCollection({quoted}, {});", document_text(options)),
    }];
    let collection = names::collection(name);
    for index in indexes {
        // The collection creates its first index itself.
        if index.get_str("name").is_ok_and(|name| name == ID_INDEX)
            || index.get_bool("clustered").unwrap_or_default()
        {
            continue;
        }
        let keys = document_text(&index_keys(index));
        let options = index
            .iter()
            .filter(|(name, _)| !INDEX_INTERNALS.contains(&name.as_str()));
        let options: Document = options
            .map(|(name, value)| (name.clone(), value.clone()))
            .collect();
        let options = document_text(&options);
        lines.push(format!("{collection}.createIndex({keys}, {options});"));
    }
    lines.join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_definition_creates_the_same_collection() {
        let options = doc! { "capped": true, "size": 4096 };
        let indexes = [
            doc! { "v": 2, "key": { "_id": 1 }, "name": "_id_" },
            doc! { "v": 2, "key": { "a": 1, "b": -1 }, "name": "a_1_b_-1", "unique": true },
            doc! {
                "v": 2,
                "key": { "kind": 1, "_fts": "text", "_ftsx": 1 },
                "name": "search",
                "weights": { "title": 1, "body": 2 },
                "textIndexVersion": 3,
            },
        ];
        let lines = [
            r#"db.createCollection("a-b", {"capped": true, "size": 4096});"#,
            r#"db.getCollection("a-b").createIndex({"a": 1, "b": -1}, {"name": "a_1_b_-1", "unique": true});"#,
            r#"db.getCollection("a-b").createIndex({"kind": 1, "title": "text", "body": "text"}, {"name": "search", "weights": {"title": 1, "body": 2}});"#,
        ];
        assert_eq!(definition("a-b", &options, &indexes), lines.join("\n"));
        let empty = definition("orders", &Document::new(), &[]);
        assert_eq!(empty, r#"db.createCollection("orders");"#);
    }

    #[test]
    fn an_index_shows_its_properties() {
        let index = doc! {
            "v": 2,
            "key": { "at": 1 },
            "name": "at_1",
            "sparse": true,
            "expireAfterSeconds": 60,
            "partialFilterExpression": { "a": { "$gt": 5 } },
        };
        let expected = [
            "at_1",
            r#"{"at": 1}"#,
            r#"sparse, expires after 60 seconds, partial: {"a": {"$gt": 5}}"#,
        ];
        assert_eq!(index_row(&index), expected);
    }

    #[test]
    fn a_size_has_a_unit() {
        for (bytes, text) in [
            (0, "0 bytes"),
            (999, "999 bytes"),
            (1_500, "1.5 KB"),
            (2_000_000, "2.0 MB"),
            (5_300_000_000_000, "5.3 TB"),
        ] {
            assert_eq!(size(bytes), text);
        }
    }
}
