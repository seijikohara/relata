//! Creates the requests and the statements for changes of items.

use serde_json::{Map, Value, json};

use super::{
    ChangePlan, Document, DocumentChange, Place, PlaceKind, partiql,
    value::{significant, write_item},
};
use crate::{Data, Error, Fields};

/// The largest number of changes of one request.
const MAX_CHANGES: usize = 100;
/// The largest size of the items of one request, in bytes.
const MAX_SIZE: usize = 4 * 1024 * 1024;
/// The largest number of operators and functions of an expression.
const MAX_OPERATORS: usize = 300;
/// The largest length of an expression, in bytes.
const MAX_EXPRESSION: usize = 4096;
/// The largest length of a statement in PartiQL.
const MAX_STATEMENT: usize = 8192;
const PARAMETERS: &str = "PartiQL has no form for a binary value, so ? stands for each one.";
const LONG_STATEMENT: &str = "The console accepts statements with up to 8,192 characters, so it \
                              cannot run the longer ones.";

/// A change in the form for the server.
#[derive(Clone, Debug)]
pub(super) struct Draft {
    /// The element of `TransactItems`.
    pub request: Value,
    /// The item for a message.
    pub subject: String,
    /// The change as a statement.
    command: String,
    /// Equal for two changes of the same item. The text is empty if the key is unknown.
    pub identity: String,
    /// The number of bytes that the change needs in a request. It is never too small.
    size: usize,
}

/// The names and the values of an expression. Placeholders permit all names.
#[derive(Debug, Default)]
struct Expression {
    names: Map<String, Value>,
    values: Map<String, Value>,
    conditions: Vec<String>,
    /// The attributes of the statement in PartiQL.
    statement: Vec<String>,
}

impl Expression {
    fn name(&mut self, name: &str) -> String {
        let placeholder = format!("#{}", self.names.len());
        self.names.insert(placeholder.clone(), name.into());
        placeholder
    }

    fn value(&mut self, value: Value) -> String {
        let placeholder = format!(":{}", self.values.len());
        self.values.insert(placeholder.clone(), value);
        placeholder
    }

    /// Requires that the item exists.
    fn exists(keys: &Fields) -> Self {
        let mut expression = Self::default();
        let key = keys.first().map_or("", |(name, _)| name.as_str());
        let placeholder = expression.name(key);
        expression
            .conditions
            .push(format!("attribute_exists({placeholder})"));
        for (name, value) in keys {
            let condition = partiql::condition(name, Some(value));
            expression.statement.push(condition);
        }
        expression
    }

    /// Requires that an attribute has the value that the user saw.
    fn expect(&mut self, placeholder: &str, name: &str, seen: Option<(&Data, &Value)>) {
        let condition = match seen {
            Some((_, value)) => format!("{placeholder} = {}", self.value(value.clone())),
            None => format!("attribute_not_exists({placeholder})"),
        };
        self.conditions.push(condition);
        let condition = partiql::condition(name, seen.map(|(data, _)| data));
        self.statement.push(condition);
    }

    fn condition(&self) -> String {
        self.conditions.join(" AND ")
    }

    /// Returns whether the server accepts the condition.
    fn is_small(&self) -> bool {
        // Each condition has one operator or function, and `AND` connects two conditions.
        self.conditions.len() * 2 - 1 <= MAX_OPERATORS && self.condition().len() <= MAX_EXPRESSION
    }

    /// Adds the condition, the names, and the values to a request.
    fn complete(self, mut request: Value) -> Value {
        request["ConditionExpression"] = self.condition().into();
        request["ExpressionAttributeNames"] = self.names.into();
        // The server does not accept an empty object.
        if !self.values.is_empty() {
            request["ExpressionAttributeValues"] = self.values.into();
        }
        request
    }
}

/// Creates a document from an item with its keys at the start.
pub(super) fn document(item: Data, keys: &[String]) -> Document {
    Document {
        id: Data::Object(key_fields(&item, keys)),
        value: item,
        version: None,
    }
}

pub(super) fn key_fields(item: &Data, keys: &[String]) -> Fields {
    let fields = keys
        .iter()
        .filter_map(|name| Some((name.clone(), item.get(name)?.clone())));
    fields.collect()
}

/// Returns a text that is equal for two keys of the same item.
pub(super) fn identity(key: &Fields) -> String {
    let values = key.iter().map(|(_, value)| match value {
        Data::Number(number) => significant(number).unwrap_or_else(|_| number.clone()),
        value => value.to_text(),
    });
    values.collect::<Vec<_>>().join(" ")
}

