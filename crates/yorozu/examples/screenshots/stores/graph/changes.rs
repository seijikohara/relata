//! Changes nodes and relationships, and writes the Cypher text for the review.

use yorozu_core::{ChangeReport, Data, Document, DocumentChange, Error, Fields, Place, field};

use super::{Graph, NODE, RELATIONSHIP, content, node_document, step_document};

/// Writes the statement of a change, or `None` if the change has no effect.
pub fn text(place: &Place, change: &DocumentChange) -> Result<Option<String>, Error> {
    match change {
        DocumentChange::Insert(value) => {
            check_values(value)?;
            insert(place, value).map(Some)
        }
        DocumentChange::Delete(document) => {
            let (pattern, variable) = pattern(place, &document.value);
            let properties = document.value.fields().map_or("{}".to_owned(), map);
            Ok(Some(format!(
                "MATCH {pattern} WHERE elementId({variable}) = {} AND properties({variable}) = \
                 {properties} DELETE {variable}",
                document.id.to_text()
            )))
        }
        DocumentChange::Replace { before, after } => {
            check_values(after)?;
            check_shape(&before.value, after)?;
            Ok(update(place, before, after))
        }
    }
}

fn not_possible(text: &str) -> Error {
    Error::NotPossible(text.to_owned())
}

/// Writes a name in backticks, because a name can contain any character.
fn quote(name: &str) -> String {
    format!("`{}`", name.replace('`', "``"))
}

fn map(fields: &Fields) -> String {
    let fields = fields.iter();
    let fields = fields.map(|(name, value)| format!("{}: {}", quote(name), value.to_text()));
    format!("{{{}}}", fields.collect::<Vec<_>>().join(", "))
}

/// Returns the pattern of a place, and its variable.
fn pattern(place: &Place, value: &Data) -> (String, &'static str) {
    let name = quote(place.name());
    match value {
        Data::Relationship(_) => (format!("()-[{RELATIONSHIP}:{name}]->()"), RELATIONSHIP),
        _ => (format!("({NODE}:{name})"), NODE),
    }
}

fn insert(place: &Place, value: &Data) -> Result<String, Error> {
    // A pattern without properties has no braces.
    let properties = |fields: &Fields| match fields.is_empty() {
        true => String::new(),
        false => format!(" {}", map(fields)),
    };
    match value {
        Data::Node(node) => {
            let labels: String = node
                .labels
                .iter()
                .map(|label| format!(":{}", quote(label)))
                .collect();
            let properties = properties(&node.properties);
            Ok(format!("CREATE ({NODE}{labels}{properties})"))
        }
        Data::Relationship(step) => {
            let find = |variable: &str, id: &str| {
                let id = Data::text(id).to_text();
                format!("MATCH ({variable}) WHERE elementId({variable}) = {id}")
            };
            Ok(format!(
                "{} {} CREATE (a)-[{RELATIONSHIP}:{}{}]->(b)",
                find("a", &step.start),
                find("b", &step.end),
                quote(place.name()),
                properties(&step.properties)
            ))
        }
        _ => Err(not_possible(
            "The graph stores only nodes and relationships.",
        )),
    }
}

/// A property of Neo4j contains no other properties.
fn check_values(value: &Data) -> Result<(), Error> {
    let mut values = value.fields().into_iter().flatten();
    if values.any(|(_, value)| matches!(value, Data::Object(_))) {
        return Err(not_possible(
            "Neo4j cannot store an object in a property. Use one property for each value.",
        ));
    }
    Ok(())
}

fn check_shape(before: &Data, after: &Data) -> Result<(), Error> {
    match (before, after) {
        (Data::Node(before), Data::Node(after)) if before.id == after.id => Ok(()),
        (Data::Relationship(before), Data::Relationship(after)) => {
            let shape = |step: &yorozu_core::Relationship| {
                (
                    step.id.clone(),
                    step.kind.clone(),
                    step.start.clone(),
                    step.end.clone(),
                )
            };
            if shape(before) == shape(after) {
                return Ok(());
            }
            Err(not_possible(
                "The type and the nodes of a relationship cannot change. Add a new relationship, \
                 and delete the old one.",
            ))
        }
        _ => Err(not_possible("The identifier cannot change.")),
    }
}

/// Returns the names of the properties that differ.
fn changed(before: &Fields, after: &Fields) -> Vec<String> {
    let new = after.iter();
    let new = new.filter(|(name, value)| field(before, name) != Some(value));
    let removed = before
        .iter()
        .filter(|(name, _)| field(after, name).is_none());
    new.chain(removed).map(|(name, _)| name.clone()).collect()
}

fn labels(value: &Data) -> &[String] {
    match value {
        Data::Node(node) => &node.labels,
        _ => &[],
    }
}

/// Returns the labels of the first value that the second one does not have.
fn missing_labels<'a>(first: &'a Data, second: &'a Data) -> impl Iterator<Item = &'a String> {
    let second = labels(second);
    labels(first).iter().filter(|label| !second.contains(label))
}

