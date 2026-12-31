//! The names of the server, and the description of an index.

use yorozu_core::Data;

use super::{
    super::answers::{Answer, json, object},
    Address, Cluster, Index,
};

/// The columns of the list with the indexes, in the order of the server.
const COLUMNS: [&str; 10] = [
    "health",
    "status",
    "index",
    "uuid",
    "pri",
    "rep",
    "docs.count",
    "docs.deleted",
    "store.size",
    "pri.store.size",
];
/// The size of a document in bytes for the list.
const DOCUMENT_SIZE: usize = 220;

fn texts<'a>(names: impl IntoIterator<Item = &'a String>) -> Data {
    Data::Array(names.into_iter().map(Data::text).collect())
}

/// Returns an identifier that belongs to a name.
fn uuid(name: &str) -> String {
    let sum = name.bytes().fold(7_usize, |sum, byte| {
        sum.wrapping_mul(31).wrapping_add(byte.into())
    });
    let shop = super::super::super::shop::mix(sum);
    format!("{shop:016x}")
}

impl Cluster {
    /// Returns the data stream that contains an index.
    fn stream_of(&self, index: &str) -> Option<&String> {
        let mut streams = self.streams.iter();
        let stream = streams.find(|(_, parts)| parts.iter().any(|part| part == index));
        stream.map(|(name, _)| name)
    }

    fn aliases_of(&self, index: &str) -> impl Iterator<Item = &String> {
        let aliases = self.aliases.iter();
        aliases
            .filter(move |(_, list)| list.iter().any(|alias| alias.index == index))
            .map(|(name, _)| name)
    }

    pub(super) fn names(&self) -> Data {
        let indexes = self.indexes.keys().map(|name| {
            let mut fields = vec![("name".to_owned(), Data::text(name))];
            let aliases = texts(self.aliases_of(name));
            if aliases.count() != Some(0) {
                fields.push(("aliases".to_owned(), aliases));
            }
            let stream = self.stream_of(name);
            let attributes = match stream {
                Some(_) => r#"["hidden", "open"]"#,
                None => r#"["open"]"#,
            };
            fields.push(("attributes".to_owned(), json(attributes)));
            let stream = stream.map(|stream| ("data_stream".to_owned(), Data::text(stream)));
            fields.extend(stream);
            Data::Object(fields)
        });
        let aliases = self.aliases.iter().map(|(name, list)| {
            object([
                ("name", Data::text(name)),
                ("indices", texts(list.iter().map(|alias| &alias.index))),
            ])
        });
        let streams = self.streams.iter().map(|(name, parts)| {
            object([
                ("name", Data::text(name)),
                ("backing_indices", texts(parts)),
                ("timestamp_field", Data::text("@timestamp")),
            ])
        });
        object([
            ("indices", Data::Array(indexes.collect())),
            ("aliases", Data::Array(aliases.collect())),
            ("data_streams", Data::Array(streams.collect())),
        ])
    }

    /// Describes a data stream. The last index receives the new documents.
    pub(super) fn describe_stream(&self, name: &str) -> Result<Answer, Answer> {
        let parts = self.streams.get(name);
        let parts = parts.ok_or_else(|| Answer::missing_index(name))?;
        let indexes = parts.iter().map(|part| {
            object([
                ("index_name", Data::text(part)),
                ("index_uuid", Data::Text(uuid(part))),
            ])
        });
        let stream = object([
            ("name", Data::text(name)),
            ("timestamp_field", json(r#"{"name": "@timestamp"}"#)),
            ("indices", Data::Array(indexes.collect())),
        ]);
        Ok(Answer::ok(object([(
            "data_streams",
            Data::Array(vec![stream]),
        )])))
    }

    /// Lists the indexes. The hidden ones need a parameter.
    pub(super) fn sizes(&self, name: Option<&str>, address: &Address) -> Result<Answer, Answer> {
        let names = match name {
            Some(name) => self.resolve(name)?,
            None => {
                let has_hidden = address.parameter("expand_wildcards") == Some("all");
                let names = self.indexes.keys();
                let names = names.filter(|name| has_hidden || self.stream_of(name).is_none());
                names.cloned().collect()
            }
        };
        let columns: Vec<&str> = match address.parameter("h") {
            Some(columns) => columns.split(',').collect(),
            None => COLUMNS.to_vec(),
        };
        let rows = names.iter().map(|name| {
            let count = self.indexes[name].documents.len();
            let size = format!("{}kb", (count * DOCUMENT_SIZE).div_ceil(1024));
            let fields = columns.iter().map(|column| {
                let text = match *column {
                    "health" => "green".to_owned(),
                    "status" => "open".to_owned(),
                    "index" => name.clone(),
                    "uuid" => uuid(name),
                    "pri" => "1".to_owned(),
                    "docs.count" => count.to_string(),
                    "store.size" | "pri.store.size" => size.clone(),
                    _ => "0".to_owned(),
                };
                ((*column).to_owned(), Data::Text(text))
            });
            Data::Object(fields.collect())
        });
        Ok(Answer::ok(Data::Array(rows.collect())))
    }

    /// Describes the indexes of a name.
    pub(super) fn describe(&self, name: &str, has_only_mappings: bool) -> Result<Answer, Answer> {
        let indexes = self.resolve(name)?.into_iter().map(|name| {
            let Index { mappings, .. } = &self.indexes[&name];
            let mappings = ("mappings", mappings.clone());
            let description = if has_only_mappings {
                object([mappings])
            } else {
                let aliases = self
                    .aliases_of(&name)
                    .map(|alias| (alias.clone(), json("{}")));
                let settings = object([
                    ("index.number_of_replicas", Data::text("0")),
                    ("index.number_of_shards", Data::text("1")),
                    ("index.provided_name", Data::text(&name)),
                    ("index.uuid", Data::Text(uuid(&name))),
                ]);
                object([
                    ("aliases", Data::Object(aliases.collect())),
                    mappings,
                    ("settings", settings),
                ])
            };
            (name, description)
        });
        Ok(Answer::ok(Data::Object(indexes.collect())))
    }
}
