//! A Neo4j server with the purchases of the shop.

#[path = "graph/changes.rs"]
mod changes;
#[path = "graph/content.rs"]
mod content;
#[path = "graph/query.rs"]
mod query;
#[path = "graph/structure.rs"]
mod structure;

use std::collections::BTreeSet;

use yorozu_core::{
    Backend, ChangePlan, ChangeReport, Console, Control, Data, Document, DocumentChange,
    DocumentPage, DocumentQuery, Documents, Error, Fields, Mark, Node, Permit, Place, PlaceEntry,
    PlaceKind, Relationship, ServerError, ServerInfo, Structure, SyntaxProblem, field,
    store::neo4j::write_changes,
};

use super::{
    Request, Sample,
    condition::{self, Missing},
    cypher::{self, Comparison},
};
pub use query::{Outcome, execute};

pub const DATABASE: &str = "neo4j";
const SYSTEM_DATABASE: &str = "system";
const VERSION: &str = "2026.11.0";
/// The variables of the conditions for nodes and for relationships.
const NODE: &str = "n";
const RELATIONSHIP: &str = "r";

/// The nodes and the relationships of the database.
#[derive(Clone)]
pub struct Graph {
    nodes: Vec<Node>,
    relationships: Vec<Relationship>,
    /// The number for the identifier of the next node or relationship.
    next: usize,
}

impl Graph {
    pub fn labels(&self) -> BTreeSet<&str> {
        let labels = self.nodes.iter().flat_map(|node| &node.labels);
        labels.map(String::as_str).collect()
    }

    pub fn types(&self) -> BTreeSet<&str> {
        let types = self.relationships.iter();
        types.map(|step| step.kind.as_str()).collect()
    }

    fn entries(&self) -> Vec<PlaceEntry> {
        let entry = |kind, name: &str| {
            let place = Place::new(kind, [DATABASE, name]);
            PlaceEntry {
                count: Some(self.read(&place).count() as u64),
                place,
                is_system: false,
            }
        };
        let labels = self.labels().into_iter();
        let labels = labels.map(|name| entry(PlaceKind::Label, name));
        let types = self.types().into_iter();
        let types = types.map(|name| entry(PlaceKind::RelationshipType, name));
        labels.chain(types).collect()
    }

    /// Returns the nodes of a label, or the relationships of a type.
    fn read(&self, place: &Place) -> impl Iterator<Item = Document> {
        let is_node = place.kind == PlaceKind::Label;
        let nodes = self.nodes.iter().filter(move |_| is_node);
        let nodes = nodes
            .filter(|node| node.labels.iter().any(|label| label == place.name()))
            .map(node_document);
        let steps = self.relationships.iter().filter(move |_| !is_node);
        let steps = steps
            .filter(|step| step.kind == place.name())
            .map(step_document);
        nodes.chain(steps)
    }

    /// Returns the properties of a node or of a relationship.
    fn properties_mut(&mut self, id: &str) -> Option<&mut Fields> {
        let node = self.nodes.iter_mut().find(|node| node.id == id);
        node.map(|node| &mut node.properties).or_else(|| {
            let mut steps = self.relationships.iter_mut();
            let step = steps.find(|step| step.id == id);
            step.map(|step| &mut step.properties)
        })
    }

    /// Replaces the content of a node or of a relationship.
    fn put(&mut self, id: &str, value: &Data) {
        match value {
            Data::Node(new) => {
                let mut nodes = self.nodes.iter_mut();
                nodes
                    .find(|node| node.id == id)
                    .into_iter()
                    .for_each(|node| node.clone_from(new));
            }
            Data::Relationship(new) => {
                let mut steps = self.relationships.iter_mut();
                steps
                    .find(|step| step.id == id)
                    .into_iter()
                    .for_each(|step| step.clone_from(new));
            }
            _ => {}
        }
    }

    /// Removes a node with its relationships, or a relationship.
    fn remove(&mut self, id: &str) {
        self.nodes.retain(|node| node.id != id);
        self.relationships
            .retain(|step| ![&step.id, &step.start, &step.end].contains(&&id.to_owned()));
    }
}

/// Sorts properties by name, as the app shows them. A property with the value null does not
/// exist.
fn ordered(mut properties: Fields) -> Fields {
    properties.retain(|(_, value)| *value != Data::Null);
    properties.sort_by(|(left, _), (right, _)| left.cmp(right));
    properties
}

fn node_document(node: &Node) -> Document {
    Document {
        id: Data::text(&node.id),
        value: Data::Node(Box::new(node.clone())),
        version: None,
    }
}

fn step_document(step: &Relationship) -> Document {
    Document {
        id: Data::text(&step.id),
        value: Data::Relationship(Box::new(step.clone())),
        version: None,
    }
}

/// Returns the variable in the conditions of a place.
fn variable(place: &Place) -> &'static str {
    match place.kind {
        PlaceKind::RelationshipType => RELATIONSHIP,
        _ => NODE,
    }
}

/// Returns whether a node or a relationship fits. A missing property fits no condition.
fn fits(id: &str, properties: &Fields, comparison: &Comparison) -> bool {
    let value = match &comparison.property {
        None => Some(Data::text(id)),
        Some(name) => field(properties, name).cloned(),
    };
    value.is_some_and(|value| comparison.operator.accepts(&value, &comparison.value))
}