fn update(place: &Place, before: &Document, after: &Data) -> Option<String> {
    let (pattern, variable) = pattern(place, after);
    let (old, new) = (before.value.fields()?, after.fields()?);
    let mut conditions = vec![format!("elementId({variable}) = {}", before.id.to_text())];
    let (mut set, mut remove) = (Vec::new(), Vec::new());
    for name in changed(old, new) {
        let property = format!("{variable}.{}", quote(&name));
        conditions.push(match field(old, &name) {
            Some(value) => format!("{property} = {}", value.to_text()),
            None => format!("{property} IS NULL"),
        });
        match field(new, &name) {
            Some(value) => set.push(format!("{property} = {}", value.to_text())),
            None => remove.push(property),
        }
    }
    let label = |label: &String| format!("{variable}:{}", quote(label));
    set.extend(missing_labels(after, &before.value).map(label));
    remove.extend(missing_labels(&before.value, after).map(label));
    if set.is_empty() && remove.is_empty() {
        return None;
    }
    let mut text = format!("MATCH {pattern} WHERE {}", conditions.join(" AND "));
    for (keyword, parts) in [("SET", set), ("REMOVE", remove)] {
        if !parts.is_empty() {
            text += &format!(" {keyword} {}", parts.join(", "));
        }
    }
    Some(text)
}

/// Performs all changes or none.
pub fn apply(
    graph: &mut Graph,
    changes: &[DocumentChange],
) -> Result<ChangeReport<DocumentChange>, Error> {
    let mut draft = graph.clone();
    let undo = changes.iter().map(|change| apply_one(&mut draft, change));
    let mut undo = undo.collect::<Result<Vec<_>, _>>()?;
    undo.reverse();
    // A node gets a new identifier, so a relationship cannot find the restored node.
    let deleted = changes.iter().filter_map(|change| match change {
        DocumentChange::Delete(document) => document.id.as_text(),
        _ => None,
    });
    let deleted: Vec<&str> = deleted.collect();
    let is_lost = undo.iter().any(|change| match change {
        DocumentChange::Insert(Data::Relationship(step)) => {
            deleted.contains(&step.start.as_str()) || deleted.contains(&step.end.as_str())
        }
        _ => false,
    });
    if is_lost {
        undo.clear();
    }
    *graph = draft;
    Ok(ChangeReport {
        applied: changes.len(),
        failure: None,
        undo,
    })
}

/// Performs a change, and returns the opposite change.
fn apply_one(graph: &mut Graph, change: &DocumentChange) -> Result<DocumentChange, Error> {
    match change {
        DocumentChange::Insert(value) => {
            graph.next += 1;
            let document = match value.clone() {
                Data::Node(mut node) => {
                    node.id = content::node_id(graph.next);
                    graph.nodes.push(*node.clone());
                    node_document(&node)
                }
                Data::Relationship(mut step) => {
                    for id in [&step.start, &step.end] {
                        if !graph.nodes.iter().any(|node| node.id == *id) {
                            return Err(Error::Conflict(format!("the node {id}")));
                        }
                    }
                    step.id = content::step_id(graph.next);
                    graph.relationships.push(*step.clone());
                    step_document(&step)
                }
                _ => {
                    return Err(not_possible(
                        "The graph stores only nodes and relationships.",
                    ));
                }
            };
            Ok(DocumentChange::Delete(document))
        }
        DocumentChange::Replace { before, after } => replace(graph, before, after),
        DocumentChange::Delete(document) => {
            let id = document.id.as_text().unwrap_or_default();
            if current(graph, id).as_ref() != Some(&document.value) {
                return Err(conflict(document));
            }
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
            graph.remove(id);
            let mut value = document.value.clone();
            match &mut value {
                Data::Node(node) => node.id.clear(),
                Data::Relationship(step) => step.id.clear(),
                _ => {}
            }
            Ok(DocumentChange::Insert(value))
        }
    }
}

/// Returns the content of a node or of a relationship.
fn current(graph: &Graph, id: &str) -> Option<Data> {
    let node = graph.nodes.iter().find(|node| node.id == id);
    let step = graph.relationships.iter().find(|step| step.id == id);
    let document = node.map(node_document).or(step.map(step_document))?;
    Some(document.value)
}

fn conflict(document: &Document) -> Error {
    let kind = match &document.value {
        Data::Relationship(_) => "relationship",
        _ => "node",
    };
    let id = document.id.as_text().unwrap_or_default();
    Error::Conflict(format!("the {kind} {id}"))
}

fn replace(graph: &mut Graph, before: &Document, after: &Data) -> Result<DocumentChange, Error> {
    let id = before.id.as_text().unwrap_or_default();
    let (Some(old), Some(new)) = (before.value.fields(), after.fields()) else {
        return Err(conflict(before));
    };
    let names = changed(old, new);
    let Some(value) = current(graph, id) else {
        return Err(conflict(before));
    };
    let is_same = value.fields().is_some_and(|fields| {
        let mut names = names.iter();
        names.all(|name| field(fields, name) == field(old, name))
    });
    if !is_same {
        return Err(conflict(before));
    }
    if let Some(properties) = graph.properties_mut(id) {
        // The order of the properties has no meaning, so the result has the one of the user.
        let mut result: Fields = new.clone();
        result.retain(|(name, _)| names.contains(name) || field(properties, name).is_some());
        for (name, value) in std::mem::take(properties) {
            match result.iter_mut().find(|(known, _)| *known == name) {
                Some(entry) if !names.contains(&name) => entry.1 = value,
                Some(_) => {}
                None if names.contains(&name) => {}
                None => result.push((name, value)),
            }
        }
        *properties = result;
    }
    if let Some(node) = graph.nodes.iter_mut().find(|node| node.id == id) {
        node.labels = labels(after).to_vec();
    }
    Ok(DocumentChange::Replace {
        before: Document {
            value: after.clone(),
            ..before.clone()
        },
        after: before.value.clone(),
    })
}
