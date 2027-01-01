//! The field that changes a value in its cell.

use std::rc::Rc;

use gpui_kit::{Context, Focusable as _, SharedString, Window};
use yorozu_core::{Data, Document, DocumentChange, StoreKind};

use super::{
    DocumentsTab,
    columns::{ADDRESS, Column, has_key_fields},
    documents,
    edits::Origin,
    grid::Row,
    pending::{Key, with_value},
    values,
};
use crate::ui::{elements::copy, grid::RowMark, notices};

/// The number of rows that decide the type of a field without a value.
const EXAMINED_ROWS: usize = 1_000;

/// The open field. It belongs to a document, and not to a position in the table.
pub(super) struct Field {
    pub origin: Origin,
    pub column: Column,
    /// The text without a change of the user.
    pub initial: SharedString,
    /// Whether the user loses a text if the field closes.
    pub is_changed: bool,
}

impl DocumentsTab {
    /// Opens the editor for the selected value.
    pub(super) fn edit_selected(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.grid.focus_handle(cx).is_focused(window) {
            // The key Return presses the button with the keyboard focus.
            cx.propagate();
            return;
        }
        if let Some((row, column)) = self.grid.read(cx).selected_cell(cx) {
            self.edit_cell(row, column, window, cx);
        }
    }

    /// Opens a field in a cell. A value with several lines or with parts opens the text of the
    /// document.
    pub(super) fn edit_cell(
        &mut self,
        row: usize,
        column: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.settle(window, cx) {
            return;
        }
        let grid = self.grid.read(cx);
        let (Some(content), Some(column_of)) =
            (grid.rows(cx).get(row).cloned(), grid.column(column, cx))
        else {
            return;
        };
        if let Some(reason) = self.refusal(&content, Some(&column_of)) {
            notices::inform("Cannot change the value", reason, window, cx);
            return;
        }
        let value = column_of.value(&content.value);
        let Some(text) = values::field_text(value.as_deref()) else {
            self.edit_document(&content.key, window, cx);
            return;
        };
        let initial = self
            .grid
            .update(cx, |grid, cx| grid.edit(row, column, text, window, cx));
        self.field = Some(Field {
            origin: self.origin(&content),
            column: column_of,
            initial,
            is_changed: false,
        });
    }

    /// Follows the text of the open field.
    pub(super) fn follow_field(&mut self, cx: &mut Context<Self>) {
        let text = self.grid.read(cx).field_text(cx);
        if let Some(field) = &mut self.field {
            field.is_changed = text.is_some_and(|text| text != field.initial);
            cx.notify();
        }
    }

    /// Explains why the user cannot change a document, or one of its values.
    pub(super) fn refusal(&self, row: &Row, column: Option<&Column>) -> Option<SharedString> {
        let one = self.words.one;
        if row.mark == RowMark::Deleted {
            return Some(format!("The {one} is in the list of deletions. Keep it first.").into());
        }
        if let Some(reason) = self.change_refusal(&row.key) {
            return Some(reason);
        }
        match column? {
            Column::Id => Some("Neo4j assigns the identifier, so it cannot change.".into()),
            Column::Labels => Some(
                "The labels are not properties. Change them with SET and REMOVE in a console."
                    .into(),
            ),
            Column::From | Column::To => Some(
                "A relationship keeps its two nodes. Add a new relationship, and delete the old \
                 one."
                    .into(),
            ),
            Column::Key(name) | Column::Field(name)
                if !matches!(row.key, Key::New(_)) && self.identifies(column?) =>
            {
                let stored = self.stored(&row.key)?;
                self.identifier_refusal(&stored, name)
            }
            Column::Key(_) | Column::Field(_) => None,
        }
    }

    /// Returns whether a field identifies a document. A search engine has more such fields.
    fn identifies(&self, column: &Column) -> bool {
        let is_address = |name: &str| ADDRESS.contains(&name);
        column.is_key() || (self.store.kind() == StoreKind::Search && is_address(column.title()))
    }

    /// Asks the store why a field that identifies a document cannot change.
    fn identifier_refusal(&self, document: &Document, name: &str) -> Option<SharedString> {
        // A document can have no value for the routing. The store then examines a new one.
        let is_missing = document.value.get(name).is_none();
        let other = is_missing.then(|| Data::text(name));
        let change = DocumentChange::Replace {
            before: document.clone(),
            after: with_value(&document.value, name, other),
        };
        let plan = documents(&self.store).ok()?.plan(&self.place, &[change]);
        plan.err().map(|error| error.to_string().into())
    }

