//! The nodes and the relationships in the values of a result.

use std::collections::{HashMap, HashSet};

use yorozu_core::{Data, Node, Relationship, field};

/// The properties that name a node. The first one that a node has is its caption.
const NAME_PROPERTIES: [&str; 3] = ["name", "title", "id"];
/// The largest number of characters of a caption.
const CAPTION_LENGTH: usize = 60;
/// The caption of a node that a relationship mentions, but the result does not contain.
pub const UNKNOWN: &str = "Not in the result";

/// A node of the picture.
#[derive(Clone, Debug, PartialEq)]
pub struct GraphNode {
    pub node: Node,
    /// Whether the result contains the node, and not only a relationship to the node.
    pub is_known: bool,
}

/// A relationship between two nodes. The numbers are the positions of the nodes.
#[derive(Clone, Debug, PartialEq)]
pub struct GraphLink {
    pub relationship: Relationship,
    pub start: usize,
    pub end: usize,
}

/// The nodes and the relationships of a result. Each identifier occurs only once.
#[derive(Clone, Debug, Default)]
pub struct Graph {
    nodes: Vec<GraphNode>,
    links: Vec<GraphLink>,
    positions: HashMap<String, usize>,
    known_links: HashSet<String>,
    /// The first label of each node. The order never changes, so a label keeps its color.
    labels: Vec<String>,
}

impl GraphNode {
    /// Returns the text for the picture.
    pub fn caption(&self) -> String {
        if !self.is_known {
            return UNKNOWN.to_owned();
        }
        let property = NAME_PROPERTIES
            .iter()
            .find_map(|name| text(field(&self.node.properties, name)?));
        property
            .or_else(|| self.node.labels.first().cloned())
            .unwrap_or_else(|| "Node".to_owned())
    }

    /// Returns the label that selects the color.
    pub fn label(&self) -> Option<&str> {
        self.node.labels.first().map(String::as_str)
    }
}

/// Returns a short value as text. A value with parts names nothing.
fn text(value: &Data) -> Option<String> {
    let text = match value {
        Data::Text(text) => text.trim().to_owned(),
        Data::Number(_) | Data::Typed(_) => value.to_text(),
        _ => return None,
    };
    let is_long = text.chars().count() > CAPTION_LENGTH;
    let mut short: String = text.chars().take(CAPTION_LENGTH).collect();
    if is_long {
        short.push('…');
    }
    (!short.is_empty()).then_some(short)
}

