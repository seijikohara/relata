//! Finds the paths of a Cypher statement.

use yorozu_core::{Data, Error, Fields, Node, Relationship, field};

use super::{
    super::{
        condition::compare,
        cypher::{
            Action, Comparison, Item, ItemValue, NodePattern, Pattern, Statement, StepPattern,
        },
    },
    Graph, content, fits, node_document, ordered, step_document, undefined,
};

/// The result of a statement.
#[derive(Debug)]
pub enum Outcome {
    Rows {
        columns: Vec<String>,
        rows: Vec<Vec<Data>>,
    },
    Message(String),
}

/// A node or a relationship with the name of its variable.
#[derive(Clone, Copy)]
enum Part<'a> {
    Node(&'a Node),
    Step(&'a Relationship),
}

/// A path that fits, in the order of the pattern.
#[derive(Clone, Default)]
struct Found<'a> {
    parts: Vec<(Option<&'a str>, Part<'a>)>,
}

/// Performs a statement.
pub fn execute(graph: &mut Graph, statement: &Statement) -> Result<Outcome, Error> {
    match statement {
        Statement::Create(node) => {
            graph.next += 1;
            let node = Node {
                id: content::node_id(graph.next),
                labels: node.label.iter().cloned().collect(),
                properties: ordered(node.properties.clone()),
            };
            let message = summary(&[
                ("Created", &[(1, "node", "nodes")]),
                ("Set", &[(node.properties.len(), "property", "properties")]),
                ("Added", &[(node.labels.len(), "label", "labels")]),
            ]);
            graph.nodes.push(node);
            Ok(Outcome::Message(message))
        }
        Statement::Match {
            pattern,
            conditions,
            action,
        } => {
            let search = Search {
                graph,
                pattern,
                conditions,
            };
            search.check(action)?;
            let paths = search.run();
            match action {
                Action::Return { items, limit } => {
                    let mut rows = rows(items, pattern.variable.as_deref(), &paths);
                    rows.truncate(limit.unwrap_or(usize::MAX));
                    Ok(Outcome::Rows {
                        columns: items.iter().map(|item| item.name.clone()).collect(),
                        rows,
                    })
                }
                Action::Delete {
                    variable,
                    is_detached,
                } => {
                    let parts = paths.iter().filter_map(|path| path.get(variable));
                    let ids = parts.map(|part| part.id().to_owned());
                    let mut ids: Vec<String> = ids.collect();
                    ids.sort_unstable();
                    ids.dedup();
                    delete(graph, &ids, *is_detached)
                }
            }
        }
    }
}

fn delete(graph: &mut Graph, ids: &[String], is_detached: bool) -> Result<Outcome, Error> {
    let is_bound = |step: &Relationship| ids.contains(&step.start) || ids.contains(&step.end);
    if !is_detached && graph.relationships.iter().any(is_bound) {
        return Err(Error::Server(yorozu_core::ServerError {
            code: "Neo.ClientError.Schema.ConstraintValidationFailed".to_owned(),
            message: "Cannot delete a node, because it still has relationships. Delete the \
                      relationships first, or use DETACH DELETE."
                .to_owned(),
            ..yorozu_core::ServerError::default()
        }));
    }
    let before = (graph.nodes.len(), graph.relationships.len());
    ids.iter().for_each(|id| graph.remove(id));
    let nodes = before.0 - graph.nodes.len();
    let steps = before.1 - graph.relationships.len();
    let counts = [
        (nodes, "node", "nodes"),
        (steps, "relationship", "relationships"),
    ];
    Ok(Outcome::Message(summary(&[("Deleted", &counts)])))
}

/// A number with its noun for one and for more.
type Count = (usize, &'static str, &'static str);

/// Describes what a statement changed, as the app does.
fn summary(groups: &[(&str, &[Count])]) -> String {
    let sentences = groups.iter().filter_map(|(verb, counts)| {
        let counts = counts.iter().filter(|(count, ..)| *count > 0);
        let counts = counts.map(|(count, one, many)| match count {
            1 => format!("1 {one}"),
            count => format!("{count} {many}"),
        });
        let counts: Vec<String> = counts.collect();
        (!counts.is_empty()).then(|| format!("{verb} {}.", counts.join(" and ")))
    });
    let sentences: Vec<String> = sentences.collect();
    if sentences.is_empty() {
        return "The statement changed nothing.".to_owned();
    }
    sentences.join(" ")
}

impl<'a> Part<'a> {
    fn id(self) -> &'a str {
        match self {
            Self::Node(node) => &node.id,
            Self::Step(step) => &step.id,
        }
    }

    fn properties(self) -> &'a Fields {
        match self {
            Self::Node(node) => &node.properties,
            Self::Step(step) => &step.properties,
        }
    }

    fn data(self) -> Data {
        match self {
            Self::Node(node) => node_document(node).value,
            Self::Step(step) => step_document(step).value,
        }
    }
}

impl<'a> Found<'a> {
    fn get(&self, variable: &str) -> Option<Part<'a>> {
        let mut parts = self.parts.iter();
        parts.find_map(|(name, part)| (*name == Some(variable)).then_some(*part))
    }

    fn with(&self, variable: Option<&'a String>, part: Part<'a>) -> Self {
        let mut path = self.clone();
        path.parts.push((variable.map(String::as_str), part));
        path
    }
}

struct Search<'a> {
    graph: &'a Graph,
    pattern: &'a Pattern,
    conditions: &'a [Comparison],
}

