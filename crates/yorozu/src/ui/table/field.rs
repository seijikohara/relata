//! The field that changes one value.
//!
//! The rows around the field can change at any time: the user sorts them, or an
//! answer of the server arrives. The field therefore belongs to a row, not to a
//! position in the grid.

use gpui_kit::{
    AnyElement, App, AppContext as _, Context, Entity, Focusable as _, InteractiveElement as _,
    IntoElement, ParentElement as _, SharedString, Styled as _, Window,
    component::{
        ActiveTheme as _, Sizable as _, StyledExt as _,
        button::{Button, ButtonVariants as _},
        h_flex,
        input::{Textarea, TextareaState},
        v_flex,
    },
    div,
    prelude::FluentBuilder as _,
    px,
};
use yorozu_core::{NewRow, NotEditable, Row, Value};

use super::TableTab;
use crate::{
    actions::{AcceptCell, CancelCell, EditNextCell, EditPreviousCell, LINES_CONTEXT},
    theme::{BODY, CAPTION},
    ui::{elements::readable, grid::RowMark, notices},
};

const LINES_HEIGHT: f32 = 220.;

/// A row of the grid. The new rows follow the rows of the database.
#[derive(Clone, Debug, PartialEq)]
pub(super) enum RowId {
    /// A row of the database, with the values before the changes of the user.
    Stored(Row),
    New(NewRow),
}

/// The open field.
pub(super) struct Field {
    row: RowId,
    column: usize,
    /// The name of the column. The structure of the table can change while the
    /// field is open.
    name: String,
    /// The present position of the row in the grid.
    position: usize,
    /// The first text of the field. A field with this text is not a change.
    initial: SharedString,
    /// The field for a value with several lines. A cell of the grid contains
    /// the field for all other values.
    lines: Option<Lines>,
}

struct Lines {
    input: Entity<TextareaState>,
    problem: Option<SharedString>,
}

/// Returns the text of a value in a field.
fn field_text(value: &Value) -> String {
    match value {
        Value::Null => String::new(),
        value => value.to_string(),
    }
}

/// Returns whether a field with one line would lose a part of the text.
fn needs_lines(text: &str) -> bool {
    text.contains(['\n', '\r', '\t'])
}

impl TableTab {
    /// Returns the cell whose value the open field changes.
    pub fn editing_cell(&self) -> Option<(usize, usize)> {
        let field = self.field.as_ref()?;
        Some((field.position, field.column))
    }

    /// Returns whether the open field has another text than its first one.
    pub(super) fn has_new_text(&self, cx: &App) -> bool {
        self.field.as_ref().is_some_and(|field| {
            let text = match &field.lines {
                Some(lines) => Some(lines.input.read(cx).value()),
                None => self.grid.read(cx).field_text(cx),
            };
            text.is_some_and(|text| text != field.initial)
        })
    }

    /// Returns whether the details of the row contain the open field.
    pub(super) fn edits_lines(&self) -> bool {
        self.field
            .as_ref()
            .is_some_and(|field| field.lines.is_some())
    }

    /// Shows a field with the value of a cell.
    pub(super) fn edit_cell(
        &mut self,
        row: usize,
        column: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.begin_edit(window, cx) {
            return;
        }
        let reason = self
            .changes()
            .and_then(|changes| changes.read_only_reason(column));
        if let Some(reason) = reason {
            notices::inform("The column is read-only", reason.to_string(), window, cx);
            return;
        }
        let Some(content) = self.grid.read(cx).rows(cx).get(row).cloned() else {
            return;
        };
        let (Some(id), Some(description)) = (self.row_id(row), self.content.columns.get(column))
        else {
            return;
        };
        if content.mark == RowMark::Deleted {
            return;
        }
        let name = description.name.clone();
        let text = field_text(&content.values[column]);
        let (initial, lines) = if needs_lines(&text) {
            self.grid
                .update(cx, |grid, cx| grid.select(row, column, cx));
            let input = cx.new(|cx| TextareaState::new(window, cx).default_value(text));
            let initial = input.update(cx, |input, cx| {
                input.focus(window, cx);
                input.value()
            });
            let problem = None;
            (initial, Some(Lines { input, problem }))
        } else {
            let initial = self
                .grid
                .update(cx, |grid, cx| grid.edit(row, column, text, window, cx));
            (initial, None)
        };
        self.field = Some(Field {
            row: id,
            column,
            name,
            position: row,
            initial,
            lines,
        });
        cx.notify();
    }

