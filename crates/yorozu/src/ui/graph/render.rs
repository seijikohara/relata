//! The picture with its nodes, its lines, and its legend.

use gpui_kit::{
    AnyElement, App, Context, Entity, InteractiveElement as _, IntoElement, MouseButton,
    MouseDownEvent, MouseMoveEvent, MouseUpEvent, ParentElement as _, PathBuilder, PinchEvent,
    Pixels, Point, Rems, Render, Role, ScrollEvent, SharedString, StatefulInteractiveElement as _,
    Styled as _, TestSupportExt as _, Window, canvas,
    component::{
        ActiveTheme as _, Sizable as _,
        button::Button,
        h_flex,
        resizable::{h_resizable, resizable_panel},
        tooltip::Tooltip,
        v_flex,
    },
    div, point,
    prelude::FluentBuilder as _,
    px, rems,
};

use super::{
    GraphView, Selection,
    colors::{fill, label_color},
    geometry::{Circle, Line, Name, RADIUS, line, name_tops},
    layout::{LINK_LENGTH, Spot},
    movement::Direction,
};
use crate::{
    actions::{Collapse, Expand, SelectNext, SelectPrevious, TREE_CONTEXT},
    theme::CAPTION,
    ui::{
        data_tree::preview::labels,
        elements::{caption, readable, reading},
    },
};

/// The smallest zoom with the text in the nodes. A smaller text is not readable.
const TEXT_ZOOM: f32 = 0.7;
/// The smallest zoom with the names of the relationships.
const LINK_TEXT_ZOOM: f32 = 0.7;
/// The size of the text in a node in points without the zoom.
const NODE_TEXT: f32 = 10.5;
/// The number of lines of the text in a node.
const NODE_LINES: usize = 3;
/// The space between the text and the edge of a node in points.
const NODE_SPACE: f32 = 5.;
/// The smallest zoom with the names beside the nodes. The nodes are too close in a smaller
/// picture.
const NAME_ZOOM: f32 = 0.3;
/// The largest number of nodes with a name beside each node. More names cover each other.
const NAME_NODES: usize = 80;
/// The smallest width for a name beside a node in points.
const NAME_WIDTH: f32 = 72.;
/// The space between a node and its name in points.
const NAME_SPACE: f32 = 3.;
/// The space at the left and at the right of the text of a name.
const NAME_PADDING: Rems = rems(0.25);
/// The opacity of the area behind a name. The lines stay visible through it.
const NAME_OPACITY: f32 = 0.7;
/// The size of the area for the name of a relationship. The name is in its middle.
const LINK_LABEL: (f32, f32) = (160., 18.);
const LINE_WIDTH: Pixels = px(1.25);
const SELECTED_LINE_WIDTH: Pixels = px(2.5);
/// The space between a selected node and its ring.
const RING_SPACE: f32 = 4.;
const PANEL_WIDTH: f32 = 300.;
const PANEL_WIDTHS: (f32, f32) = (200., 640.);
/// The largest height of the legend. A longer legend scrolls.
const LEGEND_HEIGHT: f32 = 180.;
const LEGEND_WIDTH: f32 = 220.;

/// A line on the screen with its color.
struct Stroke {
    line: Line,
    is_selected: bool,
}

/// Changes positions of the picture into positions on the screen.
#[derive(Clone, Copy)]
struct Screen {
    center: Point<Pixels>,
    zoom: f32,
}

impl Screen {
    fn point(self, spot: Spot) -> Point<Pixels> {
        self.center + point(px(spot.x * self.zoom), px(spot.y * self.zoom))
    }
}

impl GraphView {
    fn screen(&self) -> Option<Screen> {
        Some(Screen {
            center: self.on_screen(Spot::default())?,
            zoom: self.zoom,
        })
    }

    /// Returns whether a circle around a position is in the area.
    fn is_visible(&self, position: Point<Pixels>, radius: Pixels) -> bool {
        self.area
            .is_some_and(|area| area.inset(-radius).contains(&position))
    }

    fn line(&self, link: usize, bend: f32) -> Option<Line> {
        let link = &self.graph.links()[link];
        let (start, end) = (self.spots.get(link.start)?, self.spots.get(link.end)?);
        Some(line(*start, *end, link.start == link.end, bend))
    }

