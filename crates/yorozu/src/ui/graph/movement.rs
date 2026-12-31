//! Moves the picture and its nodes, and selects a node with the keyboard.

use gpui_kit::{Bounds, Context, Pixels, Point, ScrollDelta, ScrollEvent, Window, point, px};

use super::{GraphView, Selection, geometry::RADIUS, layout::Spot};

/// The smallest and the largest zoom.
const ZOOMS: (f32, f32) = (0.1, 3.);
/// The largest zoom that shows the complete picture. A graph with two nodes stays small.
const FIT_ZOOM: f32 = 1.1;
/// The space around the complete picture in points. The buttons and the legend cover the
/// edge of the area.
const FIT_SPACE: f32 = 48.;
/// The change of the zoom by a button.
const ZOOM_STEP: f32 = 1.25;
/// The change of the zoom for one point of a scroll movement.
const SCROLL_ZOOM: f32 = 0.005;
/// The height of a line for a mouse that scrolls in lines.
const LINE_HEIGHT: Pixels = px(20.);
/// How much a node beside the direction of an arrow key loses against a node in the
/// direction.
const SIDE_WEIGHT: f32 = 2.;

/// What the pointer moves while its button is down.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Drag {
    /// The complete picture. The value is the last position of the pointer.
    Picture(Point<Pixels>),
    /// A node. The value is the distance from the pointer to the center of the node.
    Node(usize, Point<Pixels>),
}

/// The direction of an arrow key.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Direction {
    Up,
    Down,
    Left,
    Right,
}

impl Direction {
    fn vector(self) -> (f32, f32) {
        match self {
            Self::Up => (0., -1.),
            Self::Down => (0., 1.),
            Self::Left => (-1., 0.),
            Self::Right => (1., 0.),
        }
    }
}

impl GraphView {
    /// Returns the position on the screen, or `None` before the first frame.
    pub(super) fn on_screen(&self, spot: Spot) -> Option<Point<Pixels>> {
        let center = self.area?.center() + self.offset;
        Some(center + point(px(spot.x * self.zoom), px(spot.y * self.zoom)))
    }

    /// Returns the center of a node on the screen.
    pub fn node_position(&self, node: usize) -> Option<Point<Pixels>> {
        self.on_screen(*self.spots.get(node)?)
    }

    fn spot_at(&self, position: Point<Pixels>) -> Option<Spot> {
        let from_center = position - self.area?.center() - self.offset;
        Some(Spot {
            x: from_center.x.as_f32() / self.zoom,
            y: from_center.y.as_f32() / self.zoom,
        })
    }

    /// Stores the size of the area, and shows the complete picture for the first time.
    ///
    /// Returns whether the picture needs another frame.
    pub(super) fn set_area(&mut self, area: Bounds<Pixels>, cx: &mut Context<Self>) -> bool {
        let last = self.area.replace(area);
        if self.needs_fit && !self.spots.is_empty() {
            self.needs_fit = false;
            self.fit(cx);
            return true;
        }
        if last == Some(area) {
            return false;
        }
        if let Some(last) = last {
            // The picture keeps its place at the top left corner. The values of a selected
            // node take space from the area, and the node stays under the pointer.
            let change = last.size - area.size;
            self.offset += point(change.width / 2., change.height / 2.);
        }
        if self.drag.is_none() {
            self.reveal_selected(cx);
        }
        true
    }

    fn reveal_selected(&mut self, cx: &mut Context<Self>) {
        if let Some(node) = self.selected_node() {
            self.reveal(node, cx);
        }
    }

    pub fn zoom(&self) -> f32 {
        self.zoom
    }

    /// Shows the complete picture.
    pub fn fit(&mut self, cx: &mut Context<Self>) {
        let (Some(area), Some(first)) = (self.area, self.spots.first()) else {
            return;
        };
        let (mut low, mut high) = (*first, *first);
        for spot in &self.spots {
            low = Spot {
                x: low.x.min(spot.x),
                y: low.y.min(spot.y),
            };
            high = Spot {
                x: high.x.max(spot.x),
                y: high.y.max(spot.y),
            };
        }
        let space = 2. * (RADIUS + FIT_SPACE);
        let zoom = |available: Pixels, needed: f32| available.as_f32() / (needed + space);
        self.zoom = zoom(area.size.width, high.x - low.x)
            .min(zoom(area.size.height, high.y - low.y))
            .clamp(ZOOMS.0, FIT_ZOOM);
        self.offset = point(
            px(-(low.x + high.x) / 2. * self.zoom),
            px(-(low.y + high.y) / 2. * self.zoom),
        );
        cx.notify();
    }