impl Graph {
    /// Collects the nodes and the relationships of values.
    pub fn new<'a>(values: impl IntoIterator<Item = &'a Data>) -> Self {
        let mut graph = Self::default();
        graph.add(values);
        graph
    }

    /// Adds the nodes and the relationships that the graph does not have yet. Known nodes
    /// keep their positions.
    pub fn add<'a>(&mut self, values: impl IntoIterator<Item = &'a Data>) {
        let mut relationships = Vec::new();
        for value in values {
            self.visit(value, &mut relationships);
        }
        // A relationship can come before its nodes.
        for relationship in relationships {
            if !self.known_links.insert(relationship.id.clone()) {
                continue;
            }
            let start = self.position_of(&relationship.start);
            let end = self.position_of(&relationship.end);
            self.links.push(GraphLink {
                relationship: relationship.clone(),
                start,
                end,
            });
        }
    }

    fn visit<'a>(&mut self, value: &'a Data, relationships: &mut Vec<&'a Relationship>) {
        match value {
            Data::Node(node) => self.add_node(node),
            Data::Relationship(relationship) => relationships.push(relationship),
            Data::Array(parts) | Data::Path(parts) => {
                for part in parts {
                    self.visit(part, relationships);
                }
            }
            Data::Object(fields) => {
                for (_, value) in fields {
                    self.visit(value, relationships);
                }
            }
            _ => {}
        }
    }

    fn add_node(&mut self, node: &Node) {
        let position = self.position_of(&node.id);
        let known = &mut self.nodes[position];
        if known.is_known {
            return;
        }
        *known = GraphNode {
            node: node.clone(),
            is_known: true,
        };
        if let Some(label) = node.labels.first()
            && !self.labels.contains(label)
        {
            self.labels.push(label.clone());
        }
    }

    /// Returns the position of a node, and adds an unknown node if necessary.
    fn position_of(&mut self, id: &str) -> usize {
        if let Some(position) = self.positions.get(id) {
            return *position;
        }
        let position = self.nodes.len();
        self.positions.insert(id.to_owned(), position);
        self.nodes.push(GraphNode {
            node: Node {
                id: id.to_owned(),
                labels: Vec::new(),
                properties: Vec::new(),
            },
            is_known: false,
        });
        position
    }

    pub fn nodes(&self) -> &[GraphNode] {
        &self.nodes
    }

    pub fn links(&self) -> &[GraphLink] {
        &self.links
    }

    /// Returns the labels for the legend, with the number of their nodes.
    pub fn labels(&self) -> impl Iterator<Item = (&str, usize)> {
        self.labels.iter().map(|label| {
            let nodes = self.nodes.iter();
            let count = nodes.filter(|node| node.label() == Some(label)).count();
            (label.as_str(), count)
        })
    }

    /// Returns the number of a label, which selects its color.
    pub fn label_number(&self, label: &str) -> Option<usize> {
        self.labels.iter().position(|known| known == label)
    }

    /// Returns the nodes at the other ends of the relationships of a node.
    pub fn neighbors(&self, node: usize) -> impl Iterator<Item = usize> {
        self.links
            .iter()
            .filter_map(move |link| match (link.start == node, link.end == node) {
                (true, false) => Some(link.end),
                (false, true) => Some(link.start),
                _ => None,
            })
    }
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;

    pub fn node(id: &str, label: &str, properties: &[(&str, Data)]) -> Data {
        let properties = properties.iter();
        Data::Node(Box::new(Node {
            id: id.to_owned(),
            labels: vec![label.to_owned()],
            properties: properties
                .map(|(name, value)| ((*name).to_owned(), value.clone()))
                .collect(),
        }))
    }

    pub fn link(id: &str, start: &str, end: &str) -> Data {
        Data::Relationship(Box::new(Relationship {
            id: id.to_owned(),
            kind: "KNOWS".to_owned(),
            start: start.to_owned(),
            end: end.to_owned(),
            properties: Vec::new(),
        }))
    }

    #[test]
    fn an_identifier_occurs_once() {
        let values = [
            Data::Path(vec![
                node("a", "A", &[]),
                link("1", "a", "b"),
                node("b", "B", &[]),
            ]),
            Data::Array(vec![
                node("b", "B", &[]),
                link("1", "a", "b"),
                link("2", "b", "a"),
            ]),
        ];
        let graph = Graph::new(&values);
        assert_eq!((graph.nodes().len(), graph.links().len()), (2, 2));
        assert_eq!(graph.labels().collect::<Vec<_>>(), [("A", 1), ("B", 1)]);
        assert_eq!(graph.neighbors(0).collect::<Vec<_>>(), [1, 1]);
    }

    #[test]
    fn a_relationship_without_its_nodes_has_unknown_ends() {
        let mut graph = Graph::new(&[link("1", "a", "b")]);
        assert_eq!(graph.nodes()[1].caption(), UNKNOWN);
        assert_eq!(graph.labels().count(), 0);
        // A later result tells more about the node.
        graph.add(&[node("b", "B", &[("name", Data::text("Bea"))])]);
        assert_eq!(graph.nodes().len(), 2);
        assert_eq!(graph.nodes()[1].caption(), "Bea");
        assert_eq!(graph.label_number("B"), Some(0));
    }

    #[test]
    fn the_first_name_is_the_caption() {
        let caption = |properties: &[(&str, Data)]| {
            let graph = Graph::new(&[node("a", "Person", properties)]);
            graph.nodes()[0].caption()
        };
        let (title, id) = (("title", Data::text("T")), ("id", Data::integer(7)));
        assert_eq!(caption(&[id.clone(), title.clone()]), "T");
        assert_eq!(caption(&[("name", Data::text(" ")), title]), "T");
        assert_eq!(caption(&[id]), "7");
        assert_eq!(caption(&[("name", Data::Array(Vec::new()))]), "Person");
        let long = caption(&[("name", Data::text("x".repeat(100)))]);
        assert_eq!(long.chars().count(), CAPTION_LENGTH + 1);
    }

    #[test]
    fn a_node_can_be_inside_a_document() {
        let inside = Data::Object(vec![("a".to_owned(), node("a", "A", &[]))]);
        assert_eq!(Graph::new(&[inside]).nodes().len(), 1);
        assert!(
            Graph::new(&[Data::Array(vec![Data::Null])])
                .nodes()
                .is_empty()
        );
    }
}
