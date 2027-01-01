//! The changes of the user, and their way to the database.

use std::sync::Arc;

use gpui_kit::{Context, Focusable as _, SharedString, Window};
use yorozu_core::{Data, Document, DocumentChange};

use super::{
    DocumentsTab, View,
    aligned::aligned,
    columns::{Column, has_key_fields},
    documents,
    grid::{Body, Row},
    panel::Subject,
    pending::{Change, Key, copy_of, with_value},
};
use crate::ui::{
    changes::{self, DocumentChanges, ReviewEvent},
    grid::RowMark,
    notices,
};

const COPIED_KEY: &str = "Change the key before you apply the changes. The server refuses a second \
                          one with the same key.";

/// A document as the user saw it at the start of an edit. The tab can read the documents again
/// before the edit ends, so the edit keeps the content that the user saw.
#[derive(Clone)]
pub(super) struct Origin {
    pub key: Key,
    /// The content with the earlier changes of the user.
    pub value: Body,
    /// The document in the database, or `None` for a new one.
    pub before: Option<Arc<Document>>,
    /// The names of the values that the server stored in another way than the user wrote them, such
    /// as the parts of the address and the static values of the partition. The list is empty
    /// unless the server stored a new document while its text was open.
    pub server_values: Vec<String>,
}

impl Origin {
    /// Follows a new document that the server has now.
    pub fn follow(&mut self, new: &Data, stored: Arc<Document>) {
        // The server can store a field without a value as the null.
        let filled = |value: Option<&Data>| value.filter(|value| **value != Data::Null).cloned();
        let fields = stored.fields().iter();
        let fields = fields.filter(|(name, value)| filled(Some(value)) != filled(new.get(name)));
        self.server_values = fields.map(|(name, _)| name.clone()).collect();
        self.before = Some(stored);
    }

    /// Puts the values of the server into the text of a new document, unless the user changed
    /// them in the text. The text does not have them, because the user opened it before the server
    /// had the document.
    pub fn with_server_values(&self, mut value: Data) -> Data {
        let (Some(before), Data::Object(fields)) = (&self.before, &mut value) else {
            return value;
        };
        for (position, (name, stored)) in before.fields().iter().enumerate() {
            let written = fields.iter().position(|(other, _)| other == name);
            let opened = self.value.get(name);
            let is_changed = match written.map(|index| &fields[index].1) {
                // The user can remove a null, because the field has no value.
                None => opened.is_some_and(|value| *value != Data::Null),
                own => own != opened,
            };
            if is_changed || !self.server_values.contains(name) {
                continue;
            }
            match written {
                Some(index) => fields[index].1 = stored.clone(),
                None => fields.insert(position.min(fields.len()), (name.clone(), stored.clone())),
            }
        }
        value
    }
}

impl DocumentsTab {
    /// Returns the start of an edit.
    pub(super) fn origin(&self, row: &Row) -> Origin {
        Origin {
            key: row.key.clone(),
            value: row.value.clone(),
            before: self.stored(&row.key),
            server_values: Vec::new(),
        }
    }

    /// Accepts the open field and the open text. The function returns `false` if one of them is
    /// not valid. The user sees the reason, and the caller stops its command.
    pub(super) fn settle(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        self.settle_field(window, cx) && self.settle_editor(window, cx)
    }

    /// Accepts the editors of the earlier selection after the user selected another cell. An
    /// editor with a wrong text gets the selection again.
    pub(super) fn leave_editors(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let selected = self.grid.read(cx).selected_cell(cx);
        if let Some(position) = self.field_position(cx)
            && selected != Some(position)
            && !self.settle_field(window, cx)
        {
            let (row, column) = position;
            self.grid
                .update(cx, |grid, cx| grid.select(row, column, cx));
            return;
        }
        let Some(Subject::Row(origin)) = self.panel.subject() else {
            return;
        };
        let Some(row) = self.position(&origin.key, cx) else {
            return;
        };
        if selected.is_some_and(|(selected, _)| selected != row) && !self.settle_editor(window, cx)
        {
            let column = selected.map_or(0, |(_, column)| column);
            self.grid
                .update(cx, |grid, cx| grid.select(row, column, cx));
        }
    }

