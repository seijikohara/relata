//! The element that an editor or the selection belongs to. The rows can move after every
//! answer of the server, so the number of a row does not identify an element.

use gpui_kit::{App, Context, Focusable as _, SharedString, Window};
use yorozu_core::{KeyItems, KeyKind};

use super::{
    KeysTab,
    elements::{Element, Source},
    value::cell_content,
    viewer::Content,
};
use crate::ui::grid::RowMark;

const UNREAD: &str = "Yorozu did not read the element again. Read more, or cancel the edit.";

/// A cell of an element, with the content at the start of the edit.
#[derive(Clone, Debug)]
pub struct Target {
    kind: KeyKind,
    pub element: Element,
    pub column: usize,
}

/// The field in the grid.
#[derive(Clone, Debug)]
pub struct Field {
    pub target: Target,
    /// The text without a change of the user.
    pub initial: SharedString,
}

/// Returns whether two elements have the same name, or the same position in a list.
fn is_same_place(kind: KeyKind, one: &Element, other: &Element) -> bool {
    let change = |element: &Element| match element.source {
        Source::Pending(position) => Some(position),
        Source::Read | Source::Created(_) => None,
    };
    match kind {
        KeyKind::List => change(one) == change(other) && one.cells.first() == other.cells.first(),
        KeyKind::Stream => one.source == other.source && one.cells.get(1) == other.cells.get(1),
        _ => one.cells.first() == other.cells.first(),
    }
}

/// Returns whether two elements are the same one for the selection. A position in a list
/// identifies an element only with its value.
fn is_same(kind: KeyKind, one: &Element, other: &Element) -> bool {
    is_same_place(kind, one, other) && (kind != KeyKind::List || one.cells == other.cells)
}

impl Target {
    pub fn new(kind: KeyKind, element: &Element, column: usize) -> Self {
        Self {
            kind,
            element: element.clone(),
            column,
        }
    }

    /// Returns whether an element still has the content at the start of the edit.
    fn is(&self, kind: KeyKind, element: &Element) -> bool {
        self.kind == kind
            && element.mark != RowMark::Deleted
            && is_same_place(kind, &self.element, element)
            && self.element.cells == element.cells
    }

    /// Returns the present row of the element. The result is `None` if the element changed
    /// or does not exist any more.
    pub fn find(&self, kind: KeyKind, elements: &[Element]) -> Option<usize> {
        elements.iter().position(|element| self.is(kind, element))
    }
}

/// Explains why an editor has no value to change any more.
pub fn changed_reason(noun: &str) -> String {
    format!(
        "The {noun} changed, or it does not exist any more. Copy your text, and cancel the edit."
    )
}

impl KeysTab {
    /// Returns the element with an open editor.
    fn edited(&self, cx: &App) -> Option<&Target> {
        let field = self.field.as_ref().map(|field| &field.target);
        let is_editing = self.viewer.read(cx).is_editing();
        field.or(self.viewed.as_ref().filter(|_| is_editing))
    }

    /// Returns the row of an element with an open editor.
    pub(super) fn row_of(&self, target: &Target) -> Option<usize> {
        target.find(self.open_kind(), &self.elements)
    }

    /// Reads the rows from the value and from the changes. An element with an open editor
    /// stays, even if it does not contain the text of the filter. Returns the earlier rows.
    pub(super) fn update_elements(&mut self, cx: &App) -> Vec<Element> {
        let mut elements = self.all_elements();
        let filter = self.filter.read(cx).value().trim().to_lowercase();
        if !filter.is_empty() {
            let kind = self.open_kind();
            let edited = self.edited(cx);
            elements.retain(|element| {
                let mut cells = element.cells.iter();
                cells.any(|cell| cell.text().to_lowercase().contains(&filter))
                    || edited.is_some_and(|edited| edited.is(kind, element))
            });
        }
        std::mem::replace(&mut self.elements, elements)
    }

    /// Remembers the selected element in the form that the server has after the changes.
    pub(super) fn remember_selection(&mut self, cx: &App) {
        let row = self.grid.read(cx).selected_cell(cx).map(|(row, _)| row);
        self.applied = row.and_then(|row| Some((row, self.elements.get(row)?.clone())));
    }

