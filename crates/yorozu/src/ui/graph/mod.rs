//! A picture of nodes and relationships that the user can move and extend.
//!
//! GPUI Kit has no component for such a picture.

mod colors;
mod elements;
mod expansion;
mod geometry;
mod layout;
mod model;
mod movement;
mod panel;
mod render;

use gpui_kit::{
    App, AppContext as _, Bounds, Context, Entity, EventEmitter, FocusHandle, Focusable, Pixels,
    Point, SharedString, Task, point, px,
};
use yorozu_core::{Control, Data, Error};

pub use self::{elements::elements, expansion::Source, model::Graph};
use self::{
    expansion::{Found, RELATIONSHIP_LIMIT},
    layout::{Shape, Spot, arrange},
    movement::Drag,
};
use super::data_tree::DataTree;
use crate::format;

/// The largest number of nodes in the picture. More nodes need too much time, and nobody
/// can tell them apart.
const NODE_LIMIT: usize = 500;
/// The largest number of relationships in the picture. More lines make each frame slow.
const LINK_LIMIT: usize = 2_000;

/// What the owner of the picture has to know.
#[derive(Clone, Copy, Debug)]
pub enum GraphEvent {
    /// The graph has more nodes or relationships.
    Added,
}

/// The selected part of the picture, with its position in the graph.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Selection {
    Node(usize),
    Link(usize),
}

/// The search for the relationships of a node.
struct Expansion {
    node: usize,
    control: Control,
    /// Without the task, the answer of the database changes nothing.
    _task: Task<()>,
}

/// What the last expansion did.
#[derive(Clone, Debug)]
struct Outcome {
    text: SharedString,
    is_problem: bool,
}

pub struct GraphView {
    graph: Graph,
    /// The database for more relationships.
    source: Option<Source>,
    /// The positions of the first nodes. The picture has no other nodes.
    spots: Vec<Spot>,
    /// The relationships of the picture, with the bend of their lines.
    links: Vec<(usize, f32)>,
    /// The labels of the legend, with the number of their nodes.
    labels: Vec<(SharedString, usize)>,
    selection: Option<Selection>,
    /// The values of the selected part.
    tree: Option<Entity<DataTree>>,
    zoom: f32,
    /// The position of the center of the picture, relative to the center of the area.
    offset: Point<Pixels>,
    /// The area on the screen. The first frame tells the size.
    area: Option<Bounds<Pixels>>,
    /// Whether the next frame shows the complete picture.
    needs_fit: bool,
    drag: Option<Drag>,
    arranging: Option<Task<()>>,
    expansion: Option<Expansion>,
    outcome: Option<Outcome>,
    focus: FocusHandle,
}

impl EventEmitter<GraphEvent> for GraphView {}

impl Focusable for GraphView {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl GraphView {
    /// Creates a picture. `source` is the database for more relationships of a node.
    pub fn new(graph: Graph, source: Option<Source>, cx: &mut Context<Self>) -> Self {
        let mut view = Self {
            graph,
            source,
            spots: Vec::new(),
            links: Vec::new(),
            labels: Vec::new(),
            selection: None,
            tree: None,
            zoom: 1.,
            offset: point(px(0.), px(0.)),
            area: None,
            needs_fit: true,
            drag: None,
            arranging: None,
            expansion: None,
            outcome: None,
            focus: cx.focus_handle().tab_stop(true),
        };
        view.arrange(cx);
        view
    }

    /// Returns the nodes and the relationships, with the ones outside the picture.
    pub fn graph(&self) -> &Graph {
        &self.graph
    }

    pub fn selection(&self) -> Option<Selection> {
        self.selection
    }

    /// Returns the values of the selected part.
    pub fn tree(&self) -> Option<&Entity<DataTree>> {
        self.tree.as_ref()
    }

    /// Returns the text about the last expansion.
    pub fn outcome(&self) -> Option<&SharedString> {
        self.outcome.as_ref().map(|outcome| &outcome.text)
    }

    /// Calculates the positions of the new nodes in another thread.
    fn arrange(&mut self, cx: &mut Context<Self>) {
        let count = self.graph.nodes().len().min(NODE_LIMIT);
        let ends: Vec<(usize, (usize, usize))> = self
            .graph
            .links()
            .iter()
            .enumerate()
            .filter(|(_, link)| link.start < count && link.end < count)
            .map(|(index, link)| (index, (link.start, link.end)))
            .take(LINK_LIMIT)
            .collect();
        let mut spots: Vec<Option<Spot>> = self.spots.iter().copied().map(Some).collect();
        spots.resize(count, None);
        let shape = Shape {
            spots,
            links: ends.iter().map(|(_, ends)| *ends).collect(),
        };
        let bends = geometry::bends(&shape.links);
        let links = ends.iter().map(|(index, _)| *index).zip(bends).collect();
        let labels = self.graph.labels();
        let labels = labels
            .map(|(label, count)| (SharedString::from(label.to_owned()), count))
            .collect();
        // The user can move a node during the calculation.
        let known = self.spots.len();
        let arranging = cx.background_spawn(async move { arrange(&shape) });
        self.arranging = Some(cx.spawn(async move |this, cx| {
            let spots = arranging.await;
            let _ = this.update(cx, |this, cx| {
                this.spots.extend(spots.into_iter().skip(known));
                this.links = links;
                this.labels = labels;
                this.arranging = None;
                cx.notify();
            });
        }));
    }