    /// Returns a value of a column that shows the type of the field.
    fn model(&self, origin: &Origin, column: &Column, cx: &gpui_kit::App) -> Option<Data> {
        let rows = self.grid.read(cx).rows(cx).iter().take(EXAMINED_ROWS);
        let others = rows.map(|row| &row.value);
        [&origin.value].into_iter().chain(others).find_map(|value| {
            let value = column.value(value)?;
            let is_model = *value != Data::Null && values::field_text(Some(&value)).is_some();
            is_model.then(|| value.into_owned())
        })
    }

    /// Accepts the text of the field, and closes the field. The function returns `false` and
    /// explains the reason if the text has no value.
    pub(super) fn settle_field(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let Some(field) = &self.field else {
            return true;
        };
        let text = self.grid.read(cx).field_text(cx).unwrap_or_default();
        if text == field.initial {
            self.close_field(window, cx);
            return true;
        }
        let (origin, column) = (field.origin.clone(), field.column.clone());
        let model = self.model(&origin, &column, cx);
        // DynamoDB and Cassandra keep the type of a number without a decimal point.
        let has_floating_type = !has_key_fields(self.store.kind());
        let value = values::read_field(&text, model.as_ref(), has_floating_type);
        let result = value.and_then(|value| {
            let name = column.sort_name().unwrap_or_default();
            self.set_value(&origin, name, Some(value), window, cx)
        });
        match result {
            Ok(()) => {
                self.close_field(window, cx);
                true
            }
            Err(problem) => {
                self.grid
                    .update(cx, |grid, cx| grid.reject(problem, window, cx));
                false
            }
        }
    }

    fn close_field(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.field = None;
        self.grid
            .update(cx, |grid, cx| grid.stop_editing(window, cx));
    }

    /// Accepts the field, and moves to another column.
    pub(super) fn accept_field(
        &mut self,
        step: Option<isize>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let position = self.field_position(cx);
        if !self.settle_field(window, cx) {
            return;
        }
        let Some(((row, column), step)) = position.zip(step) else {
            return;
        };
        let Some(next) = column.checked_add_signed(step) else {
            return;
        };
        let grid = self.grid.read(cx);
        let (Some(content), Some(next_column)) = (grid.rows(cx).get(row), grid.column(next, cx))
        else {
            return;
        };
        let value = next_column.value(&content.value);
        let has_field = values::field_text(value.as_deref()).is_some()
            && self.refusal(content, Some(&next_column)).is_none();
        if has_field {
            self.edit_cell(row, next, window, cx);
        } else {
            self.grid.update(cx, |grid, cx| grid.select(row, next, cx));
        }
    }

    pub(super) fn cancel_field(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.close_field(window, cx);
        cx.notify();
    }

    /// Returns the cell of the field.
    pub(super) fn field_position(&self, cx: &gpui_kit::App) -> Option<(usize, usize)> {
        let field = self.field.as_ref()?;
        let row = self.position(&field.origin.key, cx)?;
        let columns = self.content.columns.list();
        let column = columns
            .iter()
            .position(|column| column.is_same(&field.column))?;
        Some((row, column))
    }

    /// Moves the field to its document and its column after the content of the table changed.
    pub(super) fn place_field(&mut self, cx: &mut Context<Self>) {
        if let Some((row, column)) = self.field_position(cx) {
            self.grid
                .update(cx, |grid, cx| grid.move_field(row, column, cx));
        }
    }

    /// Closes the field if the table does not show its document or its column any more. The
    /// text for a missing document becomes a change. The text for a missing column becomes no
    /// change, because the document has another form now. The user can copy a text that is not
    /// in the list of changes.
    pub(super) fn leave_lost_field(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(field) = &self.field else {
            return;
        };
        if self.field_position(cx).is_some() {
            return;
        }
        let text = self.grid.read(cx).field_text(cx).unwrap_or_default();
        let message = if self.position(&field.origin.key, cx).is_some() {
            if text == field.initial {
                self.cancel_field(window, cx);
                return;
            }
            format!(
                "The table does not show the field “{}” any more. Your text is not in the list of \
                 changes.",
                field.column.title()
            )
        } else {
            if self.settle_field(window, cx) {
                return;
            }
            let problem = self.grid.read(cx).problem(cx).unwrap_or_default();
            format!(
                "The table does not show the {} any more, and the text is not a valid value. \
                 {problem}",
                self.words.one
            )
        };
        self.cancel_field(window, cx);
        let copy = move |window: &mut Window, cx: &mut gpui_kit::App| {
            copy(text.to_string(), "the text", window, cx);
        };
        let command = Some(("Copy the text", Rc::new(copy) as _));
        notices::warn("Yorozu closed the field", message, command, window, cx);
    }
}