fn subject(key: &Fields) -> String {
    format!("the item {}", Data::Object(key.clone()).to_text())
}

/// Refuses an index, because the server changes its items together with the table.
pub(super) fn check_place(place: &Place) -> Result<(), Error> {
    match place.kind {
        PlaceKind::Table => Ok(()),
        _ => Err(Error::NotPossible(format!(
            "Open the table {} to change its items.",
            place.root()
        ))),
    }
}

/// Creates the request for each change. A replacement without a difference has no request.
///
/// `keys` contains the names of the key attributes. The list is empty if they are unknown.
pub(super) fn drafts(
    place: &Place,
    keys: &[String],
    changes: &[DocumentChange],
) -> Result<Vec<Option<Draft>>, Error> {
    check_place(place)?;
    let drafts = changes.iter().map(|change| match change {
        DocumentChange::Insert(item) => insert(place, keys, item).map(Some),
        DocumentChange::Replace { before, after } => replace(place, before, after),
        DocumentChange::Delete(document) => delete(place, document).map(Some),
    });
    drafts.collect()
}

fn insert(place: &Place, keys: &[String], item: &Data) -> Result<Draft, Error> {
    let content = write_item(item)?;
    if let Some(missing) = keys.iter().find(|key| !content.contains_key(*key)) {
        return Err(Error::NotPossible(format!(
            "The new item needs the key attribute {missing}."
        )));
    }
    let key = key_fields(item, keys);
    let mut expression = Expression::default();
    let placeholder = expression.name(keys.first().map_or("", String::as_str));
    expression
        .conditions
        .push(format!("attribute_not_exists({placeholder})"));
    let table = place.name();
    let request = expression.complete(json!({"TableName": table, "Item": content}));
    Ok(Draft::new(
        json!({ "Put": request }),
        &key,
        format!(
            "INSERT INTO {} VALUE {}",
            partiql::source(place),
            partiql::literal(item)
        ),
        0,
    ))
}

fn replace(place: &Place, before: &Document, after: &Data) -> Result<Option<Draft>, Error> {
    let key = key_of(before)?;
    let (old, new) = (write_item(&before.value)?, write_item(after)?);
    let old_key = write_item(&before.id)?;
    if old_key
        .iter()
        .any(|(name, value)| new.get(name) != Some(value))
    {
        return Err(Error::NotPossible(format!(
            "The key of {} cannot change. Delete the item, and add a new one.",
            subject(key)
        )));
    }
    let mut expression = Expression::exists(key);
    let (mut settings, mut removals) = (Vec::new(), Vec::new());
    let mut actions = Vec::new();
    for (name, value) in after.fields().into_iter().flatten() {
        if old.get(name) == new.get(name) {
            continue;
        }
        let placeholder = expression.name(name);
        let seen = before.value.get(name).zip(old.get(name));
        expression.expect(&placeholder, name, seen);
        let content = expression.value(new.get(name).cloned().unwrap_or_default());
        settings.push(format!("{placeholder} = {content}"));
        let (name, value) = (partiql::name(name), partiql::literal(value));
        actions.push(format!("SET {name} = {value}"));
    }
    for (name, _) in before.fields() {
        if new.contains_key(name) {
            continue;
        }
        let placeholder = expression.name(name);
        let seen = before.value.get(name).zip(old.get(name));
        expression.expect(&placeholder, name, seen);
        removals.push(placeholder);
        actions.push(format!("REMOVE {}", partiql::name(name)));
    }
    if actions.is_empty() {
        return Ok(None);
    }
    let parts = [("SET", settings), ("REMOVE", removals)];
    let parts = parts.into_iter().filter(|(_, parts)| !parts.is_empty());
    let parts = parts.map(|(action, parts)| format!("{action} {}", parts.join(", ")));
    let update = parts.collect::<Vec<_>>().join(" ");
    if !expression.is_small() || update.len() > MAX_EXPRESSION {
        return Err(Error::NotPossible(format!(
            "One request cannot change so many attributes of {}. Change fewer attributes at once.",
            subject(key)
        )));
    }
    let command = format!(
        "UPDATE {} {} WHERE {}",
        partiql::source(place),
        actions.join(" "),
        expression.statement.join(" AND ")
    );
    let request = expression.complete(json!({
        "TableName": place.name(),
        "Key": old_key,
        "UpdateExpression": update,
    }));
    // The server counts the complete item.
    let length = |item: Map<String, Value>| Value::Object(item).to_string().len();
    let size = length(old).max(length(new));
    Ok(Some(Draft::new(
        json!({ "Update": request }),
        key,
        command,
        size,
    )))
}