    fn strokes(&self) -> Vec<Stroke> {
        let links = self.links.iter().filter_map(|(index, bend)| {
            Some(Stroke {
                line: self.line(*index, *bend)?,
                is_selected: self.is_highlighted(*index),
            })
        });
        links.collect()
    }

    /// Returns whether a relationship or one of its nodes is selected.
    fn is_highlighted(&self, link: usize) -> bool {
        match self.selection {
            Some(Selection::Link(selected)) => selected == link,
            Some(Selection::Node(node)) => {
                let link = &self.graph.links()[link];
                link.start == node || link.end == node
            }
            None => false,
        }
    }

    /// Draws the lines, and follows the pointer outside the area too.
    fn render_lines(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let (view, screen, strokes) = (cx.entity(), self.screen(), self.strokes());
        let is_dragging = self.is_dragging();
        let sized = view.clone();
        canvas(
            move |bounds, _, cx| {
                if sized.update(cx, |view, cx| view.set_area(bounds, cx)) {
                    // The window ignores a notification during a frame.
                    let changed = sized.entity_id();
                    cx.defer(move |cx| cx.notify(changed));
                }
            },
            move |bounds, (), window, cx| {
                if let Some(screen) = screen {
                    let mask = Some(gpui_kit::ContentMask { bounds });
                    window.with_content_mask(mask, |window| {
                        for stroke in &strokes {
                            paint(stroke, screen, window, cx);
                        }
                    });
                }
                if is_dragging {
                    follow_pointer(&view, window);
                }
            },
        )
        .absolute()
        .size_full()
    }

