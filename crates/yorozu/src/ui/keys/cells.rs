//! The edits of the elements in the grid and in the viewer.

use std::rc::Rc;

use gpui_kit::{
    App, Context, Focusable as _, Window,
    component::menu::{PopupMenu, PopupMenuItem},
};
use yorozu_core::{KeyChange, KeyKind};

use super::{
    KeysTab, bytes,
    edits::{self, Edit},
    elements::{Cell, Element, Source, columns, main_column},
    target::{Field, Target, changed_reason},
    viewer::{Content, NewValue, ViewerEvent},
};
use crate::{
    actions::{DeleteRows, EditCell},
    ui::{
        elements::copy,
        grid::{GridEvent, MenuTarget, RowMark},
    },
};

/// The size of the largest value for the field of a cell, in bytes. The viewer has a larger
/// editor.
const FIELD_BYTES: usize = 1_000;

impl KeysTab {
    pub(super) fn set_grid_menu(&self, cx: &mut Context<Self>) {
        let focus = self.grid.focus_handle(cx);
        let tab = cx.weak_entity();
        self.grid.update(cx, |grid, cx| {
            let menu = Rc::new(
                move |menu: PopupMenu, target: &MenuTarget, _: &mut Window, cx: &mut App| {
                    let can_edit = tab.read_with(cx, |tab, _| tab.can_edit());
                    let can_edit = can_edit.unwrap_or_default();
                    let kind = tab.read_with(cx, |tab, _| tab.open_kind());
                    let is_stream = kind.is_ok_and(|kind| kind == KeyKind::Stream);
                    let is_deleted = target.row_mark == RowMark::Deleted;
                    let deletion = if is_deleted {
                        "Keep the elements"
                    } else {
                        "Delete the elements"
                    };
                    let copied = target.value.to_string();
                    menu.action_context(focus.clone())
                        .menu_with_enable(
                            "Edit the value",
                            Box::new(EditCell),
                            can_edit && !is_deleted && !is_stream,
                        )
                        .item(PopupMenuItem::new("Copy the value").on_click(
                            move |_, window, cx| {
                                let text = copied.clone();
                                copy(text, "the value", window, cx);
                            },
                        ))
                        .separator()
                        .menu_with_enable(deletion, Box::new(DeleteRows), can_edit)
                },
            );
            grid.set_menu(menu, cx);
        });
    }

    pub(super) fn handle_grid(
        &mut self,
        event: &GridEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match event {
            GridEvent::Select => self.follow_cell(window, cx),
            GridEvent::Edit(row, column) => {
                if let Some(row) = self.double_clicked_row((*row, *column)) {
                    self.edit_cell(row, *column, window, cx);
                }
            }
            GridEvent::Accept(step) => {
                let target = self.field.as_ref().map(|field| &field.target);
                let cell = target.and_then(|target| Some((self.row_of(target)?, target.column)));
                let rows: Vec<usize> = cell.iter().map(|(row, _)| *row).collect();
                let rows = self.follow_rows(&rows, Self::accept_field, window, cx);
                let row = rows.and_then(|rows| rows.first().copied());
                if let (Some(row), Some((_, column)), Some(step)) = (row, cell, step) {
                    self.edit_next(row, column, *step, window, cx);
                }
            }
            GridEvent::Cancel => {
                self.field = None;
                self.grid
                    .update(cx, |grid, cx| grid.stop_editing(window, cx));
            }
            GridEvent::Sort(_) | GridEvent::NeedMore | GridEvent::Follow(..) => {}
        }
    }

    /// Shows the content of the selected cell below the grid. The selection can end the edit of
    /// another cell, and the rows can then move.
    fn follow_cell(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let selected = self.grid.read(cx).selected_cell(cx);
        self.follow_click(selected);
        let rows: Vec<usize> = selected.iter().map(|(row, _)| *row).collect();
        let Some(rows) = self.follow_rows(&rows, Self::leave_cell, window, cx) else {
            return;
        };
        if let Some(cell) = selected.filter(|(row, _)| rows.first() != Some(row)) {
            self.remember_click(cell, rows.first().copied());
        }
        if !self.viewer.read(cx).is_editing() {
            self.show_selected(window, cx);
        }
    }

