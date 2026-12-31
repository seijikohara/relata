//! Changes documents, and writes the commands for the review.

use yorozu_core::{
    ChangeReport, Data, Document, DocumentChange, Error, Fields, Place, PlaceKind, field,
};

use super::{super::shop::NOW, Collections, ID, content, id_of};

/// The explanation for a new document that the app did not settle.
const NO_ID: &str = "The new document has no field _id, so Yorozu could not undo the change. Add \
                     the field, for example _id: ObjectId().";

/// The rules for the comparison of texts. Every command of the app contains them.
const OPTIONS: &str = r#"{"collation": {"locale": "simple"}}"#;

/// A change with its command.
pub struct Step {
    /// The command, or `None` if the change has no effect.
    pub text: Option<String>,
    /// The fields that must have the value that the user saw. `None` stands for the
    /// complete document.
    fields: Option<Vec<String>>,
    undo: DocumentChange,
}

/// Checks whether the changes are possible for a place.
pub fn check(place: &Place, changes: &[DocumentChange]) -> Result<(), Error> {
    let mut changes = changes.iter();
    let only_inserts = changes.all(|change| matches!(change, DocumentChange::Insert(_)));
    let text = match place.kind {
        PlaceKind::View => "A view is read-only. Change the documents of its collection.",
        PlaceKind::TimeSeries if !only_inserts => {
            "A time series accepts only new documents. MongoDB cannot change or delete a single \
             measurement."
        }
        _ => return Ok(()),
    };
    Err(Error::NotPossible(text.to_owned()))
}