fn undefined(variable: &str) -> Error {
    Error::Server(ServerError {
        code: "Neo.ClientError.Statement.SyntaxError".to_owned(),
        message: format!("Variable `{variable}` not defined"),
        ..ServerError::default()
    })
}

/// Reads the condition for a place.
fn read_condition(place: &Place, filter: &str) -> Result<Option<Comparison>, Error> {
    let comparison = cypher::comparison(filter).map_err(Error::Syntax)?;
    match comparison {
        Some(comparison) if comparison.variable != variable(place) => {
            Err(undefined(&comparison.variable))
        }
        comparison => Ok(comparison),
    }
}

impl Sample<Graph> {
    pub fn new() -> Self {
        Self::with(content::create())
    }

    /// Changes a property of a node or of a relationship like another user.
    pub fn change(&self, id: &str, name: &str, value: Data) {
        let mut data = self.data();
        let properties = data.properties_mut(id);
        let properties = properties.unwrap_or_else(|| panic!("nothing has the identifier {id}"));
        match properties.iter_mut().find(|(property, _)| property == name) {
            Some((_, current)) => *current = value,
            None => properties.push((name.to_owned(), value)),
        }
        *properties = ordered(std::mem::take(properties));
    }

    /// Deletes a node with its relationships, or a relationship, like another user.
    pub fn delete(&self, id: &str) {
        self.data().remove(id);
    }

    /// Returns a property that the server stores now.
    pub fn property(&self, id: &str, name: &str) -> Option<Data> {
        let mut data = self.data();
        let properties = data.properties_mut(id)?;
        field(properties, name).cloned()
    }
}

impl Backend for Sample<Graph> {
    fn info(&self) -> ServerInfo {
        ServerInfo {
            product: "Neo4j".to_owned(),
            version: VERSION.to_owned(),
            database: Some(DATABASE.to_owned()),
        }
    }

    fn places(&self, parent: Option<&Place>, control: &Control) -> Result<Vec<PlaceEntry>, Error> {
        self.request(Request::Places, control, |data| {
            Ok(match parent {
                Some(parent) if parent.name() == DATABASE => data.entries(),
                Some(_) => Vec::new(),
                None => [DATABASE, SYSTEM_DATABASE]
                    .map(|name| PlaceEntry {
                        place: Place::new(PlaceKind::Database, [name]),
                        count: None,
                        is_system: name == SYSTEM_DATABASE,
                    })
                    .to_vec(),
            })
        })
    }

    fn structure(&self, place: &Place, control: &Control) -> Result<Structure, Error> {
        self.request(Request::Structure, control, |data| {
            Ok(structure::describe(data, place))
        })
    }

    fn documents(&self) -> Option<&dyn Documents> {
        Some(self)
    }

    fn console(&self) -> &dyn Console {
        self
    }
}

impl Documents for Sample<Graph> {
    fn example(&self, place: &Place) -> String {
        match place.name() {
            "Product" => "n.price > 20",
            "Customer" => "n.city = \"Kyoto\"",
            "BOUGHT" => "r.quantity >= 2",
            "VIEWED" => "r.times > 3",
            _ => match variable(place) {
                RELATIONSHIP => "r.name = \"value\"",
                _ => "n.name = \"Home\"",
            },
        }
        .to_owned()
    }

    fn check(&self, filter: &str) -> Result<(), SyntaxProblem> {
        let Some(comparison) = cypher::comparison(filter)? else {
            return Ok(());
        };
        if [NODE, RELATIONSHIP].contains(&comparison.variable.as_str()) {
            return Ok(());
        }
        Err(condition::problem(
            "Start with n. for a node or with r. for a relationship",
            &comparison.variable,
            filter,
        ))
    }

    fn page(
        &self,
        place: &Place,
        query: &DocumentQuery,
        after: Option<&Mark>,
        control: &Control,
    ) -> Result<DocumentPage, Error> {
        let comparison = read_condition(place, &query.filter)?;
        self.request(Request::Read, control, |data| {
            let documents = data.read(place).filter(|document| {
                let comparison = comparison.as_ref();
                comparison.is_none_or(|comparison| document_fits(document, comparison))
            });
            condition::page(documents, query, Missing::Last, after)
        })
    }

    fn count(&self, place: &Place, filter: &str, control: &Control) -> Result<u64, Error> {
        let comparison = read_condition(place, filter)?;
        self.request(Request::Count, control, |data| {
            let documents = data.read(place).filter(|document| {
                let comparison = comparison.as_ref();
                comparison.is_none_or(|comparison| document_fits(document, comparison))
            });
            Ok(documents.count() as u64)
        })
    }

    fn plan(&self, place: &Place, changes: &[DocumentChange]) -> Result<ChangePlan, Error> {
        Ok(ChangePlan {
            commands: write_changes(place, changes)?,
            notes: Vec::new(),
            is_atomic: true,
        })
    }

    fn apply(
        &self,
        place: &Place,
        changes: &[DocumentChange],
        _: Permit,
        control: &Control,
    ) -> Result<ChangeReport<DocumentChange>, Error> {
        // The real app also checks all changes before the first one.
        write_changes(place, changes)?;
        self.request(Request::Apply, control, |data| {
            changes::apply(data, place, changes)
        })
    }
}

fn document_fits(document: &Document, comparison: &Comparison) -> bool {
    match &document.value {
        Data::Node(node) => fits(&node.id, &node.properties, comparison),
        Data::Relationship(step) => fits(&step.id, &step.properties, comparison),
        _ => false,
    }
}
