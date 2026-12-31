//! Writes the statements of changes, and the changes that restore the previous content.

use serde_json::Map;

use super::{
    Document, DocumentChange, Place,
    message::Statement,
    value::{cypher_number_type, literal, write},
    words::quote,
};
use crate::{Data, Error, Fields, Node, Relationship, data::field};

/// The explanation for a new relationship without nodes.
const NO_NODES: &str = "A new relationship needs the identifiers of its two nodes. Create it in a \
                        console, for example with MATCH (a:A {id: 1}), (b:B {id: 2}) CREATE \
                        (a)-[:TYPE]->(b).";
/// The explanation for a new relationship with an unknown node.
const MISSING_NODES: &str = "A node of the new relationship does not exist. Read the nodes again.";
/// The explanation for a relationship that moves.
const FIXED: &str = "Neo4j cannot change the type or the nodes of a relationship. Delete the \
                     relationship, and create another one.";

/// Writes the Cypher statements for changes, as the review shows them. A change without a
/// difference has no statement.
///
/// # Errors
///
/// Returns an error if a change is not possible, or if Neo4j has no form for a value.
pub fn write_changes(place: &Place, changes: &[DocumentChange]) -> Result<Vec<String>, Error> {
    let drafts = drafts(place, changes)?;
    let texts = drafts.iter().flatten().map(|draft| draft.change.text());
    texts.collect()
}

/// Prepares the changes. A change without a difference has no draft.
pub(super) fn drafts(
    place: &Place,
    changes: &[DocumentChange],
) -> Result<Vec<Option<Draft>>, Error> {
    let drafts = changes.iter().map(|change| match change {
        DocumentChange::Insert(value) => insert(place, value).map(Some),
        DocumentChange::Replace { before, after } => replace(before, after),
        DocumentChange::Delete(document) => delete(document).map(Some),
    });
    drafts.collect()
}

/// The statements for one change.
#[derive(Debug)]
pub(super) struct Draft {
    /// Performs the change. It returns one row if the content is still the one that the
    /// user saw.
    pub change: Command,
    /// The existing part of the graph.
    pub target: Option<Existing>,
    /// Why the server returned no row.
    pub on_missing: Error,
}

/// A node or a relationship that the user saw.
#[derive(Debug)]
pub(super) struct Existing {
    pub id: String,
    /// Returns one row if the content is still the one that the user saw.
    pub check: Command,
    /// Whether the change deletes a node.
    pub is_deleted_node: bool,
}

/// A statement with its values.
#[derive(Clone, Debug)]
pub(super) struct Command {
    /// A value follows each text except the last one.
    parts: Vec<String>,
    values: Vec<Data>,
}

impl Draft {
    /// Creates a draft for a new part of the graph.
    fn new(is_node: bool, change: Command) -> Self {
        Self {
            change,
            target: None,
            on_missing: Error::Conflict(
                match is_node {
                    true => "the node",
                    false => "the relationship",
                }
                .to_owned(),
            ),
        }
    }

    /// Creates a draft for a change of an existing part. `check` selects the part with
    /// its old values, and `end` changes it.
    fn existing(id: &str, is_deletion: bool, is_node: bool, check: Command, end: &Command) -> Self {
        let mut change = check.clone();
        change.extend(end);
        let mut check = check;
        check.push(" RETURN 1 AS found");
        Self {
            target: Some(Existing {
                id: id.to_owned(),
                check,
                is_deleted_node: is_deletion && is_node,
            }),
            ..Self::new(is_node, change)
        }
    }
}

impl Command {
    fn new(text: impl Into<String>) -> Self {
        Self {
            parts: vec![text.into()],
            values: Vec::new(),
        }
    }

    /// Selects a node or a relationship by its identifier.
    fn select(id: &str, variable: &str) -> Self {
        let mut command = Self::new(match variable {
            "n" => "MATCH (n) WHERE elementId(n) = ",
            _ => "MATCH ()-[r]->() WHERE elementId(r) = ",
        });
        command.push_value(Data::text(id));
        command
    }