    /// Describes the size of the graph, such as `3 nodes, 2 relationships`.
    pub fn size(&self) -> String {
        let (nodes, links) = (self.graph.nodes().len(), self.graph.links().len());
        let links = format::count(links, "relationship");
        format!("{}, {links}", format::count(nodes, "node"))
    }

    /// Describes the size of the graph, and the part of it in the picture.
    pub fn summary(&self) -> String {
        let (nodes, links) = (self.graph.nodes().len(), self.graph.links().len());
        let shown_nodes = nodes.min(NODE_LIMIT);
        let is_complete = nodes == shown_nodes && links == self.links.len();
        if is_complete || self.arranging.is_some() {
            return self.size();
        }
        format!(
            "The picture shows {} of {} and {} of {}. The table shows all of them.",
            format::digits(shown_nodes),
            format::count(nodes, "node"),
            format::digits(self.links.len()),
            format::count(links, "relationship"),
        )
    }

    /// Selects a part of the picture, and shows its values.
    pub fn select(&mut self, selection: Option<Selection>, cx: &mut Context<Self>) {
        if self.selection == selection {
            return;
        }
        self.selection = selection;
        // The text belongs to the previous node.
        self.outcome = None;
        let value = match selection {
            Some(Selection::Node(index)) => self.graph.nodes().get(index).map(|node| {
                let value = Data::Node(Box::new(node.node.clone()));
                ("Node", value)
            }),
            Some(Selection::Link(index)) => self.graph.links().get(index).map(|link| {
                let value = Data::Relationship(Box::new(link.relationship.clone()));
                ("Relationship", value)
            }),
            None => None,
        };
        self.tree = value.map(|(name, value)| cx.new(|cx| DataTree::new(name, value, cx)));
        cx.notify();
    }

    fn selected_node(&self) -> Option<usize> {
        match self.selection {
            Some(Selection::Node(index)) => Some(index),
            _ => None,
        }
    }

    fn can_expand(&self) -> bool {
        self.source.is_some() && self.selected_node().is_some() && self.expansion.is_none()
    }

    /// Adds the relationships of the selected node.
    pub fn expand(&mut self, cx: &mut Context<Self>) {
        let Some(index) = self.selected_node().filter(|_| self.can_expand()) else {
            return;
        };
        let (Some(source), Some(node)) = (self.source.clone(), self.graph.nodes().get(index))
        else {
            return;
        };
        let (id, control) = (node.node.id.clone(), Control::default());
        let reading = cx.background_spawn({
            let control = control.clone();
            async move { expansion::read(&source, &id, &control) }
        });
        let task = cx.spawn(async move |this, cx| {
            let result = reading.await;
            let _ = this.update(cx, |this, cx| this.receive(result, cx));
        });
        self.outcome = None;
        self.expansion = Some(Expansion {
            node: index,
            control,
            _task: task,
        });
        cx.notify();
    }

    /// Stops the search for the relationships.
    pub fn stop(&mut self) {
        if let Some(expansion) = &self.expansion {
            expansion.control.cancel();
        }
    }

    fn receive(&mut self, result: Result<Found, Error>, cx: &mut Context<Self>) {
        let expansion = self.expansion.take();
        let outcome = match result {
            Ok(found) => self.add(found, cx),
            Err(Error::Canceled) => Outcome {
                text: "Stopped".into(),
                is_problem: false,
            },
            Err(error) => Outcome {
                text: error.to_string().into(),
                is_problem: true,
            },
        };
        // The user can have selected another node during the search.
        let node = expansion.map(|expansion| expansion.node);
        let is_selected = node.is_some() && self.selected_node() == node;
        self.outcome = is_selected.then_some(outcome);
        cx.notify();
    }

    fn add(&mut self, found: Found, cx: &mut Context<Self>) -> Outcome {
        let before = (self.graph.nodes().len(), self.graph.links().len());
        self.graph.add(&found.values);
        let nodes = self.graph.nodes().len() - before.0;
        let links = self.graph.links().len() - before.1;
        let mut text = if links == 0 {
            "The picture has all relationships that the database returned.".to_owned()
        } else {
            format!(
                "Added {} and {}.",
                format::count(nodes, "node"),
                format::count(links, "relationship")
            )
        };
        if found.has_more {
            text.push_str(&format!(
                " Yorozu read only the first {RELATIONSHIP_LIMIT} relationships of the node."
            ));
        }
        self.arrange(cx);
        cx.emit(GraphEvent::Added);
        Outcome {
            text: text.into(),
            is_problem: false,
        }
    }
}

impl Drop for GraphView {
    fn drop(&mut self) {
        self.stop();
    }
}

/// Collects the graph of values, or returns `None` if they have no node.
pub fn graph_of<'a>(values: impl IntoIterator<Item = &'a Data>) -> Option<Graph> {
    let graph = Graph::new(values);
    (!graph.nodes().is_empty()).then_some(graph)
}
