//! A tree with the parts of a value: a document, a list, or a part of a graph.

pub mod path;
pub mod preview;

use std::{collections::HashMap, ops::Range, sync::Arc};

use gpui_kit::{
    AnyElement, App, ClickEvent, Context, Entity, EventEmitter, FocusHandle, Focusable,
    InteractiveElement as _, IntoElement, KeyDownEvent, MouseButton, ParentElement as _, Render,
    Role, ScrollStrategy, SharedString, StatefulInteractiveElement as _, Styled as _,
    UniformListScrollHandle, Window,
    component::{
        ActiveTheme as _, Sizable as _, StyledExt as _, h_flex,
        input::Copy,
        list::ListItem,
        menu::{ContextMenuExt as _, PopupMenu, PopupMenuItem},
        scroll::Scrollbar,
    },
    div,
    prelude::FluentBuilder as _,
    px, relative, uniform_list,
};
use yorozu_core::Data;

use self::path::Step;
use super::elements::{button_caption, copy, open_state, quiet_icon};
use crate::{
    actions::{Collapse, Confirm, Expand, SelectNext, SelectPrevious, TREE_CONTEXT},
    assets::IconName,
    theme::BODY,
};

const ROW_HEIGHT: f32 = 26.;
/// The distance between the levels of the tree.
const INDENT: f32 = 14.;
/// The part of the width that a long name can use.
const NAME_WIDTH: f32 = 0.5;

/// Something that the user did in the tree.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DataTreeEvent {
    /// The user selected another part.
    Select,
}

/// The tree. It keeps the open parts and the selection by their paths, so they stay after
/// [`Self::set_value`].
///
/// The component `Tree` identifies a row by a text, and a document can have a name twice. It
/// also copies the complete value, and VoiceOver does not learn the level of a part.
///
/// The arrow keys, Return, Home, and End move in the tree. ⌘C copies the selected part, and
/// ⌥⌘C copies its path.
pub struct DataTree {
    /// The name of the complete value.
    name: SharedString,
    value: Arc<Data>,
    open: OpenPart,
    /// The visible parts. The first one is the complete value.
    rows: Vec<Row>,
    /// The path of the selected part. The present value can be without this part.
    selected: Option<Vec<Step>>,
    /// The row of the selected part.
    position: Option<usize>,
    focus: FocusHandle,
    scroll: UniformListScrollHandle,
}

/// Whether a part is open, and the same for the parts in it.
#[derive(Default)]
struct OpenPart {
    is_open: bool,
    parts: HashMap<Step, OpenPart>,
}

/// A visible part. The value of a row is available by way of its parents, so the list needs
/// no copies of the values.
#[derive(Clone, Copy)]
struct Row {
    /// The row that contains the part. The complete value has none.
    parent: Option<usize>,
    /// The position of the part in its parent.
    index: usize,
    depth: usize,
    /// Whether the parts of the value are visible. `None` for a value without parts.
    is_open: Option<bool>,
}

impl EventEmitter<DataTreeEvent> for DataTree {}