    /// Changes the zoom. The part of the picture at the position stays there.
    fn zoom_at(&mut self, position: Point<Pixels>, factor: f32, cx: &mut Context<Self>) {
        let Some(spot) = self.spot_at(position) else {
            return;
        };
        self.zoom = (self.zoom * factor).clamp(ZOOMS.0, ZOOMS.1);
        if let Some(moved) = self.on_screen(spot) {
            self.offset += position - moved;
        }
        cx.notify();
    }

    /// Makes the picture larger or smaller.
    pub fn zoom_by_step(&mut self, is_larger: bool, cx: &mut Context<Self>) {
        let factor = if is_larger { ZOOM_STEP } else { 1. / ZOOM_STEP };
        if let Some(area) = self.area {
            self.zoom_at(area.center(), factor, cx);
        }
    }

    pub(super) fn pinch(&mut self, position: Point<Pixels>, delta: f32, cx: &mut Context<Self>) {
        self.zoom_at(position, 1. + delta, cx);
    }

    /// Moves the picture. The Command key changes the zoom instead.
    pub(super) fn scroll(&mut self, event: &ScrollEvent, cx: &mut Context<Self>) {
        let delta = match event.delta {
            ScrollDelta::Pixels(delta) => delta,
            lines @ ScrollDelta::Lines(_) => lines.pixel_delta(LINE_HEIGHT),
        };
        if event.modifiers.platform {
            let factor = (delta.y.as_f32() * SCROLL_ZOOM).exp();
            self.zoom_at(event.position, factor, cx);
        } else {
            self.offset += delta;
            cx.notify();
        }
    }

    /// Starts to move a node, or the picture without `node`.
    pub(super) fn press(
        &mut self,
        node: Option<usize>,
        position: Point<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.focus.focus(window, cx);
        self.drag = match node {
            Some(node) => self
                .node_position(node)
                .map(|center| Drag::Node(node, center - position)),
            None => Some(Drag::Picture(position)),
        };
        self.select(node.map(Selection::Node), cx);
        cx.notify();
    }

    pub(super) fn is_dragging(&self) -> bool {
        self.drag.is_some()
    }

    pub(super) fn drag_to(&mut self, position: Point<Pixels>, cx: &mut Context<Self>) {
        match self.drag {
            Some(Drag::Picture(last)) => {
                self.offset += position - last;
                self.drag = Some(Drag::Picture(position));
            }
            Some(Drag::Node(node, distance)) => {
                let spot = self.spot_at(position + distance);
                if let (Some(spot), Some(node)) = (spot, self.spots.get_mut(node)) {
                    *node = spot;
                }
            }
            None => return,
        }
        cx.notify();
    }

    pub(super) fn release(&mut self, cx: &mut Context<Self>) {
        // The values can cover the node since the user pressed the button.
        if let Some(Drag::Node(..)) = self.drag.take() {
            self.reveal_selected(cx);
        }
        cx.notify();
    }

    /// Selects the next node in a direction. A connected node comes first.
    pub fn select_next(&mut self, direction: Direction, cx: &mut Context<Self>) {
        let next = match self.selected_node() {
            Some(node) => self.next(node, direction),
            None => (!self.spots.is_empty()).then_some(0),
        };
        if let Some(next) = next {
            self.select(Some(Selection::Node(next)), cx);
            self.reveal(next, cx);
        }
    }

    fn next(&self, node: usize, direction: Direction) -> Option<usize> {
        let from = *self.spots.get(node)?;
        let (x, y) = direction.vector();
        // Returns the cost of a node, or `None` if it is not in the direction.
        let cost = |other: usize| {
            let spot = self.spots.get(other)?;
            let (dx, dy) = (spot.x - from.x, spot.y - from.y);
            let (along, side) = (dx * x + dy * y, (dx * y - dy * x).abs());
            (other != node && along > 0. && along >= side).then_some(along + side * SIDE_WEIGHT)
        };
        let best = |nodes: &mut dyn Iterator<Item = usize>| {
            nodes
                .filter_map(|node| Some((node, cost(node)?)))
                .min_by(|(_, first), (_, second)| first.total_cmp(second))
                .map(|(node, _)| node)
        };
        best(&mut self.graph.neighbors(node)).or_else(|| best(&mut (0..self.spots.len())))
    }

    /// Moves the picture if a node is outside the area.
    fn reveal(&mut self, node: usize, cx: &mut Context<Self>) {
        let (Some(area), Some(position)) = (self.area, self.node_position(node)) else {
            return;
        };
        let space = px(RADIUS * self.zoom);
        if !area.inset(space).contains(&position) {
            self.offset += area.center() - position;
            cx.notify();
        }
    }
}
