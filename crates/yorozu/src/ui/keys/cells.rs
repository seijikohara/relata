//! The edits of the elements in the grid and in the viewer.

use std::rc::Rc;

use gpui_kit::{
    App, Context, Focusable as _, Window,
    component::menu::{PopupMenu, PopupMenuItem},
};
use yorozu_core::{KeyChange, KeyKind, KeyName};

use super::{
    KeysTab, bytes,
    edits::{self, Edit},
    elements::{Cell, columns, main_column},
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
            GridEvent::Edit(row, column) => self.edit_cell(*row, *column, window, cx),
            GridEvent::Accept(step) => {
                let field = self.field;
                if self.accept_field(window, cx)
                    && let (Some((row, column)), Some(step)) = (field, step)
                {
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

    /// Shows the content of the selected cell below the grid.
    fn follow_cell(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let selected = self.grid.read(cx).selected_cell(cx);
        if self.field.is_some() && self.field != selected && !self.accept_field(window, cx) {
            return;
        }
        let row = selected.map(|(row, _)| row);
        let viewed = self.viewed;
        if self.viewer.read(cx).is_editing() {
            // The editor belongs to the earlier cell.
            if row == viewed.map(|(row, _)| row) {
                return;
            }
            if !self.accept_viewer(window, cx) {
                if let Some((row, column)) = viewed {
                    self.grid
                        .update(cx, |grid, cx| grid.select(row, column, cx));
                }
                return;
            }
        }
        self.show_selected(window, cx);
    }

    /// Shows a field for a cell. A long value has its editor below the grid.
    fn edit_cell(
        &mut self,
        row: usize,
        column: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.can_edit() || !self.settle(window, cx) {
            return;
        }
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
        self.field = Some((row, column));
        self.grid
            .update(cx, |grid, cx| grid.edit(row, column, text, window, cx));
        cx.notify();
    }

    /// Edits the selected cell, or the text or the document of the key.
    pub(super) fn edit_value(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if columns(self.open_kind()).is_empty() {
            self.viewer.update(cx, |viewer, cx| viewer.edit(window, cx));
        } else if let Some((row, column)) = self.grid.read(cx).selected_cell(cx) {
            self.edit_cell(row, column, window, cx);
        }
    }

    fn edit_next(
        &mut self,
        row: usize,
        column: usize,
        step: isize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let kind = self.open_kind();
        let next = column.checked_add_signed(step);
        let next = next.filter(|next| {
            columns(kind)
                .get(*next)
                .is_some_and(|next| next.is_editable)
        });
        if let Some(next) = next {
            self.edit_cell(row, next, window, cx);
        }
    }

    /// Returns the text of the cell with the field, in the form of the field.
    fn field_origin(&self) -> Option<String> {
        let (row, column) = self.field?;
        Some(match self.elements.get(row)?.cells.get(column)? {
            Cell::Bytes(content) => bytes::write_line(content),
            cell => cell.text(),
        })
    }

    fn field_is_changed(&self, cx: &App) -> bool {
        let text = self.grid.read(cx).field_text(cx);
        text.is_some_and(|text| self.field_origin().is_some_and(|origin| origin != *text))
    }

    /// Takes the value of the field. Returns `false` if the value is not possible.
    fn accept_field(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let Some((row, column)) = self.field else {
            return true;
        };
        let text = self.grid.read(cx).field_text(cx);
        if let Some(text) = text.filter(|_| self.field_is_changed(cx)) {
            let result = bytes::read(&text).and_then(|value| self.set_cell(row, column, value));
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

    fn set_cell(&mut self, row: usize, column: usize, value: Vec<u8>) -> Result<(), String> {
        let kind = self.open_kind();
        let Some(name) = self.open.as_ref().map(|open| open.name.clone()) else {
            return Ok(());
        };
        let edit = edits::edit(&name, kind, &self.elements, row, column, value)?;
        edits::perform(vec![edit], &name, &mut self.pending);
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
            ViewerEvent::Save => self.save_value(window, cx),
        }
    }

    /// Takes the text of the editor below the grid. Returns `false` if the text is not a
    /// value.
    fn accept_viewer(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if !self.viewer.read(cx).is_editing() {
            return true;
        }
        let earlier = self
            .viewer
            .read(cx)
            .shown()
            .map(|shown| shown.content.clone());
        let result = self
            .viewer
            .update(cx, |viewer, cx| viewer.finish(window, cx));
        let Ok(value) = result else {
            return false;
        };
        let name = self.open.as_ref().map(|open| open.name.clone());
        if let (Some(value), Some(name), Some(earlier)) = (value, name, earlier) {
            let problem = self.set_value(name, earlier, value).err();
            if let Some(problem) = problem {
                self.show_problem("Cannot change the value", problem, window, cx);
            }
        }
        self.show_changes(window, cx);
        true
    }

    fn set_value(
        &mut self,
        name: KeyName,
        earlier: Content,
        value: NewValue,
    ) -> Result<(), String> {
        let change = match (self.open_kind(), earlier, value) {
            (KeyKind::Text, Content::Bytes(before), NewValue::Bytes(after)) => KeyChange::SetText {
                name,
                before: before.to_vec(),
                after,
            },
            (KeyKind::Json, Content::Json(before), NewValue::Json(after)) => KeyChange::SetJson {
                name,
                before: (*before).clone(),
                after,
            },
            (_, _, NewValue::Bytes(value)) => {
                let Some((row, column)) = self.viewed else {
                    return Ok(());
                };
                return self.set_cell(row, column, value);
            }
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
            let text = "Correct the value, or close its editor.";
            self.show_problem("The value is not complete", text, window, cx);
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
        if !self.can_edit() || !self.settle(window, cx) {
            return;
        }
        let Some(name) = self.open.as_ref().map(|open| open.name.clone()) else {
            return;
        };
        let Some((rows, _)) = self.grid.read(cx).selection(cx) else {
            return;
        };
        let elements = rows.iter().filter_map(|row| self.elements.get(*row));
        let elements: Vec<_> = elements.collect();
        let is_deleted = elements
            .iter()
            .all(|element| element.mark == RowMark::Deleted);
        let kind = self.open_kind();
        let edits: Vec<Edit> = elements
            .into_iter()
            .filter(|element| is_deleted || element.mark != RowMark::Deleted)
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
    }
}
