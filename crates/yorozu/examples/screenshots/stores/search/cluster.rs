//! The state of the sample server, and its answer to each request.

#[path = "cluster/describe.rs"]
mod describe;
#[path = "cluster/documents.rs"]
mod documents;

use std::collections::{BTreeMap, HashMap};

use yorozu_core::Data;

use super::{
    answers::{Answer, json, number, object},
    query::Hit,
};

const DESCRIPTION: &str = r#"{"name": "shop-1", "cluster_name": "shop",
    "version": {"distribution": "opensearch", "number": "3.10.1", "build_type": "tar"},
    "tagline": "The OpenSearch Project: https://opensearch.org/"}"#;

/// The indexes and their other names.
#[derive(Default)]
pub struct Cluster {
    pub indexes: BTreeMap<String, Index>,
    pub aliases: BTreeMap<String, Vec<Alias>>,
    /// The indexes of each data stream.
    pub streams: BTreeMap<String, Vec<String>>,
    /// The documents of each point in time.
    points: HashMap<String, Vec<Hit>>,
    next_point: usize,
}

/// An index of an alias.
#[derive(Clone)]
pub struct Alias {
    pub index: String,
    pub is_write_index: bool,
}

pub struct Index {
    mappings: Data,
    documents: Vec<Stored>,
    /// The number of the next change.
    next: usize,
}

struct Stored {
    id: String,
    /// The value that selects the shard of the document.
    routing: Option<String>,
    number: usize,
    content: Data,
}

impl Stored {
    /// Returns whether a request concerns the document. The real server has an identifier only
    /// once in each shard, and the routing selects the shard. The sample gives each routing a
    /// shard of its own.
    fn is_at(&self, id: &str, address: &Address) -> bool {
        self.id == id && self.routing.as_deref() == address.parameter("routing")
    }
}

/// A path without the parameters, and the parameters.
struct Address {
    parts: Vec<String>,
    parameters: HashMap<String, String>,
}

impl Index {
    pub fn new(mappings: Data, documents: impl IntoIterator<Item = (String, Data)>) -> Self {
        let documents = documents.into_iter().enumerate();
        let documents: Vec<Stored> = documents
            .map(|(number, (id, content))| Stored {
                id,
                routing: None,
                number,
                content,
            })
            .collect();
        Self {
            mappings,
            next: documents.len(),
            documents,
        }
    }
}

impl Address {
    fn read(path: &str) -> Self {
        let (name, parameters) = path.split_once('?').unwrap_or((path, ""));
        let parts = name.split('/').filter(|part| !part.is_empty());
        let parameters = parameters.split('&').filter(|part| !part.is_empty());
        let parameters = parameters.map(|part| {
            let (name, value) = part.split_once('=').unwrap_or((part, ""));
            (decode(name), decode(value))
        });
        Self {
            parts: parts.map(decode).collect(),
            parameters: parameters.collect(),
        }
    }

    fn parameter(&self, name: &str) -> Option<&str> {
        self.parameters.get(name).map(String::as_str)
    }
}

/// Replaces the codes such as `%2F`.
fn decode(text: &str) -> String {
    let mut bytes = Vec::with_capacity(text.len());
    let mut rest = text.as_bytes();
    while let Some((first, after)) = rest.split_first() {
        let code = after.get(..2).filter(|_| *first == b'%');
        let code = code.and_then(|code| std::str::from_utf8(code).ok());
        match code.and_then(|code| u8::from_str_radix(code, 16).ok()) {
            Some(byte) => {
                bytes.push(byte);
                rest = &after[2..];
            }
            None => {
                bytes.push(*first);
                rest = after;
            }
        }
    }
    String::from_utf8_lossy(&bytes).into_owned()
}

