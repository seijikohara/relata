//! The changes of documents, of nodes, and of relationships.

use std::{borrow::Cow, collections::HashSet};

use yorozu_core::{
    ChangeKind, ChangePlan, ChangeReport, Control, Data, DataStore, Document, DocumentChange,
    DocumentQuery, Documents, Error, Fields, Permit, Place, PlaceKind, StoreKind,
    store::{cassandra, dynamodb},
};

use super::{
    Current, CurrentValue, Description, FieldChange, Subject, compare::differences,
    unordered::align,
};
use crate::ui::{
    data_tree::preview::{labels, preview, shorten},
    documents::columns::{Words, has_key_fields},
};

/// The field with the identifier of a document in MongoDB and in a search engine.
const ID: &str = "_id";
/// The field with the index of a document in a search engine.
const INDEX: &str = "_index";
/// The field with the value that selects the shard of a document in a search engine.
const ROUTING: &str = "_routing";
const NO_KEY_CONDITION: &str = "A condition cannot contain the key. Close the sheet, and read the \
                                table again.";

/// Describes and applies the changes of the documents of a place.
#[derive(Clone, Debug)]
pub struct DocumentChanges(pub Place);

fn documents(store: &DataStore) -> Result<&dyn Documents, Error> {
    let missing = || Error::NotPossible("This database has no documents.".to_owned());
    store.documents().ok_or_else(missing)
}

/// Writes the identifier of a document in a search engine. Another document can have the same
/// `_id` with another routing. The routing is thus a separate text, which a long `_id` does not
/// cut.
fn search_title(id: &Data) -> String {
    let Some(routing) = id.get(ROUTING).and_then(Data::as_text) else {
        return preview(id);
    };
    let parts = id.fields().into_iter().flatten();
    let parts: Fields = parts.filter(|(name, _)| name != ROUTING).cloned().collect();
    let id = match parts.as_slice() {
        [(name, id)] if name == ID => preview(id),
        _ => preview(&Data::Object(parts)),
    };
    format!("{id} (routing {})", shorten(routing))
}