impl Focusable for DataTree {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

/// Adds the rows of the visible parts of a value.
fn add_parts(rows: &mut Vec<Row>, data: &Data, parent: usize, open: &OpenPart) {
    let depth = rows[parent].depth + 1;
    for index in 0..data.count().unwrap_or_default() {
        let Some(value) = path::part(data, index) else {
            return;
        };
        // Most values have no open parts, and then the names are not necessary.
        let open = if is_group(value) && !open.parts.is_empty() {
            path::step(data, index).and_then(|step| open.parts.get(&step))
        } else {
            None
        };
        let row = Row {
            parent: Some(parent),
            index,
            depth,
            is_open: is_group(value).then(|| open.is_some_and(|open| open.is_open)),
        };
        rows.push(row);
        if let (Some(true), Some(open)) = (row.is_open, open) {
            add_parts(rows, value, rows.len() - 1, open);
        }
    }
}

fn is_group(data: &Data) -> bool {
    data.count().is_some_and(|count| count > 0)
}

/// Returns the text of a value for the clipboard. [`Data::parse`] reads all texts except
/// the content of a text, which has no quotation marks.
fn copied_text(data: &Data) -> String {
    match data {
        Data::Text(text) => text.clone(),
        data => data.to_pretty_text(),
    }
}

/// Returns the identifier of a node or of a relationship. Its text does not contain it.
fn identifier(data: &Data) -> Option<&str> {
    match data {
        Data::Node(node) => Some(&node.id),
        Data::Relationship(relationship) => Some(&relationship.id),
        _ => None,
    }
}

/// Adds the commands for the selected part to a menu.
fn build_menu(menu: PopupMenu, tree: &Entity<DataTree>, cx: &App) -> PopupMenu {
    let Some((path, value)) = tree.read(cx).selected() else {
        return menu;
    };
    let command = |label: &'static str, run: fn(&DataTree, &mut Window, &mut App)| {
        let tree = tree.clone();
        PopupMenuItem::new(label).on_click(move |_, window, cx| {
            tree.update(cx, |tree, cx| run(tree, window, cx));
        })
    };
    menu.item(command("Copy the value", DataTree::copy_value))
        .item(command("Copy the path", DataTree::copy_path).disabled(path.is_empty()))
        .when(identifier(value).is_some(), |menu| {
            menu.item(command("Copy the identifier", DataTree::copy_identifier))
        })
}

impl DataTree {
    /// Creates a tree whose first level is open. `name` describes the complete value, for
    /// example "Document".
    pub fn new(
        name: impl Into<SharedString>,
        value: impl Into<Arc<Data>>,
        cx: &mut Context<Self>,
    ) -> Self {
        let mut tree = Self {
            name: name.into(),
            value: value.into(),
            open: OpenPart {
                is_open: true,
                parts: HashMap::new(),
            },
            rows: Vec::new(),
            selected: None,
            position: None,
            focus: cx.focus_handle().tab_stop(true),
            scroll: UniformListScrollHandle::new(),
        };
        tree.update_rows();
        tree
    }

    /// Shows another value.
    pub fn set_value(&mut self, value: impl Into<Arc<Data>>, cx: &mut Context<Self>) {
        self.value = value.into();
        self.update_rows();
        cx.notify();
    }

    /// Returns the complete value.
    pub fn value(&self) -> &Arc<Data> {
        &self.value
    }

    /// Returns the selected part with its path. The path of the complete value is empty.
    pub fn selected(&self) -> Option<(&[Step], &Data)> {
        let value = self.value_at(self.position?)?;
        Some((self.selected.as_deref()?, value))
    }

    fn update_rows(&mut self) {
        let root = Row {
            parent: None,
            index: 0,
            depth: 0,
            is_open: is_group(&self.value).then_some(self.open.is_open),
        };
        self.rows.clear();
        self.rows.push(root);
        if root.is_open == Some(true) {
            add_parts(&mut self.rows, &self.value, 0, &self.open);
        }
        self.position = self
            .selected
            .as_ref()
            .and_then(|selected| self.position_of(selected));
    }

    /// Returns the row of a path.
    fn position_of(&self, path: &[Step]) -> Option<usize> {
        let mut position = 0;
        for step in path {
            let parent = position;
            let data = self.value_at(parent)?;
            let depth = self.rows[parent].depth;
            position = (parent + 1..self.rows.len())
                .take_while(|position| self.rows[*position].depth > depth)
                .filter(|position| self.rows[*position].parent == Some(parent))
                .find(|position| {
                    path::step(data, self.rows[*position].index).as_ref() == Some(step)
                })?;
        }
        Some(position)
    }

    /// Returns the rows from the complete value to a row, without the complete value.
    fn ancestors(&self, position: usize) -> Vec<Row> {
        let mut rows = Vec::new();
        let mut next = self.rows.get(position);
        while let Some((row, parent)) = next.and_then(|row| Some((row, row.parent?))) {
            rows.push(*row);
            next = self.rows.get(parent);
        }
        rows.reverse();
        rows
    }