/// Calculates the values such as `ObjectId()`, and adds the identifier to a new document. The
/// values come from a counter, so every image of the app is equal.
pub fn settle(content: Data, is_new: bool, next: &mut usize) -> Data {
    let mut content = calculate(content, next);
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

/// Moves the identifier to the start, as the server does.
fn id_first(value: &Data) -> Result<Data, Error> {
    let mut fields = fields_of(value)?.clone();
    let position = fields.iter().position(|(name, _)| name == ID);
    let position = position.ok_or_else(|| Error::NotPossible(NO_ID.to_owned()))?;
    fields[..=position].rotate_right(1);
    Ok(Data::Object(fields))
}

/// Creates the command for a change.
pub fn step(place: &Place, change: &DocumentChange) -> Result<Step, Error> {
    let command = |operation: &str, arguments: &str| {
        Some(format!("db.{}.{operation}({arguments})", place.name()))
    };
    match change {
        DocumentChange::Insert(value) => {
            let value = id_first(value)?;
            Ok(Step {
                text: command("insertOne", &value.to_text()),
                fields: None,
                undo: DocumentChange::Delete(as_document(value)),
            })
        }
        DocumentChange::Delete(document) => Ok(Step {
            text: command(
                "deleteOne",
                &format!("{}, {OPTIONS}", same_document(document)),
            ),
            fields: None,
            undo: DocumentChange::Insert(document.value.clone()),
        }),
        DocumentChange::Replace { before, after } => {
            let fields = fields_of(after)?;
            if field(fields, ID) != Some(&before.id) {
                return Err(Error::NotPossible(format!(
                    "The field {ID} identifies the document, so it cannot change. Add a new \
                     document, and delete the old one."
                )));
            }
            let names = changed_fields(before, fields);
            let arguments = match &names {
                Some(names) => update(before, after, names),
                None => format!(
                    r#"{}, [{{"$replaceWith": {{"$literal": {}}}}}]"#,
                    same_document(before),
                    after.to_text()
                ),
            };
            let has_effect = before.value != *after;
            Ok(Step {
                text: has_effect
                    .then(|| command("updateOne", &format!("{arguments}, {OPTIONS}")))
                    .flatten(),
                fields: names,
                undo: DocumentChange::Replace {
                    before: as_document(after.clone()),
                    after: before.value.clone(),
                },
            })
        }
    }
}

fn as_document(value: Data) -> Document {
    Document {
        id: id_of(&value),
        value,
        version: None,
    }
}

fn fields_of(value: &Data) -> Result<&Fields, Error> {
    match value {
        Data::Object(fields) => Ok(fields),
        _ => Err(Error::NotPossible(
            "A document consists of fields. Write it as { name: value }.".to_owned(),
        )),
    }
}

/// Returns the names of the fields that differ, or `None` if the server can only replace
/// the complete document.
fn changed_fields(before: &Document, after: &Fields) -> Option<Vec<String>> {
    let old = before.fields();
    let previous = |name: &str| before.value.get(name);
    let changed = after
        .iter()
        .filter(|(name, value)| previous(name) != Some(value));
    let removed = old.iter().filter(|(name, _)| field(after, name).is_none());
    let names: Vec<String> = changed
        .chain(removed)
        .map(|(name, _)| name.clone())
        .collect();
    // The server appends new fields in the order of the alphabet.
    let mut added: Vec<&str> = after.iter().map(|(name, _)| name.as_str()).collect();
    added.retain(|name| previous(name).is_none());
    added.sort_unstable();
    let kept = old.iter().map(|(name, _)| name.as_str());
    let result = kept
        .filter(|name| field(after, name).is_some())
        .chain(added);
    let is_plain = |name: &String| !name.contains('.') && !name.starts_with('$');
    let is_possible =
        names.iter().all(is_plain) && result.eq(after.iter().map(|(name, _)| name.as_str()));
    is_possible.then_some(names)
}

/// Writes the condition and the change for some fields.
fn update(before: &Document, after: &Data, names: &[String]) -> String {
    let conditions = names.iter().map(|name| match before.value.get(name) {
        Some(value) => format!(
            r#"{{"$eq": ["${name}", {{"$literal": {}}}]}}"#,
            value.to_text()
        ),
        None => format!(r#"{{"$eq": [{{"$type": "${name}"}}, "missing"]}}"#),
    });
    let conditions: Vec<String> = conditions.collect();
    let (mut set, mut unset) = (Fields::new(), Fields::new());
    for name in names {
        match after.get(name) {
            Some(value) => set.push((name.clone(), value.clone())),
            None => unset.push((name.clone(), Data::text(""))),
        }
    }
    let operators = [("$set", set), ("$unset", unset)].into_iter();
    let operators = operators
        .filter(|(_, fields)| !fields.is_empty())
        .map(|(name, fields)| (name.to_owned(), Data::Object(fields)));
    format!(
        r#"{{"_id": {{"$eq": {}}}, "$expr": {{"$and": [{}]}}}}, {}"#,
        before.id.to_text(),
        conditions.join(", "),
        Data::Object(operators.collect()).to_text()
    )
}

/// Writes the condition for a document with exactly the same content.
fn same_document(document: &Document) -> String {
    format!(
        r#"{{"_id": {{"$eq": {}}}, "$expr": {{"$eq": ["$$ROOT", {{"$literal": {}}}]}}}}"#,
        document.id.to_text(),
        document.value.to_text()
    )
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
    Ok(ChangeReport {
        applied,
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
    let step = step(place, change)?;
    if let DocumentChange::Insert(value) = change {
        let document = id_first(value)?;
        let id = id_of(&document);
        let documents = data.documents_mut(place.root(), place.name());
        if documents.iter().any(|document| id_of(document) == id) {
            return Err(duplicate(place, &id));
        }
        documents.push(document.clone());
        return Ok(DocumentChange::Delete(as_document(document)));
    }
    let (DocumentChange::Delete(before) | DocumentChange::Replace { before, .. }) = change else {
        return Ok(step.undo);
    };
    let documents = data.documents_mut(place.root(), place.name());
    let is_same = |document: &Data| match &step.fields {
        Some(names) => names
            .iter()
            .all(|name| document.get(name) == before.value.get(name)),
        None => *document == before.value,
    };
    let position = documents
        .iter()
        .position(|document| id_of(document) == before.id && is_same(document));
    let Some(position) = position else {
        let id = before.id.to_text();
        return Err(Error::Conflict(format!("the document {id}")));
    };
    match (change, step.fields) {
        (DocumentChange::Replace { after, .. }, Some(names)) => {
            if let Data::Object(fields) = &mut documents[position] {
                set_fields(fields, after, &names);
            }
        }
        (DocumentChange::Replace { after, .. }, None) => documents[position] = after.clone(),
        _ => drop(documents.remove(position)),
    }
    Ok(step.undo)
}

fn set_fields(fields: &mut Fields, after: &Data, names: &[String]) {
    for name in names {
        let position = fields.iter().position(|(field, _)| field == name);
        match (position, after.get(name).cloned()) {
            (Some(position), Some(value)) => fields[position].1 = value,
            (Some(position), None) => drop(fields.remove(position)),
            (None, Some(value)) => fields.push((name.clone(), value)),
            (None, None) => {}
        }
    }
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