    /// Takes the texts of the editors that do not belong to the selected cell. Returns `false`
    /// if a text is not a value.
    fn leave_cell(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let selected = self.grid.read(cx).selected_cell(cx);
        let field = self.field.as_ref().map(|field| {
            let row = self.row_of(&field.target);
            row.map(|row| (row, field.target.column))
        });
        if field.is_some_and(|field| field != selected) && !self.accept_field(window, cx) {
            return false;
        }
        if self.viewer.read(cx).is_editing() {
            let selected = self.grid.read(cx).selected_cell(cx);
            // The editor belongs to the earlier cell.
            let viewed = self.viewed.as_ref();
            let viewed = viewed.and_then(|target| Some((self.row_of(target)?, target.column)));
            if viewed.is_some() && viewed.map(|(row, _)| row) == selected.map(|(row, _)| row) {
                return true;
            }
            if !self.accept_viewer(window, cx) {
                if let Some((row, column)) = viewed {
                    self.grid
                        .update(cx, |grid, cx| grid.select(row, column, cx));
                }
                return false;
            }
        }
        true
    }

    /// Shows a field for a cell. A long value has its editor below the grid.
    fn edit_cell(
        &mut self,
        row: usize,
        column: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.can_edit() {
            return;
        }
        let rows = self.follow_rows(&[row], Self::settle, window, cx);
        let Some(row) = rows.and_then(|rows| rows.first().copied()) else {
            return;
        };
        let kind = self.open_kind();
        let is_editable = |column: usize| {
            let column = columns(kind).get(column);
            column.is_some_and(|column| column.is_editable)
        };
        let column = if is_editable(column) {
            column
        } else {
            main_column(kind)
        };
        let Some(element) = self.elements.get(row) else {
            return;
        };
        if !is_editable(column) || element.mark == RowMark::Deleted {
            return;
        }
        let text = match &element.cells[column] {
            Cell::Bytes(content) if content.len() > FIELD_BYTES || content.contains(&b'\n') => {
                self.grid
                    .update(cx, |grid, cx| grid.select(row, column, cx));
                self.show_selected(window, cx);
                self.viewer.update(cx, |viewer, cx| viewer.edit(window, cx));
                return;
            }
            Cell::Bytes(content) => bytes::write_line(content),
            cell => cell.text(),
        };
        let target = Target::new(kind, element, column);
        let initial = self
            .grid
            .update(cx, |grid, cx| grid.edit(row, column, text, window, cx));
        self.field = Some(Field { target, initial });
        cx.notify();
    }

    /// Edits the selected cell, or the text or the document of the key.
    pub(super) fn edit_value(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let places = [self.grid.focus_handle(cx), self.viewer.focus_handle(cx)];
        if !places.iter().any(|place| place.is_focused(window)) {
            // The key Return presses the button with the keyboard focus.
            cx.propagate();
            return;
        }
        if columns(self.open_kind()).is_empty() {
            self.viewer.update(cx, |viewer, cx| viewer.edit(window, cx));
        } else if let Some((row, column)) = self.grid.read(cx).selected_cell(cx) {
            self.edit_cell(row, column, window, cx);
        }
    }

    /// Shows a field in the next cell of an element.
    fn edit_next(
        &mut self,
        row: usize,
        column: usize,
        step: isize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let columns = columns(self.open_kind());
        let next = column.checked_add_signed(step);
        let is_editable = |next: &usize| columns.get(*next).is_some_and(|next| next.is_editable);
        if let Some(next) = next.filter(is_editable) {
            self.edit_cell(row, next, window, cx);
        }
    }

    pub(super) fn field_is_changed(&self, cx: &App) -> bool {
        let text = self.grid.read(cx).field_text(cx);
        let field = self.field.as_ref();
        field.is_some_and(|field| text.is_some_and(|text| text != field.initial))
    }

    /// Takes the value of the field. Returns `false` if the value is not possible.
    fn accept_field(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let Some(field) = self.field.clone() else {
            return true;
        };
        let text = self.grid.read(cx).field_text(cx);
        if let Some(text) = text.filter(|_| self.field_is_changed(cx)) {
            let result = bytes::read(&text).and_then(|value| self.set_cell(&field.target, value));
            if let Err(problem) = result {
                self.grid
                    .update(cx, |grid, cx| grid.reject(problem, window, cx));
                return false;
            }
        }
        self.field = None;
        self.grid
            .update(cx, |grid, cx| grid.stop_editing(window, cx));
        self.show_changes(window, cx);
        true
    }

    /// Collects the change of an element. The filter can hide another element with the same
    /// name, so the function examines all elements that the app read.
    fn set_cell(&mut self, target: &Target, value: Vec<u8>) -> Result<(), String> {
        let kind = self.open_kind();
        let Some(name) = self.open.as_ref().map(|open| open.name.clone()) else {
            return Ok(());
        };
        let elements = self.all_elements();
        let row = target.find(kind, &elements);
        let row = row.ok_or_else(|| changed_reason("element"))?;
        let edit = edits::edit(&name, kind, &elements, row, target.column, value.clone())?;
        edits::perform(vec![edit], &name, &mut self.pending);
        self.remember_edit(elements[row].clone(), target.column, value);
        Ok(())
    }

