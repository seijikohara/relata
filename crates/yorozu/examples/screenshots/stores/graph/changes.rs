//! Changes nodes and relationships like the real server. The statements for the review come
//! from `yorozu_core`.

use yorozu_core::{
    ChangeReport, Data, Document, DocumentChange, Error, Fields, Node, Place, Relationship, field,
};

use super::{Graph, content, node_document, ordered, step_document};

/// Performs all changes or none.
pub fn apply(
    graph: &mut Graph,
    place: &Place,
    changes: &[DocumentChange],
) -> Result<ChangeReport<DocumentChange>, Error> {
    let mut draft = graph.clone();
    let mut undo = Vec::new();
    for change in changes {
        undo.extend(apply_one(&mut draft, place, change)?);
    }
    undo.reverse();
    // A restored node gets another identifier, so no change can find it by the old one.
    let deleted = changes.iter().filter_map(|change| match change {
        DocumentChange::Delete(document) => document.id.as_text(),
        _ => None,
    });
    let deleted: Vec<&str> = deleted.collect();
    let is_deleted = |id: &str| deleted.contains(&id);
    let is_lost = undo.iter().any(|change| match change {
        DocumentChange::Insert(Data::Relationship(step)) => {
            is_deleted(&step.start) || is_deleted(&step.end)
        }
        DocumentChange::Insert(_) => false,
        DocumentChange::Replace { before, .. } | DocumentChange::Delete(before) => {
            before.id.as_text().is_some_and(is_deleted)
        }
    });
    if is_lost {
        undo.clear();
    }
    *graph = draft;
    Ok(ChangeReport {
        applied: changes.len(),
        failure: None,
        refused: None,
        undo,
    })
}

/// Performs a change, and returns the opposite change. A change without a difference has none.
fn apply_one(
    graph: &mut Graph,
    place: &Place,
    change: &DocumentChange,
) -> Result<Option<DocumentChange>, Error> {
    match change {
        DocumentChange::Insert(value) => {
            let document = insert(graph, place, value)?;
            Ok(Some(DocumentChange::Delete(document)))
        }
        DocumentChange::Replace { before, after } => replace(graph, before, after),
        DocumentChange::Delete(document) => delete(graph, document).map(Some),
    }
}

fn insert(graph: &mut Graph, place: &Place, value: &Data) -> Result<Document, Error> {
    graph.next += 1;
    let properties = ordered(value.fields().cloned().unwrap_or_default());
    if let Data::Relationship(step) = value {
        for id in [&step.start, &step.end] {
            if !graph.nodes.iter().any(|node| node.id == *id) {
                return Err(Error::NotPossible(
                    "A node of the new relationship does not exist. Read the nodes again."
                        .to_owned(),
                ));
            }
        }
        let kind = match step.kind.as_str() {
            "" => place.name(),
            kind => kind,
        };
        let step = Relationship {
            id: content::step_id(graph.next),
            kind: kind.to_owned(),
            properties,
            ..(**step).clone()
        };
        graph.relationships.push(step.clone());
        return Ok(step_document(&step));
    }
    let node = Node {
        id: content::node_id(graph.next),
        labels: match value {
            Data::Node(node) => node.labels.clone(),
            _ => vec![place.name().to_owned()],
        },
        properties,
    };
    graph.nodes.push(node.clone());
    Ok(node_document(&node))
}

fn delete(graph: &mut Graph, document: &Document) -> Result<DocumentChange, Error> {
    let id = document.id.as_text().unwrap_or_default();
    let steps = graph.relationships.iter();
    let count = steps
        .filter(|step| step.start == id || step.end == id)
        .count();
    if count > 0 {
        let relationships = match count {
            1 => "1 relationship. Delete it".to_owned(),
            count => format!("{count} relationships. Delete them"),
        };
        return Err(Error::NotPossible(format!(
            "The node has {relationships} first, or run DETACH DELETE in a console."
        )));
    }
    let mut value = document.value.clone();
    if current(graph, id).map(comparable) != Some(comparable(value.clone())) {
        return Err(conflict(document));
    }
    graph.remove(id);
    match &mut value {
        Data::Node(node) => node.id.clear(),
        Data::Relationship(step) => step.id.clear(),
        _ => {}
    }
    Ok(DocumentChange::Insert(value))
}