    fn value_at(&self, position: usize) -> Option<&Data> {
        let rows = self.ancestors(position).into_iter();
        rows.map(|row| row.index).try_fold(&*self.value, path::part)
    }

    fn path_at(&self, position: usize) -> Vec<Step> {
        let mut data = Some(&*self.value);
        let rows = self.ancestors(position).into_iter();
        rows.map_while(|row| {
            let parent = data?;
            data = path::part(parent, row.index);
            path::step(parent, row.index)
        })
        .collect()
    }

    fn select(&mut self, position: usize, cx: &mut Context<Self>) {
        if position >= self.rows.len() {
            return;
        }
        self.scroll
            .scroll_to_item(position, ScrollStrategy::Nearest);
        cx.notify();
        if self.position != Some(position) {
            self.selected = Some(self.path_at(position));
            self.position = Some(position);
            cx.emit(DataTreeEvent::Select);
        }
    }

    fn step(&mut self, is_down: bool, cx: &mut Context<Self>) {
        let position = match (self.position, is_down) {
            (None, _) => 0,
            (Some(position), true) => (position + 1).min(self.rows.len() - 1),
            (Some(position), false) => position.saturating_sub(1),
        };
        self.select(position, cx);
    }

    /// Shows or hides the parts of the selected part. Returns `false` for a value without
    /// parts.
    fn toggle(&mut self, cx: &mut Context<Self>) -> bool {
        let Some(position) = self.position else {
            return false;
        };
        let Some(is_open) = self.rows[position].is_open else {
            return false;
        };
        let path = self.path_at(position);
        let mut part = &mut self.open;
        for step in path {
            part = part.parts.entry(step).or_default();
        }
        part.is_open = !is_open;
        self.update_rows();
        // The rows before the part are the same. A search for the path could find another
        // part if a document has a name twice.
        self.position = Some(position);
        cx.notify();
        true
    }

    /// Opens the selected part, or selects its first part if it is open.
    fn expand(&mut self, cx: &mut Context<Self>) {
        let Some(position) = self.position else {
            return;
        };
        match self.rows[position].is_open {
            Some(true) => self.select(position + 1, cx),
            Some(false) | None => {
                self.toggle(cx);
            }
        }
    }

    /// Closes the selected part, or selects the part that contains it.
    fn collapse(&mut self, cx: &mut Context<Self>) {
        let Some(position) = self.position else {
            return;
        };
        let row = self.rows[position];
        if row.is_open == Some(true) {
            self.toggle(cx);
        } else if let Some(parent) = row.parent {
            self.select(parent, cx);
        }
    }

    fn copy_value(&self, window: &mut Window, cx: &mut App) {
        if let Some((_, value)) = self.selected() {
            copy(copied_text(value), "the value", window, cx);
        }
    }

    fn copy_path(&self, window: &mut Window, cx: &mut App) {
        // The complete value has no path.
        if let Some((path @ [_, ..], _)) = self.selected() {
            copy(path::text(path), "the path", window, cx);
        }
    }

    fn copy_identifier(&self, window: &mut Window, cx: &mut App) {
        if let Some(id) = self.selected().and_then(|(_, value)| identifier(value)) {
            copy(id, "the identifier", window, cx);
        }
    }

    /// Handles the keys that have no command.
    fn press(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let (key, modifiers) = (event.keystroke.key.as_str(), event.keystroke.modifiers);
        match key {
            "home" if !modifiers.modified() => self.select(0, cx),
            "end" if !modifiers.modified() => self.select(self.rows.len() - 1, cx),
            "c" if modifiers.platform && modifiers.alt => self.copy_path(window, cx),
            _ => return,
        }
        cx.stop_propagation();
    }

