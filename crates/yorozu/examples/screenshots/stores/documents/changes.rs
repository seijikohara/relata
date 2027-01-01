//! Changes documents like the real server. The commands for the review come from
//! `yorozu_core`.

use std::collections::BTreeSet;

use yorozu_core::{ChangeReport, Data, Document, DocumentChange, Error, Place, PlaceKind, field};

use super::{super::shop::NOW, Collections, ID, content, id_of};

/// Calculates the values such as `ObjectId()`, and adds the identifier to a new document. The
/// values come from a counter, so every image of the app is equal.
pub fn settle(content: Data, is_new: bool, next: &mut usize) -> Data {
    let mut content = id_first(calculate(content, next));
    if let Data::Object(fields) = &mut content
        && is_new
        && field(fields, ID).is_none()
    {
        *next += 1;
        fields.insert(0, (ID.to_owned(), content::new_id(*next)));
    }
    content
}

fn calculate(content: Data, next: &mut usize) -> Data {
    match content {
        Data::Typed(typed) if typed.arguments.is_empty() => match typed.name.as_str() {
            "ObjectId" => {
                *next += 1;
                content::new_id(*next)
            }
            "UUID" => {
                *next += 1;
                content::new_uuid(*next)
            }
            "Date" | "ISODate" => content::date(NOW),
            _ => Data::Typed(typed),
        },
        Data::Array(parts) => {
            let parts = parts.into_iter().map(|part| calculate(part, next));
            Data::Array(parts.collect())
        }
        Data::Object(fields) => {
            let fields = fields.into_iter();
            Data::Object(
                fields
                    .map(|(name, value)| (name, calculate(value, next)))
                    .collect(),
            )
        }
        content => content,
    }
}

fn as_document(value: Data) -> Document {
    Document {
        id: id_of(&value),
        value,
        version: None,
    }
}

/// Performs the changes one after the other, and stops at the first failure.
pub fn apply(
    data: &mut Collections,
    place: &Place,
    changes: &[DocumentChange],
) -> Result<ChangeReport<DocumentChange>, Error> {
    let mut undo = Vec::new();
    let mut failure = None;
    for change in changes {
        match apply_one(data, place, change) {
            Ok(change) => undo.push(change),
            Err(error) if undo.is_empty() => return Err(error),
            Err(error) => {
                failure = Some(error);
                break;
            }
        }
    }
    let applied = undo.len();
    undo.reverse();
    // Nobody can delete a single document of a time series.
    if place.kind == PlaceKind::TimeSeries {
        undo.clear();
    }
    Ok(ChangeReport {
        applied,
        refused: failure.is_some().then_some(applied),
        failure,
        undo,
    })
}

/// Performs a change, and returns the opposite change.
fn apply_one(
    data: &mut Collections,
    place: &Place,
    change: &DocumentChange,
) -> Result<DocumentChange, Error> {
    let documents = data.documents_mut(place.root(), place.name());
    match change {
        DocumentChange::Insert(value) => {
            let document = id_first(value.clone());
            let id = id_of(&document);
            if documents.iter().any(|document| id_of(document) == id) {
                return Err(duplicate(place, &id));
            }
            documents.push(document.clone());
            Ok(DocumentChange::Delete(as_document(document)))
        }
        DocumentChange::Delete(before) => {
            let position = find(documents, before, |document| *document == before.value)?;
            documents.remove(position);
            Ok(DocumentChange::Insert(before.value.clone()))
        }
        DocumentChange::Replace { before, after } => {
            if compares_document(&before.value, after) {
                let position = find(documents, before, |document| *document == before.value)?;
                documents[position] = after.clone();
            } else {
                let names = changed_fields(&before.value, after);
                let is_same = |document: &Data| {
                    let mut names = names.iter();
                    names.all(|name| document.get(name) == before.value.get(name))
                };
                let position = find(documents, before, is_same)?;
                documents[position] = with_fields(&documents[position], after, &names);
            }
            Ok(DocumentChange::Replace {
                before: as_document(after.clone()),
                after: before.value.clone(),
            })
        }
    }
}

/// Returns whether an update of the fields would give another result. The server can then only
/// replace the complete document.
pub fn compares_document(before: &Data, after: &Data) -> bool {
    with_fields(before, after, &changed_fields(before, after)) != *after
}

/// Moves the identifier to the start, as the server does.
fn id_first(mut value: Data) -> Data {
    if let Data::Object(fields) = &mut value
        && let Some(position) = fields.iter().position(|(name, _)| name == ID)
    {
        fields[..=position].rotate_right(1);
    }
    value
}

/// Returns the position of a document that still has the content that the user saw.
fn find(
    documents: &[Data],
    before: &Document,
    is_same: impl Fn(&Data) -> bool,
) -> Result<usize, Error> {
    let mut documents = documents.iter();
    let position = documents.position(|document| id_of(document) == before.id && is_same(document));
    let id = before.id.to_text();
    position.ok_or_else(|| Error::Conflict(format!("the document {id}")))
}

/// Returns the names of the fields that differ.
fn changed_fields(before: &Data, after: &Data) -> BTreeSet<String> {
    let fields = [before, after].into_iter().filter_map(Data::fields);
    let names = fields.flatten().map(|(name, _)| name);
    let names = names.filter(|name| before.get(name) != after.get(name));
    names.cloned().collect()
}

/// Returns the document with some values of another one. The server appends new fields in the
/// order of the alphabet.
fn with_fields(document: &Data, after: &Data, names: &BTreeSet<String>) -> Data {
    let mut fields = document.fields().cloned().unwrap_or_default();
    for name in names {
        let position = fields.iter().position(|(field, _)| field == name);
        match (position, after.get(name).cloned()) {
            (Some(position), Some(value)) => fields[position].1 = value,
            (Some(position), None) => drop(fields.remove(position)),
            (None, Some(value)) => fields.push((name.clone(), value)),
            (None, None) => {}
        }
    }
    Data::Object(fields)
}

fn duplicate(place: &Place, id: &Data) -> Error {
    Error::Server(yorozu_core::ServerError {
        code: "11000".to_owned(),
        message: format!(
            "E11000 duplicate key error collection: {}.{} index: _id_ dup key: {{ _id: {} }}",
            place.root(),
            place.name(),
            id.to_text()
        ),
        ..yorozu_core::ServerError::default()
    })
}