fn replace(
    graph: &mut Graph,
    before: &Document,
    after: &Data,
) -> Result<Option<DocumentChange>, Error> {
    let id = before.id.as_text().unwrap_or_default();
    let fields = |value: &Data| ordered(value.fields().cloned().unwrap_or_default());
    let (old, new) = (fields(&before.value), fields(after));
    let names = old.iter().chain(&new).map(|(name, _)| name.clone());
    let names: Vec<String> = names
        .filter(|name| field(&old, name) != field(&new, name))
        .collect();
    let old_labels = labels(&before.value);
    let new_labels = match after {
        // A document without labels keeps the old ones.
        Data::Object(_) => old_labels,
        after => labels(after),
    };
    let (added, removed) = (
        missing(new_labels, old_labels),
        missing(old_labels, new_labels),
    );
    if names.is_empty() && added.is_empty() && removed.is_empty() {
        return Ok(None);
    }

    let now = current(graph, id).ok_or_else(|| conflict(before))?;
    let present = fields(&now);
    let is_same = names
        .iter()
        .all(|name| field(&present, name) == field(&old, name))
        && removed.iter().all(|label| labels(&now).contains(label))
        && !added.iter().any(|label| labels(&now).contains(label));
    if !is_same {
        return Err(conflict(before));
    }
    let changed = with(&now, &names, &new, &added, &removed);
    let restored = with(&changed, &names, &old, &removed, &added);
    graph.put(id, &changed);
    Ok(Some(DocumentChange::Replace {
        before: Document {
            value: changed,
            ..before.clone()
        },
        after: restored,
    }))
}

/// Returns the content with the values of some properties, and with other labels.
fn with(
    value: &Data,
    names: &[String],
    source: &Fields,
    added: &[String],
    removed: &[String],
) -> Data {
    let mut value = value.clone();
    let properties = match &mut value {
        Data::Node(node) => {
            node.labels.retain(|label| !removed.contains(label));
            node.labels.extend_from_slice(added);
            &mut node.properties
        }
        Data::Relationship(step) => &mut step.properties,
        _ => return value,
    };
    properties.retain(|(name, _)| !names.contains(name));
    let new = source.iter().filter(|(name, _)| names.contains(name));
    properties.extend(new.cloned());
    *properties = ordered(std::mem::take(properties));
    value
}

fn labels(value: &Data) -> &[String] {
    match value {
        Data::Node(node) => &node.labels,
        _ => &[],
    }
}

/// Returns the labels of the first list that the second one does not have.
fn missing(first: &[String], second: &[String]) -> Vec<String> {
    let labels = first.iter().filter(|label| !second.contains(label));
    labels.cloned().collect()
}

/// Returns the content of a node or of a relationship.
fn current(graph: &Graph, id: &str) -> Option<Data> {
    let node = graph.nodes.iter().find(|node| node.id == id);
    let step = graph.relationships.iter().find(|step| step.id == id);
    let document = node.map(node_document).or(step.map(step_document))?;
    Some(document.value)
}

/// Returns the content in a form for a comparison. The order of the labels and of the
/// properties has no meaning.
fn comparable(mut value: Data) -> Data {
    match &mut value {
        Data::Node(node) => {
            node.labels.sort_unstable();
            node.properties = ordered(std::mem::take(&mut node.properties));
        }
        Data::Relationship(step) => step.properties = ordered(std::mem::take(&mut step.properties)),
        _ => {}
    }
    value
}

fn conflict(document: &Document) -> Error {
    let kind = match &document.value {
        Data::Relationship(_) => "the relationship",
        _ => "the node",
    };
    Error::Conflict(kind.to_owned())
}