    fn render_row(&self, position: usize, has_focus: bool, cx: &mut Context<Self>) -> AnyElement {
        let (Some(row), Some(value)) = (self.rows.get(position), self.value_at(position)) else {
            return div().into_any_element();
        };
        let theme = cx.theme();
        let name: SharedString = match self.path_at(position).pop() {
            Some(Step::Field(name)) => name.into(),
            Some(Step::Element(index)) => format!("[{index}]").into(),
            None => self.name.clone(),
        };
        let is_open = row.is_open == Some(true);
        let summary = SharedString::from(preview::summary(value, is_open));
        let type_name = SharedString::from(value.type_name().to_owned());
        let label = format!("{name}, {type_name}, {summary}");
        let is_selected = self.position == Some(position);
        let is_quiet = is_open || *value == Data::Null;
        let marker = div().flex_none().w_4().children(row.is_open.map(|is_open| {
            let icon = if is_open {
                IconName::ChevronDown
            } else {
                IconName::ChevronRight
            };
            quiet_icon(icon, cx).xsmall()
        }));
        let content = h_flex()
            .size_full()
            .min_w_0()
            .gap_1p5()
            .pr_3()
            .pl(px(6. + INDENT * row.depth as f32))
            .text_size(BODY)
            .child(marker)
            .child(
                div()
                    .flex_none()
                    .max_w(relative(NAME_WIDTH))
                    .truncate()
                    .font_medium()
                    .child(name),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .font_family(theme.mono_font_family.clone())
                    .when(is_quiet, |this| this.text_color(theme.muted_foreground))
                    .child(summary),
            )
            .child(button_caption(type_name, cx).flex_none());
        let border = if is_selected && has_focus {
            theme.ring
        } else {
            theme.transparent
        };
        ListItem::new(("part", position))
            .role(Role::TreeItem)
            .aria_level(row.depth + 1)
            .aria_selected(is_selected)
            .when_some(row.is_open, |this, is_open| {
                this.aria_expanded(is_open)
                    .aria_description(open_state(is_open))
            })
            .when(is_selected, |this| this.aria_active_descendant())
            .w_full()
            .h(px(ROW_HEIGHT))
            .p_0()
            .border_1()
            .border_color(border)
            .rounded(theme.radius)
            .selected(is_selected)
            .accessibility_label(label)
            .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
                this.focus.focus(window, cx);
                this.select(position, cx);
                this.toggle(cx);
            }))
            // The menu contains the commands for the selected part.
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(move |this, _, window, cx| {
                    this.focus.focus(window, cx);
                    this.select(position, cx);
                }),
            )
            .child(content)
            .into_any_element()
    }
}

impl Render for DataTree {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let has_focus = self.focus.is_focused(window);
        let ring = if has_focus && self.position.is_none() {
            cx.theme().ring
        } else {
            cx.theme().transparent
        };
        let tree = cx.entity();
        div()
            .id("data-tree")
            .relative()
            .size_full()
            .min_h_0()
            .border_1()
            .border_color(ring)
            .track_focus(&self.focus)
            .key_context(TREE_CONTEXT)
            .role(Role::Tree)
            .aria_label(self.name.clone())
            .on_action(cx.listener(|this, _: &SelectNext, _, cx| this.step(true, cx)))
            .on_action(cx.listener(|this, _: &SelectPrevious, _, cx| this.step(false, cx)))
            .on_action(cx.listener(|this, _: &Expand, _, cx| this.expand(cx)))
            .on_action(cx.listener(|this, _: &Collapse, _, cx| this.collapse(cx)))
            .on_action(cx.listener(|this, _: &Confirm, _, cx| {
                if !this.toggle(cx) {
                    // The owner of the tree can have a command for a simple value.
                    cx.propagate();
                }
            }))
            .on_action(cx.listener(|this, _: &Copy, window, cx| this.copy_value(window, cx)))
            .on_key_down(cx.listener(Self::press))
            .child(
                uniform_list(
                    "parts",
                    self.rows.len(),
                    cx.processor(move |this, range: Range<usize>, _, cx| {
                        range
                            .map(|position| this.render_row(position, has_focus, cx))
                            .collect()
                    }),
                )
                .track_scroll(&self.scroll)
                .size_full(),
            )
            .child(Scrollbar::vertical(&self.scroll))
            .context_menu(move |menu, _, cx| build_menu(menu, &tree, cx))
    }
}