impl Cluster {
    /// Answers a request. The server knows only the requests of the tests and of the pictures.
    pub fn answer(&mut self, method: &str, path: &str, body: &str) -> Answer {
        let address = Address::read(path);
        let parts: Vec<&str> = address.parts.iter().map(String::as_str).collect();
        let content = match body.trim() {
            "" => Data::Object(Vec::new()),
            text => match Data::parse(text) {
                Ok(content) => content,
                Err(error) => {
                    return Answer::error(400, "parse_exception", &error.message, &[]);
                }
            },
        };
        let answer = match (method, parts.as_slice()) {
            ("GET", []) => Ok(Answer::ok(json(DESCRIPTION))),
            ("GET", ["_tasks"]) => Ok(Answer::ok(json(r#"{"tasks": []}"#))),
            ("GET", ["_resolve", "index", _]) => Ok(Answer::ok(self.names())),
            ("GET", ["_cat", "indices"]) => self.sizes(None, &address),
            ("GET", ["_cat", "indices", name]) => self.sizes(Some(name), &address),
            ("GET", ["_cluster", "health"]) => Ok(Answer::ok(self.health())),
            ("GET", ["_field_caps"]) => Ok(Answer::ok(json("{}"))),
            ("GET", ["_data_stream", name]) => self.describe_stream(name),
            ("POST", ["_aliases"]) => Ok(self.change_aliases(&content)),
            ("POST", [name, "_search", "point_in_time"]) => self.open_point(name),
            ("DELETE", ["_search", "point_in_time"]) => Ok(self.close_points(&content)),
            ("GET" | "POST", ["_search"]) => self.search(None, &content, body),
            ("GET" | "POST", [name, "_search"]) => self.search(Some(name), &content, body),
            ("GET" | "POST", [name, "_count"]) => self.count(name, &content, body),
            ("GET" | "POST", [name, "_validate", "query"]) => self.validate(name, &content),
            ("POST", [name, "_refresh"]) => self
                .resolve(name)
                .map(|_| Answer::ok(object([("_shards", super::answers::shards())]))),
            ("POST", [name, "_rollover"]) => self.roll_over(name),
            ("POST", [name, "_delete_by_query"]) => self.delete_found(name, &content, body),
            ("GET", [name, "_mapping"]) => self.describe(name, true),
            ("GET", [name, "_doc", id]) => self.find(name, id, &address),
            ("PUT", [name, "_create", id]) => self.create(name, id, content, &address),
            ("PUT", [name, "_doc", id]) => self.replace(name, id, content, &address),
            ("DELETE", [name, "_doc", id]) => self.delete(name, id, &address),
            ("GET", [name]) => self.describe(name, false),
            ("PUT", [name]) => Ok(self.create_index(name, &content)),
            ("DELETE", [name]) => self.delete_index(name),
            _ => {
                let reason = format!("no handler found for uri [{path}] and method [{method}]");
                let body = object([("error", Data::Text(reason))]);
                Ok(Answer { status: 400, body })
            }
        };
        answer.unwrap_or_else(|failure| failure)
    }

    /// Returns the indexes of a name. The name can be an alias or a data stream.
    fn resolve(&self, name: &str) -> Result<Vec<String>, Answer> {
        if self.indexes.contains_key(name) {
            return Ok(vec![name.to_owned()]);
        }
        if let Some(indexes) = self.aliases.get(name) {
            return Ok(indexes.iter().map(|alias| alias.index.clone()).collect());
        }
        let stream = self.streams.get(name).cloned();
        stream.ok_or_else(|| Answer::missing_index(name))
    }

    /// Returns the index that receives a new document.
    fn write_index(&self, name: &str) -> Result<String, Answer> {
        let indexes = self.resolve(name)?;
        let aliases = self.aliases.get(name).map(Vec::as_slice);
        let index = match aliases.unwrap_or_default() {
            [] => indexes.last(),
            [only] => Some(&only.index),
            aliases => {
                let mut aliases = aliases.iter();
                let alias = aliases.find(|alias| alias.is_write_index);
                alias.map(|alias| &alias.index)
            }
        };
        index.cloned().ok_or_else(|| {
            let reason = format!(
                "no write index is defined for alias [{name}]. The write index may be explicitly \
                 disabled using is_write_index=false or the alias points to multiple indices \
                 without one being designated as a write index"
            );
            Answer::error(400, "illegal_argument_exception", &reason, &[])
        })
    }

    /// Returns the documents of a name in the order of the server.
    fn hits(&self, name: &str) -> Result<Vec<Hit>, Answer> {
        let indexes = self.resolve(name)?;
        let hits = indexes.iter().flat_map(|index| {
            let documents = self.indexes[index].documents.iter();
            documents.map(|document| Hit {
                index: index.clone(),
                id: document.id.clone(),
                routing: document.routing.clone(),
                number: document.number,
                content: document.content.clone(),
            })
        });
        Ok(hits.collect())
    }

    fn open_point(&mut self, name: &str) -> Result<Answer, Answer> {
        let hits = self.hits(name)?;
        self.next_point += 1;
        let id = format!("point-{}", self.next_point);
        self.points.insert(id.clone(), hits);
        Ok(Answer::ok(object([
            ("pit_id", Data::Text(id)),
            ("_shards", super::answers::shards()),
        ])))
    }

    fn close_points(&mut self, content: &Data) -> Answer {
        let Some(Data::Array(ids)) = content.get("pit_id") else {
            return Answer::error(400, "illegal_argument_exception", "no pit_id", &[]);
        };
        let pits = ids.iter().map(|id| {
            let is_known = id.as_text().and_then(|id| self.points.remove(id)).is_some();
            object([("pit_id", id.clone()), ("successful", Data::Bool(is_known))])
        });
        Answer::ok(object([("pits", Data::Array(pits.collect()))]))
    }

    fn change_aliases(&mut self, content: &Data) -> Answer {
        let Some(Data::Array(actions)) = content.get("actions") else {
            return Answer::error(400, "illegal_argument_exception", "no actions", &[]);
        };
        for action in actions {
            let text = |rules: &Data, name| {
                let text = rules.get(name).and_then(Data::as_text);
                text.unwrap_or_default().to_owned()
            };
            if let Some(rules) = action.get("add") {
                let alias = Alias {
                    index: text(rules, "index"),
                    is_write_index: rules.get("is_write_index") == Some(&Data::Bool(true)),
                };
                if !self.indexes.contains_key(&alias.index) {
                    return Answer::missing_index(&alias.index);
                }
                let list = self.aliases.entry(text(rules, "alias")).or_default();
                list.retain(|known| known.index != alias.index);
                list.push(alias);
            }
        }
        Answer::acknowledged()
    }

    fn create_index(&mut self, name: &str, content: &Data) -> Answer {
        if self.indexes.contains_key(name) {
            let reason = format!("index [{name}] already exists");
            return Answer::error(400, "resource_already_exists_exception", &reason, &[]);
        }
        let mappings = content.get("mappings").cloned();
        let mappings = mappings.unwrap_or_else(|| json("{}"));
        self.indexes
            .insert(name.to_owned(), Index::new(mappings, []));
        Answer::ok(object([
            ("acknowledged", Data::Bool(true)),
            ("shards_acknowledged", Data::Bool(true)),
            ("index", Data::text(name)),
        ]))
    }

    /// Adds a new index to a data stream.
    fn roll_over(&mut self, name: &str) -> Result<Answer, Answer> {
        let parts = self.streams.get_mut(name);
        let parts = parts.ok_or_else(|| Answer::missing_index(name))?;
        let old = parts.last().cloned().unwrap_or_default();
        let new = format!(".ds-{name}-{:06}", parts.len() + 1);
        parts.push(new.clone());
        let mappings = self.indexes[&old].mappings.clone();
        self.indexes.insert(new.clone(), Index::new(mappings, []));
        Ok(Answer::ok(object([
            ("acknowledged", Data::Bool(true)),
            ("old_index", Data::Text(old)),
            ("new_index", Data::Text(new)),
            ("rolled_over", Data::Bool(true)),
        ])))
    }

    fn delete_index(&mut self, name: &str) -> Result<Answer, Answer> {
        if self.indexes.remove(name).is_none() {
            return Err(Answer::missing_index(name));
        }
        for list in self.aliases.values_mut() {
            list.retain(|alias| alias.index != name);
        }
        self.aliases.retain(|_, list| !list.is_empty());
        Ok(Answer::acknowledged())
    }

    fn health(&self) -> Data {
        let shards = number(self.indexes.len());
        let nothing = || Data::integer(0);
        object([
            ("cluster_name", Data::text("shop")),
            ("status", Data::text("green")),
            ("timed_out", Data::Bool(false)),
            ("number_of_nodes", Data::integer(1)),
            ("number_of_data_nodes", Data::integer(1)),
            ("active_primary_shards", shards.clone()),
            ("active_shards", shards),
            ("relocating_shards", nothing()),
            ("initializing_shards", nothing()),
            ("unassigned_shards", nothing()),
            ("number_of_pending_tasks", nothing()),
            (
                "active_shards_percent_as_number",
                Data::Number("100.0".to_owned()),
            ),
        ])
    }
}