    /// Returns the document in the database, as the user saw it.
    pub(super) fn stored(&self, key: &Key) -> Option<Arc<Document>> {
        match self.pending.get(key) {
            Some(Change::Updated { before, .. } | Change::Deleted { before }) => {
                Some(before.clone())
            }
            Some(Change::Added { .. }) => None,
            None => {
                let mut stored = self.content.documents.iter();
                let stored = stored.find(|stored| stored.key == *key)?;
                Some(stored.document.clone())
            }
        }
    }

    /// Adds changes to the list of the tab, if the place accepts them.
    ///
    /// # Errors
    ///
    /// Returns the reason if the place does not accept one of the changes.
    fn propose(&mut self, changes: Vec<Change>, cx: &mut Context<Self>) -> Result<(), String> {
        let is_effective = |change: &&Change| match change {
            Change::Updated { before, after } => before.value != **after,
            _ => true,
        };
        let requests: Vec<DocumentChange> = changes
            .iter()
            .filter(is_effective)
            .map(Change::to_request)
            .collect();
        documents(&self.store)
            .and_then(|all| all.plan(&self.place, &requests))
            .map_err(|error| error.to_string())?;
        self.pending.put(changes);
        self.show_content(cx);
        Ok(())
    }

    /// Returns the content that the user reviews and that the database gets. A new document
    /// can get its identifier here.
    fn settled(&self, value: Data, is_new: bool) -> Result<Data, String> {
        documents(&self.store)
            .and_then(|all| all.settle(value, is_new))
            .map_err(|error| error.to_string())
    }