    /// Adds the text and the values of another command.
    fn extend(&mut self, other: &Self) {
        let mut parts = other.parts.iter();
        if let Some(first) = parts.next() {
            self.push(first);
        }
        self.parts.extend(parts.cloned());
        self.values.extend(other.values.iter().cloned());
    }

    fn push(&mut self, text: &str) {
        if let Some(last) = self.parts.last_mut() {
            last.push_str(text);
        }
    }

    fn push_value(&mut self, value: Data) {
        self.values.push(value);
        self.parts.push(String::new());
    }

    /// Returns the statement for the server. The values are parameters.
    pub fn statement(&self) -> Result<Statement, Error> {
        let mut parameters = Map::new();
        let text = self.write(|index, value| {
            let name = format!("p{index}");
            let text = format!("${name}");
            parameters.insert(name, write(value)?);
            Ok(text)
        })?;
        Ok(Statement {
            parameters,
            ..Statement::write(text)
        })
    }

    /// Returns the statement with all its values, for the user.
    fn text(&self) -> Result<String, Error> {
        self.write(|_, value| literal(value))
    }

    fn write(
        &self,
        mut value: impl FnMut(usize, &Data) -> Result<String, Error>,
    ) -> Result<String, Error> {
        let mut text = String::new();
        for (index, part) in self.parts.iter().enumerate() {
            text.push_str(part);
            if let Some(next) = self.values.get(index) {
                text.push_str(&value(index, next)?);
            }
        }
        Ok(text)
    }

    /// Adds a condition for an old value.
    fn expect(&mut self, variable: &str, name: &str, value: Option<&Data>) {
        let property = format!("{variable}.{}", quote(name));
        self.push(" AND ");
        match value {
            None => self.push(&format!("{property} IS NULL")),
            // The number is different from itself.
            Some(Data::Number(number)) if number == "NaN" => {
                self.push(&format!("{property} <> {property}"));
            }
            // An old version of the format has no text for some values.
            Some(value) if write(value).is_err() => {
                self.push(&format!("{property} IS NOT NULL"));
            }
            Some(value) => {
                self.push(&format!("{property} = "));
                self.push_value(value.clone());
                if let Some(kind) = cypher_number_type(value) {
                    self.push(&format!(" AND {property} IS :: {kind}"));
                }
            }
        }
    }
}

/// Returns the identifier of a node or a relationship.
pub(super) fn id(value: &Data) -> Option<&str> {
    match value {
        Data::Node(node) => Some(&node.id),
        Data::Relationship(relationship) => Some(&relationship.id),
        _ => None,
    }
}

/// Returns the properties. A property with the value null does not exist.
fn properties(value: &Data) -> Result<Fields, Error> {
    let fields = value.fields().ok_or_else(|| {
        Error::NotPossible("The content needs names and values between braces.".to_owned())
    })?;
    let fields = fields.iter().filter(|(_, value)| *value != Data::Null);
    Ok(fields.cloned().collect())
}

fn labels(value: &Data) -> &[String] {
    match value {
        Data::Node(node) => &node.labels,
        _ => &[],
    }
}

fn insert(place: &Place, value: &Data) -> Result<Draft, Error> {
    let fields = properties(value)?;
    let is_node_place = place.kind == super::PlaceKind::Label;
    let names = match value {
        Data::Relationship(relationship) => {
            if relationship.start.is_empty() || relationship.end.is_empty() {
                return Err(Error::NotPossible(NO_NODES.to_owned()));
            }
            let mut draft = Command::new("MATCH (a), (b) WHERE elementId(a) = ");
            draft.push_value(Data::text(&relationship.start));
            draft.push(" AND elementId(b) = ");
            draft.push_value(Data::text(&relationship.end));
            let kind = match relationship.kind.as_str() {
                "" => place.name(),
                kind => kind,
            };
            draft.push(&format!(" CREATE (a)-[r:{} ", quote(kind)));
            draft.push_value(Data::Object(fields));
            draft.push("]->(b) RETURN r");
            return Ok(Draft {
                on_missing: Error::NotPossible(MISSING_NODES.to_owned()),
                ..Draft::new(false, draft)
            });
        }
        Data::Node(node) => node.labels.as_slice(),
        _ if is_node_place => std::slice::from_ref(place.path.last().ok_or(Error::Closed)?),
        _ => return Err(Error::NotPossible(NO_NODES.to_owned())),
    };
    let names: String = names
        .iter()
        .map(|name| format!(":{}", quote(name)))
        .collect();
    let mut draft = Command::new(format!("CREATE (n{names} "));
    draft.push_value(Data::Object(fields));
    draft.push(") RETURN n");
    Ok(Draft::new(true, draft))
}

