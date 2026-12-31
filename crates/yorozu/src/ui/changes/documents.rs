//! The changes of documents, of nodes, and of relationships.

use std::{borrow::Cow, collections::HashSet};

use yorozu_core::{
    ChangeKind, ChangePlan, ChangeReport, Control, Data, DataStore, Document, DocumentChange,
    DocumentQuery, Documents, Error, Permit, Place, PlaceKind,
};

use super::{Current, CurrentValue, Description, FieldChange, Subject, compare::differences};
use crate::ui::data_tree::preview::{labels, preview};

/// The field with the identifier of a document in MongoDB and in a search engine.
const ID: &str = "_id";
/// The field with the index of a document in a search engine.
const INDEX: &str = "_index";

/// Describes and applies the changes of the documents of a place.
#[derive(Clone, Debug)]
pub struct DocumentChanges(pub Place);

fn documents(store: &DataStore) -> Result<&dyn Documents, Error> {
    let missing = || Error::NotPossible("This database has no documents.".to_owned());
    store.documents().ok_or_else(missing)
}

/// Returns the text that identifies a document. The text of a node starts with its labels
/// and its properties, because its identifier says nothing to the user.
fn title(document: &Document) -> String {
    match &document.value {
        Data::Node(_) | Data::Relationship(_) => preview(&document.value),
        _ => preview(&document.id),
    }
}

/// Returns the content that the server stores. Neo4j has no `null`, so a property with the
/// value is not a part of a node or of a relationship, and the command does not contain it.
pub(in crate::ui) fn stored_form(value: &Data) -> Cow<'_, Data> {
    let is_graph = matches!(value, Data::Node(_) | Data::Relationship(_));
    let mut value = Cow::Borrowed(value);
    if is_graph {
        match value.to_mut() {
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
        match change {
            DocumentChange::Insert(value) => {
                let title = match value {
                    Data::Node(_) => "New node",
                    Data::Relationship(_) => "New relationship",
                    _ => "New document",
                };
                let fields = parts(&stored_form(value)).into_iter();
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
                title: title(before),
                fields: differences(&before.value, &stored_form(after)),
            },
            DocumentChange::Delete(document) => {
                // The title contains the identifier.
                let fields = parts(&document.value).into_iter();
                let fields = fields.filter(|(name, _)| name != ID);
                Description {
                    kind: ChangeKind::Delete,
                    title: title(document),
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
        control: &Control,
    ) -> Result<Option<Current>, Error> {
        let (before, after) = match change {
            DocumentChange::Insert(_) => return Ok(None),
            DocumentChange::Replace { before, after } => (before, Some(after)),
            DocumentChange::Delete(before) => (before, None),
        };
        let query = DocumentQuery {
            filter: self.condition(&before.id),
            sort: Vec::new(),
            page_size: 1,
        };
        let page = documents(store)?.page(&self.0, &query, None, control)?;
        let Some(current) = page.documents.into_iter().next() else {
            return Ok(Some(Current::Missing));
        };
        let all = differences(&before.value, &current.value);
        let same = after.map(|after| same_fields(&before.value, after, &current.value));
        // A command that replaces the complete document fails after a change of any field.
        let differences = same.filter(|same| !same.is_empty()).unwrap_or(all);
        let values = differences.into_iter().map(|difference| CurrentValue {
            name: difference.name,
            value: difference.after,
        });
        Ok(Some(Current::Values(values.collect())))
    }
}

impl DocumentChanges {
    /// Writes the condition for the document with an identifier.
    fn condition(&self, id: &Data) -> String {
        let by_id = |id: &Data| format!(r#"{{"ids": {{"values": [{}]}}}}"#, id.to_text());
        if self.0.kind == PlaceKind::Index {
            return by_id(id);
        }
        // Several indexes can contain the same identifier.
        if let (PlaceKind::Alias | PlaceKind::DataStream, Some(name), Some(index)) =
            (self.0.kind, id.get(ID), id.get(INDEX))
        {
            let (name, index) = (by_id(name), index.to_text());
            return format!(
                r#"{{"bool": {{"filter": [{name}, {{"term": {{"{INDEX}": {index}}}}}]}}}}"#
            );
        }
        let id = id.to_text();
        match self.0.kind {
            PlaceKind::Label => format!("elementId(n) = {id}"),
            PlaceKind::RelationshipType => format!("elementId(r) = {id}"),
            _ => format!(r#"{{"{ID}": {id}}}"#),
        }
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