    /// Replaces the content of a document. The user learns whether the document changed after
    /// the start of the edit.
    ///
    /// # Errors
    ///
    /// Returns the reason if the place does not accept the content.
    pub(super) fn replace(
        &mut self,
        origin: &Origin,
        value: Data,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<(), String> {
        let value = self.settled(value, matches!(origin.key, Key::New(_)))?;
        let value = Arc::new(match &origin.before {
            Some(before) => aligned(&self.store, &self.place, before, value),
            None => value,
        });
        let change = match (&origin.key, &origin.before) {
            (Key::New(number), _) => Change::Added {
                number: *number,
                value,
            },
            (_, Some(before)) => Change::Updated {
                before: before.clone(),
                after: value,
            },
            (_, None) => {
                return Err(format!(
                    "The {} is not in the table any more.",
                    self.words.one
                ));
            }
        };
        let news = self.news(origin);
        self.propose(vec![change], cx)?;
        if let Some((title, message)) = news
            && self.pending.get(&origin.key).is_some()
        {
            notices::warn(title, message, None, window, cx);
        }
        Ok(())
    }

    /// Explains what happened to a document after the start of an edit.
    fn news(&self, origin: &Origin) -> Option<(String, &'static str)> {
        let before = origin.before.as_ref()?;
        let one = self.words.one;
        match self.stored(&origin.key) {
            Some(present) if present.value == before.value => None,
            Some(_) => Some((
                format!("The {one} changed after you opened it"),
                "Your change starts from the earlier content. The server refuses the change if \
                 another user changed the same fields.",
            )),
            None => Some((
                format!("The table does not show the {one} any more"),
                "Your change is in the list. Select “Review…” to see it.",
            )),
        }
    }

    /// Replaces one value of a document. `None` removes the field.
    ///
    /// # Errors
    ///
    /// Returns the reason if the place does not accept the value.
    pub(super) fn set_value(
        &mut self,
        origin: &Origin,
        name: &str,
        value: Option<Data>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<(), String> {
        let value = with_value(&origin.value, name, value);
        self.replace(origin, value, window, cx)
    }

    /// Adds new documents, and selects the first one.
    ///
    /// # Errors
    ///
    /// Returns the reason if the place does not accept the documents.
    pub(super) fn add(
        &mut self,
        values: Vec<Data>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<(), String> {
        let mut changes = Vec::new();
        for value in values {
            changes.push(Change::Added {
                number: self.pending.take_number(),
                value: Arc::new(self.settled(value, true)?),
            });
        }
        let first = changes.first().map(Change::key);
        self.propose(changes, cx)?;
        if let Some(row) = first.and_then(|key| self.position(&key, cx)) {
            self.grid.update(cx, |grid, cx| grid.select(row, 0, cx));
            self.grid.focus_handle(cx).focus(window, cx);
            self.update_panel(cx);
        }
        Ok(())
    }

    fn selected_rows(&self, cx: &Context<Self>) -> Vec<Row> {
        let grid = self.grid.read(cx);
        let rows = grid.rows(cx);
        let selection = grid.selection(cx).map(|(selected, _)| selected);
        let selected = selection.into_iter().flatten();
        selected.filter_map(|row| rows.get(row).cloned()).collect()
    }

    /// Opens the text of a new document.
    pub fn insert(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(reason) = self.refusals.insert.clone() {
            let title = format!("Cannot add {}", self.words.an);
            notices::inform(title, reason, window, cx);
        } else if self.settle(window, cx) {
            self.view = View::Documents;
            let blank = self.blank();
            self.open_editor(Subject::New, &blank, window, cx);
        }
    }

    /// Adds a copy of each selected document. The user writes the key of a copy if the database
    /// does not assign one.
    pub(super) fn duplicate_rows(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.settle(window, cx) {
            return;
        }
        let keeps_key = has_key_fields(self.store.kind());
        let rows = self.selected_rows(cx);
        if rows.is_empty() {
            return;
        }
        let copy = |row: &Row| match keeps_key {
            // The rows of a partition can share a value, which the copy must not change.
            true => documents(&self.store)
                .map(|all| all.copy(&self.place, &row.value))
                .map_err(|error| error.to_string()),
            false => Ok(copy_of(&row.value)),
        };
        let copies: Result<Vec<Data>, String> = rows.iter().map(copy).collect();
        match copies.and_then(|copies| self.add(copies, window, cx)) {
            Ok(()) if keeps_key => {
                let title = format!("Each new {} has the key of its original", self.words.one);
                notices::inform(title, COPIED_KEY, window, cx);
            }
            Ok(()) => {}
            Err(reason) => {
                let title = format!("Cannot copy the {}s", self.words.one);
                notices::inform(title, reason, window, cx);
            }
        }
    }

    /// Deletes the selected documents. If all of them are in the list of deletions, the function
    /// keeps them.
    pub(super) fn delete_rows(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.settle(window, cx) {
            return;
        }
        let rows = self.selected_rows(cx);
        if rows.is_empty() {
            return;
        }
        let (new, stored): (Vec<Row>, Vec<Row>) =
            rows.into_iter().partition(|row| row.mark == RowMark::Added);
        let keys = |rows: &[Row]| rows.iter().map(|row| row.key.clone()).collect::<Vec<_>>();
        let is_kept = !stored.is_empty() && stored.iter().all(|row| row.mark == RowMark::Deleted);
        if is_kept || stored.is_empty() {
            let removed = [keys(&new), keys(&stored)].concat();
            self.pending.remove(&removed);
            self.show_content(cx);
            return;
        }
        let mut refusals = stored.iter().map(|row| self.change_refusal(&row.key));
        if let Some(reason) = refusals.find_map(|refusal| refusal) {
            let title = format!("Cannot delete the {}s", self.words.one);
            notices::inform(title, reason, window, cx);
            return;
        }
        let deletions = keys(&stored)
            .iter()
            .filter_map(|key| self.stored(key))
            .map(|before| Change::Deleted { before })
            .collect();
        match self.propose(deletions, cx) {
            Ok(()) if !new.is_empty() => {
                self.pending.remove(&keys(&new));
                self.show_content(cx);
            }
            Ok(()) => {}
            Err(reason) => {
                let title = format!("Cannot delete the {}s", self.words.one);
                notices::inform(title, reason, window, cx);
            }
        }
    }

    /// Returns whether a value of a column can be null. A part of a key always has a value.
    pub(super) fn accepts_null(&self, column: &Column) -> bool {
        !(has_key_fields(self.store.kind()) && column.is_key())
    }

    /// Replaces the selected values with `null`. Neo4j has no such value, so a property
    /// disappears.
    pub(super) fn set_null(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.settle(window, cx) {
            return;
        }
        let Some((_, columns)) = self.grid.read(cx).selection(cx) else {
            return;
        };
        let grid = self.grid.read(cx);
        let columns: Vec<_> = columns.filter_map(|index| grid.column(index, cx)).collect();
        let null = (!self.is_graph()).then_some(Data::Null);
        let result = self.selected_rows(cx).into_iter().try_fold(
            Vec::new(),
            |mut changes, row| -> Result<_, SharedString> {
                let mut value = (*row.value).clone();
                for column in &columns {
                    if let Some(reason) = self.refusal(&row, Some(column)) {
                        return Err(reason);
                    }
                    if !self.accepts_null(column) {
                        return Err(format!("The key of {} needs a value.", self.words.an).into());
                    }
                    let name = column.sort_name().unwrap_or_default();
                    value = with_value(&value, name, null.clone());
                }
                let after = Arc::new(value);
                changes.push(match &row.key {
                    Key::New(number) => Change::Added {
                        number: *number,
                        value: after,
                    },
                    key => match self.stored(key) {
                        Some(before) => Change::Updated { before, after },
                        None => return Ok(changes),
                    },
                });
                Ok(changes)
            },
        );
        let result =
            result.and_then(|changes| self.propose(changes, cx).map_err(SharedString::from));
        if let Err(reason) = result {
            notices::inform("Cannot change the value", reason, window, cx);
        }
    }

    /// Goes to the state before or after a change of the user.
    pub(super) fn step(&mut self, is_back: bool, window: &mut Window, cx: &mut Context<Self>) {
        if !self.settle(window, cx) {
            return;
        }
        let has_step = if is_back {
            self.pending.undo()
        } else {
            self.pending.redo()
        };
        if has_step {
            self.show_content(cx);
        }
    }

    /// Discards the changes that the database does not have yet.
    pub fn discard_pending(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.cancel_field(window, cx);
        self.close_editor(window, cx);
        if !self.pending.is_empty() {
            self.pending.clear();
            self.show_content(cx);
        }
    }

    /// Shows the changes that the database does not have yet.
    pub fn review(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.writing.is_some() || !self.settle(window, cx) {
            return;
        }
        let changes = self.pending.changes().iter().map(Change::to_request);
        let request = changes::Request {
            connections: self.connections.clone(),
            id: self.id.clone(),
            store: self.store.clone(),
            subject: DocumentChanges(self.place.clone()),
            changes: changes.collect(),
        };
        let tab = cx.weak_entity();
        let report = move |event, window: &mut Window, cx: &mut gpui_kit::App| {
            // The tab can be closed.
            let _ = tab.update(cx, |tab, cx| tab.handle_review(event, window, cx));
        };
        changes::open(request, report, window, cx);
    }

    fn handle_review(&mut self, event: ReviewEvent, window: &mut Window, cx: &mut Context<Self>) {
        match event {
            ReviewEvent::Working(work) => {
                if work.is_some() {
                    self.remember_earlier();
                }
                self.writing = work.map(SharedString::from);
            }
            ReviewEvent::Applied(0) => {
                self.pending.doubt();
                self.content.is_outdated = true;
                self.reload(window, cx);
            }
            // The server can have a part of an incomplete change, so the user decides again after
            // the table shows the present content.
            ReviewEvent::Applied(count) | ReviewEvent::Incomplete(count) => {
                self.pending.forget(count);
                self.show_content(cx);
                self.reload(window, cx);
            }
            ReviewEvent::Reverted => self.reload(window, cx),
            ReviewEvent::Discarded => self.discard_pending(window, cx),
        }
        cx.notify();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn data(text: &str) -> Data {
        Data::parse(text).unwrap()
    }

    /// Opens the text of a new document, and edits it after the server has the document.
    fn edit(opened: &str, stored: &str, text: &str) -> Data {
        let new = data(opened);
        let mut origin = Origin {
            key: Key::New(1),
            value: Body::Changed(new.clone().into()),
            before: None,
            server_values: Vec::new(),
        };
        let stored = Document {
            id: data("1"),
            value: data(stored),
            version: None,
        };
        origin.follow(&new, stored.into());
        origin.with_server_values(data(text))
    }

    #[test]
    fn a_text_gets_the_values_of_the_server() {
        const STORED: &str = r#"{"id": 1, "city": "Osaka", "note": null, "name": "Books"}"#;
        for (opened, text, edited) in [
            (
                r#"{"id": 1, "note": null, "name": "Books"}"#,
                r#"{"id": 1, "note": null, "name": "Maps"}"#,
                r#"{"id": 1, "city": "Osaka", "note": null, "name": "Maps"}"#,
            ),
            // The user removed a field and a null.
            (
                r#"{"id": 1, "note": null, "name": "Books"}"#,
                r#"{"id": 1}"#,
                r#"{"id": 1, "city": "Osaka"}"#,
            ),
            // The user wrote another value.
            (
                r#"{"id": 1, "name": "Books"}"#,
                r#"{"id": 1, "name": "Books", "city": "Nara"}"#,
                r#"{"id": 1, "name": "Books", "city": "Nara"}"#,
            ),
            (
                r#"{"id": 1, "name": "Books"}"#,
                r#"{"id": 1, "name": "Books", "city": null}"#,
                r#"{"id": 1, "name": "Books", "city": null}"#,
            ),
            // The null of the new document was no value.
            (
                r#"{"id": 1, "city": null, "name": "Books"}"#,
                r#"{"id": 1, "city": null, "name": "Maps"}"#,
                r#"{"id": 1, "city": "Osaka", "name": "Maps"}"#,
            ),
            (
                r#"{"id": 1, "city": null, "name": "Books"}"#,
                r#"{"id": 1}"#,
                r#"{"id": 1, "city": "Osaka"}"#,
            ),
            (
                r#"{"id": 1, "city": null, "name": "Books"}"#,
                r#"{"id": 1, "city": "Nara"}"#,
                r#"{"id": 1, "city": "Nara"}"#,
            ),
        ] {
            assert_eq!(edit(opened, STORED, text), data(edited), "{text}");
        }
    }

    #[test]
    fn a_text_gets_the_values_that_the_server_changed() {
        const OPENED: &str = r#"{"_index": "old", "_id": "a", "path": "/", "time": 1}"#;
        const STORED: &str = r#"{"_index": "new", "_id": "a", "path": "/", "time": 2}"#;
        for (text, edited) in [
            (OPENED, STORED),
            (
                r#"{"_index": "old", "_id": "a", "path": "/help", "time": 3}"#,
                r#"{"_index": "new", "_id": "a", "path": "/help", "time": 3}"#,
            ),
            // The user removed the values of the server and another one.
            (r#"{"_id": "a"}"#, r#"{"_id": "a"}"#),
            (
                r#"{"_index": "other", "_id": "a"}"#,
                r#"{"_index": "other", "_id": "a"}"#,
            ),
        ] {
            assert_eq!(edit(OPENED, STORED, text), data(edited), "{text}");
        }
    }

    /// The text of a document that the server had before contains the earlier changes of the user.
    #[test]
    fn a_text_keeps_the_earlier_changes() {
        let stored = Document {
            id: data("1"),
            value: data(r#"{"id": 1, "name": "Books", "city": "Osaka"}"#),
            version: None,
        };
        let origin = Origin {
            key: Key::New(1),
            value: Body::Changed(data(r#"{"id": 1, "name": "Maps"}"#).into()),
            before: Some(stored.into()),
            server_values: Vec::new(),
        };
        let text = data(r#"{"id": 1, "name": "Maps", "note": "a"}"#);
        assert_eq!(origin.with_server_values(text.clone()), text);
    }
}