    /// Edits the selected cell.
    pub(super) fn edit_selected_cell(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.grid.focus_handle(cx).is_focused(window) {
            // The key Return presses the button with the keyboard focus.
            cx.propagate();
            return;
        }
        if let Some((row, column)) = self.grid.read(cx).selected_cell(cx) {
            self.edit_cell(row, column, window, cx);
        }
    }

    /// Accepts a changed text, and closes the field. A wrong text stays in the
    /// field, and the function returns `false`.
    ///
    /// Call the function before an operation that replaces the rows.
    pub(super) fn settle_field(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let Some(mut field) = self.field.take() else {
            return true;
        };
        let text = match &field.lines {
            Some(lines) => Some(lines.input.read(cx).value()),
            None => self.grid.read(cx).field_text(cx),
        };
        let changed = text.filter(|text| *text != field.initial);
        if let Some(text) = changed
            && let Err(problem) = self.accept_text(&field, &text, window, cx)
        {
            let cell = (field.position, field.column);
            match &mut field.lines {
                Some(lines) => {
                    lines.problem = Some(problem);
                    lines.input.update(cx, |input, cx| input.focus(window, cx));
                }
                None => self
                    .grid
                    .update(cx, |grid, cx| grid.reject(problem, window, cx)),
            }
            self.field = Some(field);
            self.select_cell(cell, cx);
            cx.notify();
            return false;
        }
        self.close_field(&field, window, cx);
        true
    }