/// Writes the condition for one document of a search engine. Several indexes, and several
/// shards of an index, can contain the same `_id`.
fn search_condition(id: &Data) -> String {
    let term = |name: &str, value: &Data| {
        let value = value.to_text();
        format!(r#"{{"term": {{"{name}": {value}}}}}"#)
    };
    let name = id.get(ID).unwrap_or(id).to_text();
    let mut filters = vec![format!(r#"{{"ids": {{"values": [{name}]}}}}"#)];
    filters.extend(id.get(INDEX).map(|index| term(INDEX, index)));
    filters.push(match id.get(ROUTING) {
        Some(routing) => term(ROUTING, routing),
        None => {
            format!(r#"{{"bool": {{"must_not": [{{"exists": {{"field": "{ROUTING}"}}}}]}}}}"#)
        }
    });
    format!(r#"{{"bool": {{"filter": [{}]}}}}"#, filters.join(", "))
}

/// Returns the content that the server stores. Neo4j and Cassandra have no `null`, so a property
/// or a column with the value is not a part of the content, and the command for a new one does
/// not contain it.
pub(in crate::ui) fn stored_form(kind: StoreKind, value: &Data) -> Cow<'_, Data> {
    let is_graph = matches!(value, Data::Node(_) | Data::Relationship(_));
    let mut value = Cow::Borrowed(value);
    if is_graph || kind == StoreKind::Cassandra {
        match value.to_mut() {
            Data::Object(fields) => fields.retain(|(_, value)| *value != Data::Null),
            Data::Node(node) => node.properties.retain(|(_, value)| *value != Data::Null),
            Data::Relationship(relationship) => {
                relationship
                    .properties
                    .retain(|(_, value)| *value != Data::Null);
            }
            _ => {}
        }
    }
    value
}

/// Returns all parts of a document with a short text.
fn parts(value: &Data) -> Vec<(String, String)> {
    let mut parts = Vec::new();
    match value {
        Data::Node(node) => parts.push(("Labels".to_owned(), labels(&node.labels))),
        Data::Relationship(relationship) => {
            parts.push(("From".to_owned(), relationship.start.clone()));
            parts.push(("To".to_owned(), relationship.end.clone()));
        }
        _ => {}
    }
    let fields = value.fields().into_iter().flatten();
    parts.extend(fields.map(|(name, value)| (name.clone(), preview(value))));
    parts
}

/// Returns the names of the outer fields that a change concerns.
pub(in crate::ui) fn changed_fields<'a>(before: &'a Data, after: &'a Data) -> HashSet<&'a str> {
    let fields = |data: &'a Data| data.fields().map_or(&[][..], Vec::as_slice);
    let (old, new) = (fields(before), fields(after));
    let find = |list: &'a [(String, Data)], name: &str| {
        let mut list = list.iter();
        list.find(|(field, _)| field == name)
            .map(|(_, value)| value)
    };
    let names = old.iter().chain(new).map(|(name, _)| name.as_str());
    names
        .filter(|name| find(old, name) != find(new, name))
        .collect()
}

impl Subject for DocumentChanges {
    type Change = DocumentChange;

    fn place(&self) -> &Place {
        &self.0
    }

    fn describe(&self, change: &DocumentChange) -> Description {
        let kind = self.store();
        match change {
            DocumentChange::Insert(value) => {
                let title = Words::of(kind, self.0.kind).new;
                let fields = parts(&stored_form(kind, value)).into_iter();
                Description {
                    kind: ChangeKind::Insert,
                    title: title.to_owned(),
                    fields: fields
                        .map(|(name, text)| FieldChange::added(name, text))
                        .collect(),
                }
            }
            DocumentChange::Replace { before, after } => Description {
                kind: ChangeKind::Update,
                title: self.title(before),
                fields: match kind {
                    // A column always exists, so the sheet shows its null.
                    StoreKind::Cassandra => differences(&before.value, after),
                    _ => differences(&before.value, &stored_form(kind, after)),
                },
            },
            DocumentChange::Delete(document) => {
                // The title contains the identifier.
                let is_identifier = |name: &str| match has_key_fields(kind) {
                    true => document.id.get(name).is_some(),
                    false => name == ID,
                };
                let value = match kind {
                    StoreKind::Cassandra => stored_form(kind, &document.value),
                    _ => Cow::Borrowed(&document.value),
                };
                let fields = parts(&value).into_iter();
                let fields = fields.filter(|(name, _)| !is_identifier(name));
                Description {
                    kind: ChangeKind::Delete,
                    title: self.title(document),
                    fields: fields
                        .map(|(name, text)| FieldChange::removed(name, text))
                        .collect(),
                }
            }
        }
    }

    fn targets(&self, change: &DocumentChange) -> Vec<String> {
        match change {
            DocumentChange::Insert(_) => Vec::new(),
            DocumentChange::Replace { before, .. } | DocumentChange::Delete(before) => {
                vec![before.id.to_text()]
            }
        }
    }

    fn plan(&self, store: &DataStore, changes: &[DocumentChange]) -> Result<ChangePlan, Error> {
        documents(store)?.plan(&self.0, changes)
    }

    fn apply(
        &self,
        store: &DataStore,
        changes: &[DocumentChange],
        permit: Permit,
        control: &Control,
    ) -> Result<ChangeReport<DocumentChange>, Error> {
        documents(store)?.apply(&self.0, changes, permit, control)
    }

    fn current(
        &self,
        store: &DataStore,
        change: &DocumentChange,
        is_refused: bool,
        control: &Control,
    ) -> Result<Option<Current>, Error> {
        let (before, after) = match change {
            DocumentChange::Insert(_) => return Ok(None),
            DocumentChange::Replace { before, after } => (before, Some(after)),
            DocumentChange::Delete(before) => (before, None),
        };
        let query = DocumentQuery {
            filter: self.condition(&before.id)?,
            sort: Vec::new(),
            page_size: 1,
        };
        let documents = documents(store)?;
        let page = documents.page(&self.0, &query, None, control)?;
        let Some(current) = page.documents.into_iter().next() else {
            return Ok(Some(Current::Missing));
        };
        let current = align(self.store(), current.value, &before.value);
        // A deletion always compares the complete document.
        let after = after.filter(|after| !documents.compares_document(before, after));
        let same = after.map(|after| same_fields(&before.value, after, &current));
        let differences = match same {
            Some(same) if !same.is_empty() || !is_refused => same,
            _ => differences(&before.value, &current),
        };
        let values = differences.into_iter().map(|difference| CurrentValue {
            name: difference.name,
            value: difference.after,
        });
        Ok(Some(Current::Values(values.collect())))
    }
}

impl DocumentChanges {
    /// Returns the product of the place. Only a table of Cassandra is in a keyspace.
    fn store(&self) -> StoreKind {
        match self.0.kind {
            PlaceKind::Label | PlaceKind::RelationshipType => StoreKind::Neo4j,
            PlaceKind::Index | PlaceKind::Alias | PlaceKind::DataStream => StoreKind::Search,
            PlaceKind::SecondaryIndex => StoreKind::DynamoDb,
            PlaceKind::Table if self.0.path.len() == 1 => StoreKind::DynamoDb,
            PlaceKind::Table | PlaceKind::Namespace => StoreKind::Cassandra,
            PlaceKind::KeySpace => StoreKind::Redis,
            // No product changes the documents of a view.
            PlaceKind::Database
            | PlaceKind::Collection
            | PlaceKind::TimeSeries
            | PlaceKind::View => StoreKind::MongoDb,
        }
    }

    /// Returns the text that identifies a document. The text of a node starts with its labels
    /// and its properties, because its identifier says nothing to the user.
    fn title(&self, document: &Document) -> String {
        match &document.value {
            Data::Node(_) | Data::Relationship(_) => preview(&document.value),
            _ if self.store() == StoreKind::Search => search_title(&document.id),
            _ => preview(&document.id),
        }
    }

    /// Writes the condition for the document with an identifier.
    fn condition(&self, id: &Data) -> Result<String, Error> {
        let write: fn(&str, &Data) -> Option<String> = match self.store() {
            StoreKind::Search => return Ok(search_condition(id)),
            StoreKind::DynamoDb => |name, value| dynamodb::write_condition(name, Some(value)),
            // The server finds the row with the complete key.
            StoreKind::Cassandra => {
                |name, value| cassandra::write_condition(name, Some(value), true)
            }
            StoreKind::MongoDb | StoreKind::Redis | StoreKind::Neo4j => {
                let id = id.to_text();
                return Ok(match self.0.kind {
                    PlaceKind::Label => format!("elementId(n) = {id}"),
                    PlaceKind::RelationshipType => format!("elementId(r) = {id}"),
                    _ => format!(r#"{{"{ID}": {id}}}"#),
                });
            }
        };
        let parts = id.fields().into_iter().flatten();
        let parts: Option<Vec<String>> = parts.map(|(name, value)| write(name, value)).collect();
        // An empty condition would select another document.
        parts
            .filter(|parts| !parts.is_empty())
            .map(|parts| parts.join(" AND "))
            .ok_or_else(|| Error::NotPossible(NO_KEY_CONDITION.to_owned()))
    }
}

/// Returns the differences of the present document in the fields that the user changed.
fn same_fields(before: &Data, after: &Data, current: &Data) -> Vec<FieldChange> {
    let names = changed_fields(before, after);
    let has_labels = matches!(
        (before, after),
        (Data::Node(old), Data::Node(new)) if old.labels != new.labels
    );
    let keep = |value: &Data| only(value.clone(), &names, has_labels);
    differences(&keep(before), &keep(current))
}

/// Keeps only some fields of a document.
fn only(mut value: Data, names: &HashSet<&str>, has_labels: bool) -> Data {
    let fields = match &mut value {
        Data::Object(fields) => fields,
        Data::Relationship(relationship) => &mut relationship.properties,
        Data::Node(node) => {
            if !has_labels {
                node.labels.clear();
            }
            &mut node.properties
        }
        _ => return value,
    };
    fields.retain(|(name, _)| names.contains(name.as_str()));
    value
}

#[cfg(test)]
mod tests {
    use super::*;

    fn data(text: &str) -> Data {
        Data::parse(text).unwrap()
    }

    fn document(key: &str, value: &str) -> Document {
        Document {
            id: data(key),
            value: data(value),
            version: None,
        }
    }

    fn orders() -> DocumentChanges {
        DocumentChanges(Place::new(PlaceKind::Table, ["orders"]))
    }

    fn rows() -> DocumentChanges {
        DocumentChanges(Place::new(PlaceKind::Table, ["shop", "orders"]))
    }

    /// Writes the title and the parts, such as `note: 1 > 2`.
    fn write(changes: &DocumentChanges, change: &DocumentChange) -> Vec<String> {
        let description = changes.describe(change);
        let parts = description.fields.into_iter().map(|field| {
            let text = |value: Option<String>| value.unwrap_or_else(|| "-".to_owned());
            format!(
                "{}: {} > {}",
                field.name,
                text(field.before),
                text(field.after)
            )
        });
        std::iter::once(description.title).chain(parts).collect()
    }

    #[test]
    fn a_change_of_a_table_has_the_words_of_its_product() {
        let new = DocumentChange::Insert(data("{id: 1, note: null}"));
        assert_eq!(
            write(&orders(), &new),
            ["New item", "id: - > 1", "note: - > null"]
        );
        // The command for a new row of Cassandra does not contain null.
        assert_eq!(write(&rows(), &new), ["New row", "id: - > 1"]);
    }

    #[test]
    fn a_description_shows_null_of_cassandra() {
        let before = document("{id: 1}", "{id: 1, a: 5, b: null}");
        let change = DocumentChange::Replace {
            before: before.clone(),
            after: data("{id: 1, a: null, b: 2}"),
        };
        assert_eq!(
            write(&rows(), &change),
            [r#"{"id": 1}"#, "a: 5 > null", "b: null > 2"]
        );
        let deletion = DocumentChange::Delete(before);
        assert_eq!(write(&rows(), &deletion), [r#"{"id": 1}"#, "a: 5 > -"]);
    }

    #[test]
    fn the_title_contains_the_complete_key() {
        let change = DocumentChange::Delete(document(
            r#"{customer: "a", at: 2}"#,
            r#"{customer: "a", at: 2, _id: 3}"#,
        ));
        assert_eq!(
            write(&orders(), &change),
            [r#"{"customer": "a", "at": 2}"#, "_id: 3 > -"]
        );
    }

    #[test]
    fn a_condition_contains_the_complete_key() {
        let key = data(r#"{customer: "it's", at: 2}"#);
        assert_eq!(
            orders().condition(&key).unwrap(),
            r#""customer" = 'it''s' AND "at" = 2"#
        );
        assert_eq!(
            rows().condition(&key).unwrap(),
            "customer = 'it''s' AND at = 2"
        );
        for key in [r#"{id: Binary("AA==")}"#, "{}"] {
            assert!(orders().condition(&data(key)).is_err(), "{key}");
        }
        assert!(rows().condition(&data("{id: [1]}")).is_err());
        let products = DocumentChanges(Place::new(PlaceKind::Collection, ["shop", "products"]));
        assert_eq!(
            products.condition(&Data::integer(1)).unwrap(),
            r#"{"_id": 1}"#
        );
    }
}