    pub(super) fn handle_viewer(
        &mut self,
        event: ViewerEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match event {
            ViewerEvent::Accept => {
                self.accept_viewer(window, cx);
            }
            ViewerEvent::Edit => {
                if self.settle(window, cx) {
                    self.viewer.update(cx, |viewer, cx| viewer.edit(window, cx));
                }
            }
            ViewerEvent::Save => self.save_value(window, cx),
        }
    }

    /// Takes the text of the editor below the grid. Returns `false` if the text is not a
    /// value, or if its element changed. The editor keeps the text in both cases.
    fn accept_viewer(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if !self.viewer.read(cx).is_editing() {
            return true;
        }
        let result = self.viewer.update(cx, |viewer, cx| viewer.value(cx));
        let Ok(value) = result else {
            return false;
        };
        if let Some(value) = value {
            if self.update_loss(cx) {
                return false;
            }
            if let Err(problem) = self.set_value(value, cx) {
                self.viewer
                    .update(cx, |viewer, cx| viewer.reject(problem, cx));
                return false;
            }
        }
        self.viewer
            .update(cx, |viewer, cx| viewer.cancel(window, cx));
        self.show_changes(window, cx);
        true
    }

    fn set_value(&mut self, value: NewValue, cx: &App) -> Result<(), String> {
        let name = self.open.as_ref().map(|open| open.name.clone());
        let shown = self.viewer.read(cx).shown();
        let earlier = shown.map(|shown| shown.content.clone());
        let (Some(name), Some(earlier)) = (name, earlier) else {
            return Ok(());
        };
        let change = match (self.viewed.clone(), earlier, value) {
            (Some(target), _, NewValue::Bytes(value)) => return self.set_cell(&target, value),
            (None, Content::Bytes(before), NewValue::Bytes(after)) => KeyChange::SetText {
                name,
                before: before.to_vec(),
                after,
            },
            (None, Content::Json(before), NewValue::Json(after)) => KeyChange::SetJson {
                name,
                before: (*before).clone(),
                after,
            },
            _ => return Ok(()),
        };
        self.pending.add(change);
        Ok(())
    }
}

impl KeysTab {
    /// Takes the texts of the open editors before the tab shows something else. Returns
    /// `false` if a text is not a value.
    pub(super) fn settle(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let is_settled = self.accept_field(window, cx) && self.accept_viewer(window, cx);
        if !is_settled {
            let (title, text) = match self.viewer.read(cx).loss().cloned() {
                Some(reason) => ("Cannot change the value", reason),
                None => (
                    "The value is not complete",
                    "Correct the value, or close its editor.".into(),
                ),
            };
            self.show_problem(title, text, window, cx);
        }
        is_settled
    }

    /// Closes the open editors without a change.
    pub(super) fn close_editors(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.field = None;
        self.grid
            .update(cx, |grid, cx| grid.stop_editing(window, cx));
        self.viewer
            .update(cx, |viewer, cx| viewer.cancel(window, cx));
    }

    /// Removes the selected elements, or keeps them if all of them have the mark.
    pub(super) fn delete_elements(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.can_edit() {
            return;
        }
        let rows = self.grid.read(cx).selection(cx).map(|(rows, _)| rows);
        let rows = rows.unwrap_or_default();
        let is_marked = |element: &Element| element.mark == RowMark::Deleted;
        // The end of an edit can hide an element, and must not reverse the command.
        let mut elements = rows.iter().filter_map(|row| self.elements.get(*row));
        let is_deleted = elements.all(is_marked);
        let Some(rows) = self.follow_rows(&rows, Self::settle, window, cx) else {
            return;
        };
        let Some(name) = self.open.as_ref().map(|open| open.name.clone()) else {
            return;
        };
        let elements = rows.iter().filter_map(|row| self.elements.get(*row));
        let elements: Vec<_> = elements
            .filter(|element| is_marked(element) == is_deleted)
            .collect();
        if elements.is_empty() {
            return;
        }
        let kind = self.open_kind();
        // The elements that the server does not have disappear.
        let has_added = elements
            .iter()
            .any(|element| element.source != Source::Read);
        let edits: Vec<Edit> = elements
            .into_iter()
            .map(|element| edits::remove(&name, kind, element))
            .collect();
        let created = self.pending.created(&name).map(|(items, _)| items.len());
        if created == Some(edits.len()) {
            let text = "A key needs an element. Delete the key instead.";
            self.show_problem("Cannot delete the last element", text, window, cx);
            return;
        }
        edits::perform(edits, &name, &mut self.pending);
        self.show_changes(window, cx);
        if has_added {
            // An equal element of a list can get the place of a removed one.
            self.grid.update(cx, |grid, cx| grid.clear_selection(cx));
        }
    }
}
