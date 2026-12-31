//! The element that an editor or the selection belongs to. The rows can move after every
//! answer of the server, so the number of a row does not identify an element.

use gpui_kit::{App, Context, Focusable as _, SharedString, Window};
use yorozu_core::{KeyItems, KeyKind};

use super::{
    KeysTab,
    elements::{Cell, Element, Source},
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

/// Returns whether two elements are the same one after a step of the user. The server did not
/// move the elements that it has. An added element of a list or of a stream has no name, so
/// only its content identifies it.
fn is_same_here(kind: KeyKind, one: &Element, other: &Element) -> bool {
    let has_name = matches!(kind, KeyKind::Hash | KeyKind::Set | KeyKind::SortedSet);
    let is_read = one.source == Source::Read && other.source == Source::Read;
    is_same_place(kind, one, other) && (has_name || is_read || one.cells == other.cells)
}

/// Who changed the rows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Origin {
    User,
    Server,
}

/// The elements that the tab looks for after the rows move.
#[derive(Debug, Default)]
pub struct Tracking {
    /// The elements of the present command.
    followed: Vec<Element>,
    /// An element before and after the change that the rows do not show yet.
    edited: Option<(Element, Element)>,
    /// The selected element and its column at the time when the server received the changes.
    applied: Option<(Element, usize)>,
    clicked: Option<Clicked>,
}

/// A click that moved the rows, because it ended an edit. The second click of a double click
/// then reaches another element.
#[derive(Debug)]
struct Clicked {
    cell: (usize, usize),
    /// `None` if the element has no row any more.
    element: Option<Element>,
    /// Whether the cell got another click.
    is_second: bool,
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
    fn update_elements(&mut self, cx: &App) -> Vec<Element> {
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
        let cell = self.grid.read(cx).selected_cell(cx);
        self.tracking.applied =
            cell.and_then(|(row, column)| Some((self.elements.get(row)?.clone(), column)));
    }

    /// Remembers the new content of a cell until the grid shows it.
    pub(super) fn remember_edit(&mut self, before: Element, column: usize, value: Vec<u8>) {
        let mut after = before.clone();
        after.cells[column] = Cell::Bytes(value);
        self.tracking.edited = Some((before, after));
    }

    /// Fills the grid from the value and from the changes. The selection stays at its elements.
    /// It disappears if an element has no row any more, because the next command would concern
    /// another one.
    pub(super) fn update_grid(&mut self, origin: Origin, cx: &mut Context<Self>) {
        // The table removes the rows from the selection that do not exist any more.
        let selection = self.grid.read(cx).selection(cx);
        let mut earlier = self.update_elements(cx);
        if let Some((before, after)) = self.tracking.edited.take() {
            let elements = earlier.iter_mut().chain(&mut self.tracking.followed);
            for element in elements.filter(|element| **element == before) {
                element.clone_from(&after);
            }
        }
        self.fill_grid(cx);
        let kind = self.open_kind();
        let (is_same, applied) = match origin {
            Origin::User => (is_same_here as fn(_, &_, &_) -> _, None),
            Origin::Server => (is_same as _, self.tracking.applied.take()),
        };
        let row_of = |element: &Element| {
            let mut elements = self.elements.iter();
            elements.position(|now| is_same(kind, element, now))
        };
        let Some((rows, columns)) = selection else {
            // The rows had no place for a new element until the answer of the server.
            if let Some((element, column)) = applied
                && let Some(row) = row_of(&element)
            {
                self.grid
                    .update(cx, |grid, cx| grid.select(row, column, cx));
            }
            return;
        };
        if let ([row], Some((element, _))) = (rows.as_slice(), applied)
            && let Some(earlier) = earlier.get_mut(*row)
            && is_same_here(kind, earlier, &element)
        {
            *earlier = element;
        }
        let is_present = |row: &usize| {
            let (earlier, now) = (earlier.get(*row), self.elements.get(*row));
            earlier.is_some_and(|earlier| now.is_some_and(|now| is_same(kind, earlier, now)))
        };
        if rows.iter().all(is_present) {
            return;
        }
        let moved = match rows.as_slice() {
            [row] => earlier.get(*row).and_then(row_of),
            _ => None,
        };
        self.grid.update(cx, |grid, cx| match moved {
            Some(row) => grid.select(row, columns.start, cx),
            None => grid.clear_selection(cx),
        });
    }

    /// Takes the text of an editor with a function. Returns the present rows of the elements
    /// that had the rows before, or `None` if the function returns `false`. An element without
    /// a present row is not in the result.
    pub(super) fn follow_rows(
        &mut self,
        rows: &[usize],
        take_text: fn(&mut Self, &mut Window, &mut Context<Self>) -> bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<Vec<usize>> {
        let elements = rows.iter().filter_map(|row| self.elements.get(*row));
        self.tracking.followed = elements.cloned().collect();
        let has_text = take_text(self, window, cx);
        let followed = std::mem::take(&mut self.tracking.followed);
        let rows = followed.iter().filter_map(|element| self.row_here(element));
        has_text.then(|| rows.collect())
    }

    /// Returns the row of an element after a step of the user.
    fn row_here(&self, element: &Element) -> Option<usize> {
        let kind = self.open_kind();
        let mut elements = self.elements.iter();
        elements.position(|now| is_same_here(kind, element, now))
    }

    /// Remembers a click that moved the rows. `row` is the present row of the element that the
    /// user clicked.
    pub(super) fn remember_click(&mut self, cell: (usize, usize), row: Option<usize>) {
        self.tracking.clicked = Some(Clicked {
            cell,
            element: row.and_then(|row| self.elements.get(row).cloned()),
            is_second: false,
        });
    }

    /// Forgets the click that moved the rows, unless the selection belongs to the same double
    /// click.
    pub(super) fn follow_click(&mut self, selected: Option<(usize, usize)>) {
        let Some(mut clicked) = self.tracking.clicked.take() else {
            return;
        };
        let row = clicked.element.as_ref();
        let row = row.and_then(|element| self.row_here(element));
        if selected == Some(clicked.cell) && !clicked.is_second {
            clicked.is_second = true;
        } else if selected.map(|(row, _)| row) != row {
            return;
        }
        self.tracking.clicked = Some(clicked);
    }

    /// Returns the row that a double click concerns. The first click can move the rows.
    pub(super) fn double_clicked_row(&mut self, cell: (usize, usize)) -> Option<usize> {
        let clicked = self.tracking.clicked.take();
        match clicked.filter(|clicked| clicked.is_second && clicked.cell == cell) {
            Some(clicked) => self.row_here(&clicked.element?),
            None => Some(cell.0),
        }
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