impl<'a> Search<'a> {
    /// Checks that the pattern contains all variables of the statement.
    fn check(&self, action: &Action) -> Result<(), Error> {
        let pattern = self.pattern;
        let steps = pattern.steps.iter();
        let steps = steps.flat_map(|(step, node)| [&step.variable, &node.variable]);
        let known: Vec<&String> = [&pattern.variable, &pattern.start.variable]
            .into_iter()
            .chain(steps)
            .flatten()
            .collect();
        let used: Vec<&String> = match action {
            Action::Delete { variable, .. } => vec![variable],
            Action::Return { items, .. } => {
                let items = items.iter().filter_map(|item| match &item.value {
                    ItemValue::Variable(name) | ItemValue::Property(name, _) => Some(name),
                    ItemValue::Count(name) => name.as_ref(),
                });
                items.collect()
            }
        };
        let conditions = self.conditions.iter().map(|condition| &condition.variable);
        let mut used = conditions.chain(used);
        match used.find(|name| !known.contains(name)) {
            Some(name) => Err(undefined(name)),
            None => Ok(()),
        }
    }

    fn run(&self) -> Vec<Found<'a>> {
        let mut paths = Vec::new();
        for node in &self.graph.nodes {
            if self.fits_node(&self.pattern.start, node) {
                let variable = self.pattern.start.variable.as_ref();
                let path = Found::default().with(variable, Part::Node(node));
                self.extend(&path, node, &self.pattern.steps, &mut paths);
            }
        }
        paths
    }

    /// Follows the relationships of the last node.
    fn extend(
        &self,
        path: &Found<'a>,
        last: &'a Node,
        steps: &'a [(StepPattern, NodePattern)],
        paths: &mut Vec<Found<'a>>,
    ) {
        let Some(((pattern, node_pattern), rest)) = steps.split_first() else {
            paths.push(path.clone());
            return;
        };
        for step in &self.graph.relationships {
            let (is_start, is_end) = (step.start == last.id, step.end == last.id);
            let next = match pattern.is_forward {
                Some(true) | None if is_start => &step.end,
                Some(false) | None if is_end => &step.start,
                _ => continue,
            };
            let is_kind = pattern.kind.as_ref().is_none_or(|kind| *kind == step.kind);
            // A path contains each relationship only once.
            let is_new = !path.parts.iter().any(|(_, part)| part.id() == step.id);
            if !is_kind || !is_new || !self.fits(pattern.variable.as_ref(), Part::Step(step)) {
                continue;
            }
            let node = self.graph.nodes.iter().find(|node| node.id == *next);
            let Some(node) = node.filter(|node| self.fits_node(node_pattern, node)) else {
                continue;
            };
            let path = path
                .with(pattern.variable.as_ref(), Part::Step(step))
                .with(node_pattern.variable.as_ref(), Part::Node(node));
            self.extend(&path, node, rest, paths);
        }
    }

    fn fits_node(&self, pattern: &NodePattern, node: &'a Node) -> bool {
        let label = pattern.label.as_ref();
        let mut properties = pattern.properties.iter();
        label.is_none_or(|label| node.labels.contains(label))
            && properties.all(|(name, value)| {
                let current = field(&node.properties, name);
                current.is_some_and(|current| compare(current, value).is_eq())
            })
            && self.fits(pattern.variable.as_ref(), Part::Node(node))
    }

    /// Checks the conditions for a variable.
    fn fits(&self, variable: Option<&String>, part: Part<'a>) -> bool {
        let conditions = self.conditions.iter();
        conditions
            .filter(|condition| Some(&condition.variable) == variable)
            .all(|condition| fits(part.id(), part.properties(), condition))
    }
}

/// Creates the rows of the result. A column with a number groups the other columns.
fn rows(items: &[Item], path_name: Option<&str>, paths: &[Found<'_>]) -> Vec<Vec<Data>> {
    let is_count = |item: &Item| matches!(item.value, ItemValue::Count(_));
    let row = |path: &Found<'_>| -> Vec<Data> {
        let cells = items.iter().map(|item| match &item.value {
            ItemValue::Variable(name) if Some(name.as_str()) == path_name => {
                Data::Path(path.parts.iter().map(|(_, part)| part.data()).collect())
            }
            ItemValue::Variable(name) => path.get(name).map_or(Data::Null, Part::data),
            ItemValue::Property(name, property) => path
                .get(name)
                .and_then(|part| field(part.properties(), property))
                .cloned()
                .unwrap_or(Data::Null),
            ItemValue::Count(_) => Data::Null,
        });
        cells.collect()
    };
    let rows = paths.iter().map(row);
    if !items.iter().any(is_count) {
        return rows.collect();
    }
    let mut groups: Vec<(Vec<Data>, usize)> = Vec::new();
    for row in rows {
        match groups.iter_mut().find(|(group, _)| *group == row) {
            Some((_, count)) => *count += 1,
            None => groups.push((row, 1)),
        }
    }
    // Without another column, the result has one row even if no path fits.
    if groups.is_empty() && items.iter().all(is_count) {
        groups.push((vec![Data::Null; items.len()], 0));
    }
    let groups = groups.into_iter().map(|(mut row, count)| {
        for (cell, _) in row.iter_mut().zip(items).filter(|(_, item)| is_count(item)) {
            *cell = Data::integer(count as i64);
        }
        row
    });
    groups.collect()
}