fn delete(place: &Place, document: &Document) -> Result<Draft, Error> {
    let key = key_of(document)?;
    let content = write_item(&document.value)?;
    let wire_key = write_item(&document.id)?;
    let mut expression = Expression::exists(key);
    let fields = document.fields().iter();
    for (name, value) in fields.filter(|(name, _)| !wire_key.contains_key(name)) {
        let placeholder = expression.name(name);
        let seen = content.get(name).map(|content| (value, content));
        expression.expect(&placeholder, name, seen);
    }
    let source = partiql::source(place);
    if !expression.is_small() {
        let conditions = key
            .iter()
            .map(|(name, value)| partiql::condition(name, Some(value)));
        return Err(Error::NotPossible(format!(
            "{} has so many attributes that Yorozu cannot compare all of them with the version \
             that you saw. To delete the item without the comparison, run DELETE FROM {source} \
             WHERE {} in a console.",
            subject(key).replacen('t', "T", 1),
            conditions.collect::<Vec<_>>().join(" AND ")
        )));
    }
    let command = format!(
        "DELETE FROM {source} WHERE {}",
        expression.statement.join(" AND ")
    );
    let request = expression.complete(json!({"TableName": place.name(), "Key": wire_key}));
    Ok(Draft::new(json!({ "Delete": request }), key, command, 0))
}

fn key_of(document: &Document) -> Result<&Fields, Error> {
    let key = document.id.fields().filter(|key| !key.is_empty());
    key.ok_or_else(|| {
        Error::NotPossible(
            "The key of the item is unknown. Read the items again before you change them."
                .to_owned(),
        )
    })
}

impl Draft {
    /// Returns whether the change adds an item.
    pub fn is_insert(&self) -> bool {
        self.request.get("Put").is_some()
    }

    fn new(request: Value, key: &Fields, command: String, item_size: usize) -> Self {
        Self {
            subject: subject(key),
            size: request.to_string().len() + item_size,
            identity: identity(key),
            request,
            command,
        }
    }
}

/// Distributes the changes among the requests. Each request has the positions of its changes.
///
/// The order stays the same. A request cannot contain two changes of the same item.
pub(super) fn batches(drafts: &[Option<Draft>]) -> Vec<Vec<usize>> {
    let mut batches: Vec<Vec<usize>> = Vec::new();
    let mut size = 0;
    let mut known = std::collections::HashSet::new();
    for (index, draft) in drafts.iter().enumerate() {
        let Some(draft) = draft else {
            continue;
        };
        let fits = batches.last().is_some_and(|batch| {
            batch.len() < MAX_CHANGES
                && size + draft.size <= MAX_SIZE
                && (draft.identity.is_empty() || !known.contains(draft.identity.as_str()))
        });
        if !fits {
            batches.push(Vec::new());
            known.clear();
            size = 0;
        }
        if let Some(batch) = batches.last_mut() {
            batch.push(index);
        }
        known.insert(draft.identity.as_str());
        size += draft.size;
    }
    batches
}

/// Describes the changes as statements.
pub(super) fn plan(drafts: &[Option<Draft>]) -> ChangePlan {
    let commands: Vec<String> = drafts
        .iter()
        .flatten()
        .map(|draft| draft.command.clone())
        .collect();
    let has_parameter = |command: &String| partiql::has_parameter(command);
    let is_long = |command: &String| command.chars().count() > MAX_STATEMENT;
    let notes = [
        (commands.iter().any(has_parameter), PARAMETERS),
        (commands.iter().any(is_long), LONG_STATEMENT),
    ];
    let notes = notes.into_iter().filter(|(applies, _)| *applies);
    ChangePlan {
        notes: notes.map(|(_, note)| note.to_owned()).collect(),
        is_atomic: batches(drafts).len() <= 1,
        commands,
    }
}

/// Creates the changes that restore the previous content, in the order to apply them.
pub(super) fn undo(
    drafts: &[Option<Draft>],
    changes: &[DocumentChange],
    keys: &[String],
) -> Vec<DocumentChange> {
    let changes = changes.iter().zip(drafts).rev();
    let changes = changes.filter(|(_, draft)| draft.is_some());
    changes
        .map(|(change, _)| match change {
            DocumentChange::Insert(item) => DocumentChange::Delete(document(item.clone(), keys)),
            DocumentChange::Replace { before, after } => DocumentChange::Replace {
                before: Document {
                    value: after.clone(),
                    ..before.clone()
                },
                after: before.value.clone(),
            },
            DocumentChange::Delete(document) => DocumentChange::Insert(document.value.clone()),
        })
        .collect()
}

#[cfg(test)]
mod tests;