/// Returns the identifier in the result of the server.
fn known_id(document: &Document) -> Result<&str, Error> {
    let id = id(&document.value).or(document.id.as_text());
    id.ok_or_else(|| Error::NotPossible("The document has no identifier of Neo4j.".to_owned()))
}

fn delete(document: &Document) -> Result<Draft, Error> {
    let id = known_id(document)?;
    let is_node = !matches!(document.value, Data::Relationship(_));
    let variable = if is_node { "n" } else { "r" };
    let fields = properties(&document.value)?;
    let mut draft = Command::select(id, variable);
    for (name, value) in &fields {
        draft.expect(variable, name, Some(value));
    }
    draft.push(&format!(" AND size(keys({variable})) = {}", fields.len()));
    // The undo creates the node with the labels that the user saw.
    if let Data::Node(node) = &document.value {
        for label in &node.labels {
            draft.push(&format!(" AND n:{}", quote(label)));
        }
        draft.push(&format!(" AND size(labels(n)) = {}", node.labels.len()));
    }
    let end = Command::new(format!(" DELETE {variable} RETURN 1 AS done"));
    Ok(Draft::existing(id, true, is_node, draft, &end))
}

/// The names in the first list that are missing in the second one.
fn missing<'a>(names: &'a [String], others: &'a [String]) -> impl Iterator<Item = &'a String> {
    names.iter().filter(|name| !others.contains(name))
}

fn replace(before: &Document, after: &Data) -> Result<Option<Draft>, Error> {
    let old_id = known_id(before)?;
    match (&before.value, after) {
        (_, Data::Object(_)) => {}
        (Data::Node(_), Data::Node(node)) => {
            if !node.id.is_empty() && node.id != old_id {
                return Err(Error::NotPossible(
                    "Neo4j chooses the identifier of a node, so nobody can change it.".to_owned(),
                ));
            }
        }
        (Data::Relationship(old), Data::Relationship(new))
            if (&old.kind, &old.start, &old.end) == (&new.kind, &new.start, &new.end) => {}
        _ => return Err(Error::NotPossible(FIXED.to_owned())),
    }
    let is_node = matches!(before.value, Data::Node(_));
    let variable = if is_node { "n" } else { "r" };
    let (old, new) = (properties(&before.value)?, properties(after)?);
    let old_labels = labels(&before.value);
    let new_labels = match after {
        Data::Object(_) => old_labels,
        after => labels(after),
    };
    let changed: Vec<&str> = names(&old, &new)
        .filter(|name| field(&old, name) != field(&new, name))
        .collect();
    let added: Vec<&String> = missing(new_labels, old_labels).collect();
    let removed: Vec<&String> = missing(old_labels, new_labels).collect();
    if changed.is_empty() && added.is_empty() && removed.is_empty() {
        return Ok(None);
    }

    let mut draft = Command::select(old_id, variable);
    for name in &changed {
        draft.expect(variable, name, field(&old, name));
    }
    for label in &removed {
        draft.push(&format!(" AND {variable}:{}", quote(label)));
    }
    for label in &added {
        draft.push(&format!(" AND NOT {variable}:{}", quote(label)));
    }
    let check = draft;
    let mut draft = Command::new("");
    let mut separator = " SET ";
    for name in &changed {
        if let Some(value) = field(&new, name) {
            draft.push(&format!("{separator}{variable}.{} = ", quote(name)));
            draft.push_value(value.clone());
            separator = ", ";
        }
    }
    for label in added {
        draft.push(&format!("{separator}{variable}:{}", quote(label)));
        separator = ", ";
    }
    separator = " REMOVE ";
    for name in changed.iter().filter(|name| field(&new, name).is_none()) {
        draft.push(&format!("{separator}{variable}.{}", quote(name)));
        separator = ", ";
    }
    for label in removed {
        draft.push(&format!("{separator}{variable}:{}", quote(label)));
        separator = ", ";
    }
    draft.push(&format!(" RETURN {variable}"));
    Ok(Some(Draft::existing(old_id, false, is_node, check, &draft)))
}