    fn render_node(
        &self,
        index: usize,
        has_focus: bool,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let area = self.area?;
        let center = self.node_position(index)?;
        let radius = RADIUS * self.zoom;
        if !self.is_visible(center, px(radius)) {
            return None;
        }
        let node = &self.graph.nodes()[index];
        let is_selected = self.selection == Some(Selection::Node(index));
        let number = node
            .label()
            .and_then(|label| self.graph.label_number(label));
        let color = label_color(number, cx);
        let text = SharedString::from(node.caption());
        let labels = labels(&node.node.labels);
        let description = match labels.is_empty() {
            true => text.clone(),
            false => format!("{text} {labels}").into(),
        };
        let origin = center - area.origin - point(px(radius), px(radius));
        let theme = cx.theme();
        let ring = if has_focus {
            theme.primary
        } else {
            theme.muted_foreground
        };
        let ring_radius = radius + RING_SPACE;
        let element = div()
            .id(("node", index))
            .absolute()
            .left(origin.x)
            .top(origin.y)
            .size(px(2. * radius))
            .role(Role::ListItem)
            .aria_label(description.clone())
            .aria_selected(is_selected)
            .test_support()
            .when(is_selected, |this| {
                this.aria_active_descendant().child(
                    div()
                        .absolute()
                        .left(px(-RING_SPACE - 2.))
                        .top(px(-RING_SPACE - 2.))
                        .size(px(2. * ring_radius))
                        .rounded_full()
                        .border_2()
                        .border_color(ring),
                )
            })
            .rounded_full()
            .border_2()
            .border_color(color)
            // A dashed edge shows that the result does not contain the node.
            .when(!node.is_known, |this| this.border_dashed())
            .bg(fill(color, cx))
            .flex()
            .items_center()
            .justify_center()
            .when(self.zoom >= TEXT_ZOOM, |this| {
                this.child(
                    div()
                        .w(px(2. * (radius - NODE_SPACE)))
                        .text_size(px(NODE_TEXT * self.zoom))
                        .line_height(px(NODE_TEXT * 1.2 * self.zoom))
                        .text_center()
                        .line_clamp(NODE_LINES)
                        .child(text),
                )
            })
            .tooltip(move |window, cx| Tooltip::new(description.clone()).build(window, cx))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, event: &MouseDownEvent, window, cx| {
                    cx.stop_propagation();
                    this.press(Some(index), event.position, window, cx);
                }),
            );
        Some(element.into_any_element())
    }

    /// Returns whether the names are beside the nodes. The text in a small node is not
    /// readable.
    pub fn has_names_beside(&self) -> bool {
        (NAME_ZOOM..TEXT_ZOOM).contains(&self.zoom) && self.spots.len() <= NAME_NODES
    }

    /// Returns the nodes that the names must not cover. The ring belongs to a selected node.
    fn circles(&self) -> Vec<Circle> {
        let circles = self.spots.iter().enumerate().map(|(index, spot)| {
            let is_selected = self.selection == Some(Selection::Node(index));
            let ring = if is_selected { RING_SPACE } else { 0. };
            Circle {
                center: Spot {
                    x: spot.x * self.zoom,
                    y: spot.y * self.zoom,
                },
                radius: RADIUS * self.zoom + ring,
            }
        });
        circles.collect()
    }

    /// Shows the names of the small nodes below or above them. VoiceOver reads the name of the
    /// node, so the text has no element for it.
    fn render_names(&self, window: &Window, cx: &App) -> Vec<AnyElement> {
        if !self.has_names_beside() {
            return Vec::new();
        }
        let width = (LINK_LENGTH * self.zoom).max(NAME_WIDTH);
        let circles = self.circles();
        let nodes = self.graph.nodes().iter().zip(&circles);
        let captions = nodes.map(|(node, _)| SharedString::from(node.caption()));
        let captions: Vec<_> = captions.collect();
        let names = captions.iter().zip(&circles).map(|(caption, circle)| {
            let (text_width, height) = name_size(caption, window);
            Name {
                width: text_width.min(width),
                height,
                // The ring of a selected node is wider than the usual space.
                distance: (RADIUS * self.zoom + NAME_SPACE).max(circle.radius),
            }
        });
        let tops = name_tops(&circles, &names.collect::<Vec<_>>());
        let names = captions.into_iter().zip(tops).enumerate();
        names
            .filter_map(|(index, (caption, top))| self.render_name(index, caption, width, top, cx))
            .collect()
    }

    /// Shows the name of a node. `top` is relative to the center of the node.
    fn render_name(
        &self,
        index: usize,
        caption: SharedString,
        width: f32,
        top: f32,
        cx: &App,
    ) -> Option<AnyElement> {
        let center = self.node_position(index)?;
        if !self.is_visible(center, px(width / 2.)) {
            return None;
        }
        let origin = center - self.area?.origin + point(px(-width / 2.), px(top));
        let theme = cx.theme();
        let name = div()
            .max_w_full()
            .truncate()
            .px(NAME_PADDING)
            .rounded(theme.radius / 2.)
            .bg(theme.background.opacity(NAME_OPACITY))
            .text_size(CAPTION)
            .text_color(theme.foreground)
            .child(caption);
        let element = h_flex()
            .absolute()
            .left(origin.x)
            .top(origin.y)
            .w(px(width))
            .justify_center()
            .child(name);
        Some(element.into_any_element())
    }

    /// Shows the name of a relationship on its line.
    fn render_link(&self, index: usize, bend: f32, cx: &mut Context<Self>) -> Option<AnyElement> {
        let middle = self.on_screen(self.line(index, bend)?.middle())?;
        let (width, height) = LINK_LABEL;
        if self.zoom < LINK_TEXT_ZOOM || !self.is_visible(middle, px(width / 2.)) {
            return None;
        }
        let relationship = &self.graph.links()[index].relationship;
        let kind = SharedString::from(relationship.kind.clone());
        let link = &self.graph.links()[index];
        let (start, end) = (
            self.graph.nodes()[link.start].caption(),
            self.graph.nodes()[link.end].caption(),
        );
        let is_selected = self.selection == Some(Selection::Link(index));
        let theme = cx.theme();
        let name = div()
            .id(("link", index))
            .role(Role::ListItem)
            .aria_label(format!("{kind} from {start} to {end}"))
            .aria_selected(is_selected)
            .max_w_full()
            .truncate()
            .px_1()
            .rounded(theme.radius / 2.)
            .bg(theme.background)
            .text_size(CAPTION)
            .text_color(theme.muted_foreground)
            .when(is_selected, |this| {
                this.bg(theme.primary).text_color(theme.primary_foreground)
            })
            .child(kind)
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, _, window, cx| {
                    cx.stop_propagation();
                    this.focus.focus(window, cx);
                    this.select(Some(Selection::Link(index)), cx);
                }),
            );
        let origin = middle - self.area?.origin - point(px(width / 2.), px(height / 2.));
        let element = h_flex()
            .absolute()
            .left(origin.x)
            .top(origin.y)
            .w(px(width))
            .h(px(height))
            .justify_center()
            .child(name);
        Some(element.into_any_element())
    }

    /// Shows the label of each color.
    fn render_legend(&self, cx: &App) -> Option<AnyElement> {
        if self.labels.is_empty() {
            return None;
        }
        let entries = self
            .labels
            .iter()
            .enumerate()
            .map(|(number, (label, count))| {
                let color = label_color(Some(number), cx);
                h_flex()
                    .id(("label", number))
                    .gap_2()
                    .child(
                        div()
                            .flex_none()
                            .size_3()
                            .rounded_full()
                            .border_2()
                            .border_color(color)
                            .bg(fill(color, cx)),
                    )
                    .child(div().min_w_0().truncate().child(readable(label.clone())))
                    .child(caption(count.to_string(), cx))
            });
        let theme = cx.theme();
        let legend = v_flex()
            .id("legend")
            .test_support()
            .min_h_0()
            .max_w(px(LEGEND_WIDTH))
            .max_h(px(LEGEND_HEIGHT))
            .overflow_y_scroll()
            .occlude()
            .gap_1()
            .px_3()
            .py_2()
            .rounded(theme.radius)
            .border_1()
            .border_color(theme.border)
            .bg(theme.background)
            .text_size(CAPTION)
            .children(entries);
        // The legend must not cover the summary at the top of a low picture.
        let place = v_flex()
            .absolute()
            .top_10()
            .bottom_3()
            .left_3()
            .justify_end()
            .child(legend);
        Some(place.into_any_element())
    }

    fn render_buttons(&self, cx: &mut Context<Self>) -> AnyElement {
        let button = |id: &'static str, label: &'static str, tooltip: &'static str| {
            Button::new(id)
                .outline()
                .small()
                .label(label)
                .tooltip(tooltip)
        };
        // VoiceOver does not read a sign as the name of a button.
        let sign = |id: &'static str, label: &'static str, name: &'static str| {
            button(id, label, name).accessibility_label(name)
        };
        h_flex()
            .absolute()
            .top_3()
            .right_3()
            .gap_1()
            .occlude()
            .child(
                sign("zoom-out", "−", "Zoom out")
                    .on_click(cx.listener(|this, _, _, cx| this.zoom_by_step(false, cx))),
            )
            .child(
                sign("zoom-in", "+", "Zoom in")
                    .on_click(cx.listener(|this, _, _, cx| this.zoom_by_step(true, cx))),
            )
            .child(
                button("zoom-fit", "Fit", "Show the complete picture")
                    .on_click(cx.listener(|this, _, _, cx| this.fit(cx))),
            )
            .into_any_element()
    }

    fn render_picture(&self, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        let has_focus = self.focus.is_focused(window);
        let links: Vec<_> = self
            .links
            .iter()
            .filter_map(|(index, bend)| self.render_link(*index, *bend, cx))
            .collect();
        let nodes: Vec<_> = (0..self.spots.len())
            .filter_map(|index| self.render_node(index, has_focus, cx))
            .collect();
        let names = self.render_names(window, cx);
        let border = if has_focus && self.selection.is_none() {
            cx.theme().ring
        } else {
            gpui_kit::transparent_black()
        };
        div()
            .id("graph")
            .relative()
            .size_full()
            .overflow_hidden()
            .border_1()
            .border_color(border)
            .track_focus(&self.focus)
            .key_context(TREE_CONTEXT)
            .role(Role::List)
            .aria_label(format!("Graph with {}", self.summary()))
            .on_action(cx.listener(|this, _: &SelectNext, _, cx| {
                this.select_next(Direction::Down, cx);
            }))
            .on_action(cx.listener(|this, _: &SelectPrevious, _, cx| {
                this.select_next(Direction::Up, cx);
            }))
            .on_action(cx.listener(|this, _: &Expand, _, cx| {
                this.select_next(Direction::Right, cx);
            }))
            .on_action(cx.listener(|this, _: &Collapse, _, cx| {
                this.select_next(Direction::Left, cx);
            }))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, event: &MouseDownEvent, window, cx| {
                    this.press(None, event.position, window, cx);
                }),
            )
            .on_scroll(cx.listener(|this, event: &ScrollEvent, _, cx| {
                cx.stop_propagation();
                this.scroll(event, cx);
            }))
            .on_pinch(cx.listener(|this, event: &PinchEvent, _, cx| {
                this.pinch(event.position, event.delta, cx);
            }))
            .child(self.render_lines(cx))
            .children(links)
            .children(nodes)
            // A node must not cover the name of another node.
            .children(names)
            .when(self.spots.is_empty() && self.arranging.is_some(), |this| {
                this.child(reading("Arranging the graph…", cx))
            })
            .children(self.render_legend(cx))
            .child(self.render_buttons(cx))
            .child(
                caption(self.summary(), cx)
                    .id("graph-summary")
                    .test_support()
                    .absolute()
                    .top_3()
                    .left_3()
                    .max_w_2_3()
                    .bg(cx.theme().background),
            )
            .into_any_element()
    }
}