    /// Selects the same elements after an answer of the server. The selection disappears
    /// if an element changed its place, because the next command would concern another one.
    pub(super) fn follow_selection(&mut self, mut earlier: Vec<Element>, cx: &mut Context<Self>) {
        let applied = self.applied.take();
        let Some((rows, columns)) = self.grid.read(cx).selection(cx) else {
            return;
        };
        if let Some((row, element)) = applied
            && let Some(earlier) = earlier.get_mut(row)
        {
            *earlier = element;
        }
        let kind = self.open_kind();
        let is_present = |row: &usize| {
            let (earlier, now) = (earlier.get(*row), self.elements.get(*row));
            earlier.is_some_and(|earlier| now.is_some_and(|now| is_same(kind, earlier, now)))
        };
        if rows.iter().all(is_present) {
            return;
        }
        let moved = match rows.as_slice() {
            [row] => earlier.get(*row).and_then(|earlier| {
                let mut elements = self.elements.iter();
                elements.position(|element| is_same(kind, earlier, element))
            }),
            _ => None,
        };
        self.grid.update(cx, |grid, cx| match moved {
            Some(row) => grid.select(row, columns.start, cx),
            None => grid.clear_selection(cx),
        });
    }

    /// Explains why the editor below the grid has no value to change any more.
    fn loss(&self, cx: &App) -> Option<SharedString> {
        let open = self.open.as_ref()?;
        let kind = self.open_kind();
        if let Some(target) = &self.viewed {
            let elements = self.all_elements();
            if target.find(kind, &elements).is_some() {
                return None;
            }
            let is_present = elements
                .iter()
                .any(|element| is_same_place(kind, &target.element, element));
            // A refresh reads only the first part of the value.
            if !open.is_gone && kind == target.kind && open.next.is_some() && !is_present {
                return Some(UNREAD.into());
            }
            return Some(changed_reason("element").into());
        }
        let items = match self.pending.created(&open.name) {
            Some((items, _)) => items,
            None => &open.items,
        };
        let is_same = match (items, &self.viewer.read(cx).shown()?.content) {
            (KeyItems::Text(text), Content::Bytes(before)) => {
                let text = self.new_text(&open.name).unwrap_or(text);
                // The server compares the rest of the text before it changes the value.
                **before == *text || open.next.is_some() && before.starts_with(text)
            }
            (KeyItems::Json(document), Content::Json(before)) => {
                **before == *self.new_document(&open.name).unwrap_or(document)
            }
            _ => false,
        };
        (open.is_gone || !is_same).then(|| changed_reason("value").into())
    }

    /// Looks for the element of the open editor. An unchanged editor closes if its element
    /// changed. A changed text stays, and the user reads why it has no element.
    pub(super) fn follow_editors(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.follow_field(window, cx);
        if !self.viewer.read(cx).is_editing() {
            return;
        }
        let loss = self.loss(cx);
        let is_changed = self.viewer.read(cx).is_changed(cx);
        if loss.is_some() && !is_changed {
            self.viewer
                .update(cx, |viewer, cx| viewer.cancel(window, cx));
            return;
        }
        let is_present = loss.is_none();
        self.viewer
            .update(cx, |viewer, cx| viewer.set_loss(loss, cx));
        if let Some(target) = self.viewed.as_ref().filter(|_| is_present)
            && let Some(row) = self.row_of(target)
        {
            let selected = self.grid.read(cx).selected_cell(cx);
            if selected.map(|(row, _)| row) != Some(row) {
                let column = target.column;
                self.grid
                    .update(cx, |grid, cx| grid.select(row, column, cx));
            }
        }
    }

    /// Moves the field to the present row of its element. The text of a field without an
    /// element moves to the editor below the grid.
    fn follow_field(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(field) = &self.field else {
            return;
        };
        let column = field.target.column;
        if let Some(row) = self.row_of(&field.target) {
            let is_selected = self.grid.read(cx).selected_cell(cx) == Some((row, column));
            self.grid.update(cx, |grid, cx| {
                grid.move_field(row, cx);
                if !is_selected {
                    grid.select(row, column, cx);
                }
            });
            return;
        }
        let text = self.grid.read(cx).field_text(cx);
        let text = text.filter(|_| self.field_is_changed(cx));
        let target = self.field.take().map(|field| field.target);
        self.grid
            .update(cx, |grid, cx| grid.stop_editing(window, cx));
        if let (Some(text), Some(target)) = (text, target) {
            let shown = cell_content(target.kind, &target.element, column, None);
            let has_focus = self.grid.focus_handle(cx).is_focused(window);
            self.viewed = Some(target);
            self.viewer.update(cx, |viewer, cx| {
                viewer.keep_text(shown, text, window, cx);
                if has_focus {
                    viewer.focus_handle(cx).focus(window, cx);
                }
            });
        }
    }

    /// Takes the value of the open editor only for the value that the user saw.
    pub(super) fn update_loss(&mut self, cx: &mut Context<Self>) -> bool {
        let loss = self.loss(cx);
        let is_lost = loss.is_some();
        self.viewer
            .update(cx, |viewer, cx| viewer.set_loss(loss, cx));
        is_lost
    }
}