/// Returns the names of both lists once.
fn names<'a>(old: &'a Fields, new: &'a Fields) -> impl Iterator<Item = &'a str> {
    let added = new.iter().filter(|(name, _)| field(old, name).is_none());
    old.iter().chain(added).map(|(name, _)| name.as_str())
}

/// Returns the changes that restore the previous content. `results` contains the content
/// after each change, or nothing for a deletion and for a change without a difference.
///
/// The list is empty if a restored node would need its old identifier.
pub(super) fn undo(changes: &[DocumentChange], results: &[Option<Data>]) -> Vec<DocumentChange> {
    let deleted: Vec<&str> = changes
        .iter()
        .filter_map(|change| match change {
            DocumentChange::Delete(document) => id(&document.value),
            _ => None,
        })
        .collect();
    let mut undo = Vec::new();
    for (change, result) in changes.iter().zip(results).rev() {
        let change = match (change, result) {
            (DocumentChange::Insert(_), Some(now)) => DocumentChange::Delete(document(now.clone())),
            (DocumentChange::Replace { before, after }, Some(now)) => DocumentChange::Replace {
                before: document(now.clone()),
                after: restored(&before.value, after, now),
            },
            (DocumentChange::Delete(document), _) => {
                DocumentChange::Insert(without_id(document.value.clone()))
            }
            _ => continue,
        };
        let needs_old = |id: &str| deleted.contains(&id);
        let is_broken = match &change {
            DocumentChange::Insert(Data::Relationship(value)) => {
                needs_old(&value.start) || needs_old(&value.end)
            }
            DocumentChange::Insert(_) => false,
            DocumentChange::Replace { before, .. } | DocumentChange::Delete(before) => {
                id(&before.value).is_some_and(needs_old)
            }
        };
        if is_broken {
            return Vec::new();
        }
        undo.push(change);
    }
    undo
}

/// Creates the document of a node or a relationship.
pub(super) fn document(value: Data) -> Document {
    Document {
        id: id(&value).map_or(Data::Null, Data::text),
        value,
        version: None,
    }
}

/// Returns the current content with the old values of the changed parts.
fn restored(before: &Data, after: &Data, now: &Data) -> Data {
    let (Some(old), Some(new)) = (before.fields(), after.fields()) else {
        return before.clone();
    };
    let is_null = |value: Option<&Data>| value.is_none_or(|value| *value == Data::Null);
    let is_changed = |name: &str| {
        let (old, new) = (field(old, name), field(new, name));
        old != new && !(is_null(old) && is_null(new))
    };
    let current = now.fields().into_iter().flatten();
    let current = current.filter(|(name, _)| !is_changed(name));
    let old = old.iter().filter(|(name, _)| is_changed(name));
    let mut fields: Fields = current.chain(old).cloned().collect();
    fields.sort_by(|a, b| a.0.cmp(&b.0));
    match now {
        Data::Node(node) => {
            let (old, new) = match after {
                Data::Object(_) => (labels(before), labels(before)),
                after => (labels(before), labels(after)),
            };
            let kept = node
                .labels
                .iter()
                .filter(|label| old.contains(label) || !new.contains(label));
            let lost = missing(old, new).filter(|label| !node.labels.contains(label));
            Data::Node(Box::new(Node {
                id: node.id.clone(),
                labels: kept.chain(lost).cloned().collect(),
                properties: fields,
            }))
        }
        Data::Relationship(relationship) => Data::Relationship(Box::new(Relationship {
            properties: fields,
            ..(**relationship).clone()
        })),
        _ => before.clone(),
    }
}

fn without_id(mut value: Data) -> Data {
    match &mut value {
        Data::Node(node) => node.id.clear(),
        Data::Relationship(relationship) => relationship.id.clear(),
        _ => {}
    }
    value
}

#[cfg(test)]
mod tests;