    /// Adds the text of a field to the changes.
    fn accept_text(
        &mut self,
        field: &Field,
        text: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<(), SharedString> {
        let definition = self
            .changes()
            .and_then(|changes| changes.table().columns.get(field.column))
            .filter(|definition| definition.name == field.name)
            .ok_or_else(|| NotEditable::OtherColumns.to_string())?;
        let value = definition
            .parse(text)
            .map_err(|problem| problem.to_string())?;
        let columns = field.column..field.column + 1;
        self.set_value(vec![field.row.clone()], columns, &value, window, cx)
    }

    /// Selects a cell if another cell has the selection.
    fn select_cell(&self, cell: (usize, usize), cx: &mut Context<Self>) {
        if self.grid.read(cx).selected_cell(cx) != Some(cell) {
            self.grid
                .update(cx, |grid, cx| grid.select(cell.0, cell.1, cx));
        }
    }

    /// Removes a field. If the field had the focus, the grid gets it.
    fn close_field(&self, field: &Field, window: &mut Window, cx: &mut Context<Self>) {
        match &field.lines {
            Some(lines) => {
                if lines.input.focus_handle(cx).is_focused(window) {
                    self.grid.focus_handle(cx).focus(window, cx);
                }
            }
            None => self
                .grid
                .update(cx, |grid, cx| grid.stop_editing(window, cx)),
        }
        cx.notify();
    }

    /// Closes the field, and forgets its text.
    pub(super) fn cancel_field(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(field) = self.field.take() {
            self.close_field(&field, window, cx);
        }
    }

    /// Accepts the field, and edits another column of its row.
    pub(super) fn accept_field(
        &mut self,
        step: Option<isize>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let cell = self.editing_cell();
        if !self.settle_field(window, cx) {
            return;
        }
        if let (Some((row, column)), Some(step)) = (cell, step)
            && let Some(next) = self.next_column(column, step)
        {
            self.edit_cell(row, next, window, cx);
        }
    }

    /// Returns the next column that the user can edit.
    fn next_column(&self, column: usize, step: isize) -> Option<usize> {
        let changes = self.changes()?;
        let mut column = column;
        loop {
            column = column
                .checked_add_signed(step)
                .filter(|column| *column < self.content.columns.len())?;
            if changes.read_only_reason(column).is_none() {
                return Some(column);
            }
        }
    }

    /// Accepts the field after the user selected another cell.
    pub(super) fn leave_field(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let cell = self.editing_cell();
        if cell.is_some() && self.grid.read(cx).selected_cell(cx) != cell {
            self.settle_field(window, cx);
        }
    }

    /// Moves the field to the present position of its row. If the grid does not
    /// show the row any more, the function accepts the field.
    ///
    /// Call the function after the rows of the grid changed.
    pub(super) fn place_field(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(field) = &self.field else {
            return;
        };
        let (old, column) = (field.position, field.column);
        if let Some(position) = self.position_of(&field.row) {
            if position != old {
                if let Some(field) = &mut self.field {
                    field.position = position;
                }
                self.grid
                    .update(cx, |grid, cx| grid.move_field(position, cx));
                self.select_cell((position, column), cx);
            }
            return;
        }
        if !self.settle_field(window, cx) {
            let explanation = "The rows do not contain the row of the open field any more, and \
                               its text was not a valid value.";
            notices::inform("The value does not change", explanation, window, cx);
            self.cancel_field(window, cx);
        }
    }

    /// Returns whether two rows of the database are the same. The rows of a view have no key.
    pub(super) fn is_same_row(&self, first: &Row, second: &Row) -> bool {
        match self.changes() {
            Some(changes) => changes.is_same_row(first, second),
            None => first == second,
        }
    }

    /// Returns the position of a row in the grid.
    pub(super) fn position_of(&self, row: &RowId) -> Option<usize> {
        match row {
            RowId::Stored(row) => {
                let mut rows = self.content.rows.iter();
                rows.position(|other| self.is_same_row(row, other))
            }
            RowId::New(row) => {
                let mut rows = self.changes()?.new_rows();
                let position = rows.position(|(other, _)| other == *row)?;
                Some(self.content.rows.len() + position)
            }
        }
    }

    /// Shows the field for a value with several lines.
    pub(super) fn render_lines(
        &self,
        name: &SharedString,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let lines = self.field.as_ref()?.lines.as_ref()?;
        let theme = cx.theme();
        let red = theme.red;
        let field = v_flex()
            .px_4()
            .pt_3()
            .pb_1()
            .gap_1p5()
            .key_context(LINES_CONTEXT)
            .on_action(cx.listener(|this, _: &AcceptCell, window, cx| {
                this.accept_field(None, window, cx);
            }))
            .on_action(cx.listener(|this, _: &EditNextCell, window, cx| {
                this.accept_field(Some(1), window, cx);
            }))
            .on_action(cx.listener(|this, _: &EditPreviousCell, window, cx| {
                this.accept_field(Some(-1), window, cx);
            }))
            .on_action(cx.listener(|this, _: &CancelCell, window, cx| {
                this.cancel_field(window, cx);
            }))
            .child(
                div()
                    .h_6()
                    .truncate()
                    .text_size(BODY)
                    .font_semibold()
                    .child(readable(name.clone())),
            )
            .child(
                Textarea::new(&lines.input)
                    .h(px(LINES_HEIGHT))
                    .text_size(CAPTION)
                    .aria_label("Value"),
            )
            .when_some(lines.problem.clone(), |this, problem| {
                let problem = readable(problem);
                this.child(div().text_size(CAPTION).text_color(red).child(problem))
            })
            .child(
                h_flex()
                    .justify_end()
                    .gap_2()
                    .child(
                        Button::new("cancel-lines")
                            .ghost()
                            .small()
                            .label("Cancel")
                            .tooltip_with_action(
                                "Close the field without a change",
                                &CancelCell,
                                Some(LINES_CONTEXT),
                            )
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.cancel_field(window, cx);
                            })),
                    )
                    .child(
                        Button::new("accept-lines")
                            .primary()
                            .small()
                            .label("Done")
                            .tooltip_with_action(
                                "Accept the value",
                                &AcceptCell,
                                Some(LINES_CONTEXT),
                            )
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.accept_field(None, window, cx);
                            })),
                    ),
            );
        Some(field.into_any_element())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_text_that_one_line_would_change_needs_several_lines() {
        for text in ["a\nb", "a\r\nb", "a\tb", "\n"] {
            assert!(needs_lines(text), "{text:?}");
        }
        for text in ["", "a b", " a ", "a\\nb"] {
            assert!(!needs_lines(text), "{text:?}");
        }
        assert_eq!(field_text(&Value::Null), "");
    }
}