/// Returns the width and the height of a complete name on the screen in points.
fn name_size(name: &str, window: &Window) -> (f32, f32) {
    let rem_size = window.rem_size();
    let mut style = window.text_style();
    style.font_size = CAPTION.into();
    let widths = name.split('\n').map(|line| {
        let run = style.to_run(line.len());
        let size = CAPTION.to_pixels(rem_size);
        let text = window.text_system().layout_line(line, size, &[run], None);
        text.width.as_f32()
    });
    let width = widths.fold(0., f32::max) + 2. * NAME_PADDING.to_pixels(rem_size).as_f32();
    let lines = name.split('\n').count() as f32;
    let height = lines * style.line_height_in_pixels(rem_size).as_f32();
    (width, height)
}

/// Draws a line with its arrowhead.
fn paint(stroke: &Stroke, screen: Screen, window: &mut Window, cx: &App) {
    let theme = cx.theme();
    let (width, color) = match stroke.is_selected {
        true => (SELECTED_LINE_WIDTH, theme.primary),
        false => (LINE_WIDTH, theme.muted_foreground),
    };
    let mut path = PathBuilder::stroke(width);
    match stroke.line {
        Line::Curve { from, control, to } => {
            path.move_to(screen.point(from));
            path.curve_to(screen.point(to), screen.point(control));
        }
        Line::Loop { center, radius } => {
            // The node covers the part of the circle inside it.
            let radii = point(px(radius * screen.zoom), px(radius * screen.zoom));
            let side = |factor: f32| Spot {
                x: center.x + radius * factor,
                y: center.y,
            };
            path.move_to(screen.point(side(-1.)));
            path.arc_to(radii, px(0.), false, true, screen.point(side(1.)));
            path.arc_to(radii, px(0.), false, true, screen.point(side(-1.)));
        }
    }
    // A line without a length has no path.
    if let Ok(path) = path.build() {
        window.paint_path(path, color);
    }
    let [tip, left, right] = stroke.line.arrow(screen.zoom);
    let mut arrow = PathBuilder::fill();
    arrow.move_to(screen.point(tip));
    arrow.line_to(screen.point(left));
    arrow.line_to(screen.point(right));
    arrow.close();
    if let Ok(path) = arrow.build() {
        window.paint_path(path, color);
    }
}

/// Moves the picture or a node with the pointer until the user releases the button.
fn follow_pointer(view: &Entity<GraphView>, window: &mut Window) {
    let moved = view.clone();
    window.on_mouse_event(move |event: &MouseMoveEvent, phase, _, cx| {
        if phase.bubble() {
            moved.update(cx, |view, cx| view.drag_to(event.position, cx));
        }
    });
    let released = view.clone();
    window.on_mouse_event(move |_: &MouseUpEvent, phase, _, cx| {
        if phase.bubble() {
            released.update(cx, |view, cx| view.release(cx));
        }
    });
}

impl Render for GraphView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let panel = self.render_panel(cx);
        h_resizable("graph-columns")
            .child(resizable_panel().child(self.render_picture(window, cx)))
            .children(panel.map(|panel| {
                resizable_panel()
                    .size(px(PANEL_WIDTH))
                    .size_range(px(PANEL_WIDTHS.0)..px(PANEL_WIDTHS.1))
                    .child(panel)
            }))
    }
}
