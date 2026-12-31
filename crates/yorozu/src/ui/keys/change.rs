//! The changes that the user collects, and their way to the server.

use std::time::Duration;

use gpui_kit::{App, Context, SharedString, Window};
use yorozu_core::{KeyChange, KeyKind, KeyName};

use super::{
    KeysTab,
    elements::{Cell, Source},
    scan::now,
    value::OpenKey,
};
use crate::{
    format,
    ui::changes::{self, KeyChanges, ReviewEvent},
};

impl KeysTab {
    /// Explains what the user loses if the tab closes now.
    pub fn unfinished_work(&self, cx: &App) -> Option<String> {
        if let Some(work) = &self.work {
            return Some(work.clone());
        }
        if !self.pending.is_empty() {
            let changes = self.describe_changes();
            return Some(format!("{changes}. {}", self.pending.explain()));
        }
        (self.has_new_text || self.field_is_changed(cx))
            .then(|| "The new text of a value. The database does not have it yet.".to_owned())
    }

    /// Describes the number of the changes.
    pub(super) fn describe_changes(&self) -> String {
        let count = format::count(self.pending.len(), "change");
        format!("{count} in database {}", self.place.name())
    }

    /// Returns the commands for the changes.
    pub fn commands(&self) -> Vec<String> {
        let changes = self.pending.ordered();
        let keys = self.store.keys();
        keys.map(|keys| keys.plan(&changes).commands)
            .unwrap_or_default()
    }

    /// Shows the changes that the database does not have yet.
    pub fn review(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.settle(window, cx) || self.pending.is_empty() {
            return;
        }
        let request = changes::Request {
            connections: self.connections.clone(),
            id: self.id.clone(),
            store: self.store.clone(),
            subject: KeyChanges(self.place.clone()),
            changes: self.pending.ordered(),
        };
        let tab = cx.weak_entity();
        changes::open(
            request,
            move |event, window, cx| {
                // The tab can be closed.
                let _ = tab.update(cx, |tab, cx| tab.handle_review(event, window, cx));
            },
            window,
            cx,
        );
    }

    fn handle_review(&mut self, event: ReviewEvent, window: &mut Window, cx: &mut Context<Self>) {
        match event {
            ReviewEvent::Working(work) => self.work = work,
            ReviewEvent::Applied(0) => {
                self.pending.doubt();
                self.read_again(window, cx);
            }
            ReviewEvent::Applied(count) => {
                self.follow_new_names(count);
                self.forget_changes(count, window, cx);
            }
            ReviewEvent::Incomplete(count) => self.forget_changes(count, window, cx),
            ReviewEvent::Reverted => self.read_again(window, cx),
            ReviewEvent::Discarded => self.discard_pending(window, cx),
        }
        cx.notify();
    }

    /// Shows a renamed key under its new name. `count` is the number of the first changes
    /// that the server has.
    fn follow_new_names(&mut self, count: usize) {
        let Some(open) = &mut self.open else {
            return;
        };
        for change in self.pending.ordered().into_iter().take(count) {
            match change {
                KeyChange::Rename { name, to } if name == open.name => open.name = to,
                _ => {}
            }
        }
    }

    /// Removes the first changes of the list, because the server received them.
    fn forget_changes(&mut self, count: usize, window: &mut Window, cx: &mut Context<Self>) {
        self.remember_selection(cx);
        self.pending.applied(count);
        self.read_again(window, cx);
    }

    fn read_again(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.update_rows();
        self.read_keys_again(window, cx);
        self.read_value(true, window, cx);
        self.show_value(window, cx);
    }

    /// Discards the changes that the database does not have yet. The user can undo the
    /// step.
    pub fn discard_pending(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.close_editors(window, cx);
        self.pending.discard();
        self.show_changes(window, cx);
    }

    /// Withdraws or repeats a step.
    pub(super) fn step_changes(
        &mut self,
        is_undo: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.settle(window, cx) {
            return;
        }
        let has_step = if is_undo {
            self.pending.undo()
        } else {
            self.pending.redo()
        };
        if has_step {
            self.show_changes(window, cx);
        }
    }

    /// Draws the list and the value after a change of the collected changes.
    pub(super) fn show_changes(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let is_lost = self.open.as_ref().is_some_and(|open| {
            open.key.is_none()
                && !open.is_gone
                && !open.reading.is_running()
                && self.pending.created(&open.name).is_none()
                && self.scan.key(&open.name).is_none_or(|key| key.is_gone)
        });
        if is_lost {
            // The key existed only in the changes.
            self.close_key(window, cx);
        }
        self.update_rows();
        self.show_value(window, cx);
        cx.notify();
    }

    /// Marks keys for deletion, or keeps them if all of them have the mark.
    pub(super) fn delete_keys(
        &mut self,
        names: &[KeyName],
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let is_open = |name: &KeyName| self.open.as_ref().is_some_and(|open| open.name == *name);
        if names.iter().any(is_open) {
            self.close_editors(window, cx);
        } else if !self.settle(window, cx) {
            // The step can move the changes that the open editor belongs to.
            return;
        }
        if names.iter().all(|name| self.pending.is_deleted(name)) {
            self.pending
                .together(|pending| names.iter().for_each(|name| pending.keep(name)));
        } else {
            let names = names.iter().filter(|name| !self.pending.is_deleted(name));
            let changes: Vec<KeyChange> = names
                .map(|name| KeyChange::Delete { name: name.clone() })
                .collect();
            self.pending.add_all(changes);
        }
        self.show_changes(window, cx);
    }

    /// Marks the open key for deletion, or keeps it.
    pub fn delete_open_key(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(name) = self.open.as_ref().map(|open| open.name.clone()) {
            self.delete_keys(&[name], window, cx);
        }
    }

    /// Explains why a key cannot get a name.
    pub(super) fn name_problem(&self, name: &KeyName) -> Option<SharedString> {
        if name.0.is_empty() {
            return Some("Enter a name.".into());
        }
        let is_known = self.scan.key(name).is_some_and(|key| !key.is_gone);
        if is_known || self.pending.uses(name) {
            return Some("Another key has the name. Enter a different one.".into());
        }
        None
    }

    /// Changes the name of a key.
    pub(super) fn rename(
        &mut self,
        name: KeyName,
        to: KeyName,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // The list shows a new key under its last name.
        let is_created = self.pending.created(&name).is_some();
        let shown = if is_created { to.clone() } else { name.clone() };
        if let Some(open) = self.open.as_mut().filter(|open| open.name == name) {
            open.name = shown.clone();
        }
        self.pending.add(KeyChange::Rename { name, to });
        self.show_changes(window, cx);
        self.select_name(&shown);
    }

    /// Changes the time until the server deletes a key.
    pub(super) fn set_expiry(
        &mut self,
        name: KeyName,
        expires_in: Option<Duration>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let is_created = self.pending.created(&name).is_some();
        let stays = !is_created && self.remaining(&name, now(cx)).is_none();
        if expires_in.is_none() && stays {
            self.pending.keep_expiry(&name);
        } else {
            self.pending.add(KeyChange::SetExpiry { name, expires_in });
        }
        self.show_changes(window, cx);
    }

    /// Adds a key, and shows it.
    pub(super) fn create(
        &mut self,
        change: KeyChange,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let KeyChange::Create { name, .. } = &change else {
            return;
        };
        let name = name.clone();
        let is_open = |open: &OpenKey| open.name == name;
        if self.open.as_ref().is_some_and(is_open) {
            // The right side still shows the end of an earlier key with the name.
            if !self.settle(window, cx) {
                return;
            }
            self.close_key(window, cx);
        }
        self.pending.add(change);
        self.update_rows();
        if self.open_key(name.clone(), window, cx) {
            self.select_name(&name);
        }
        self.show_changes(window, cx);
    }

    /// Adds an element to the open key.
    pub(super) fn add_element(
        &mut self,
        change: KeyChange,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.settle(window, cx) {
            return;
        }
        let is_first = matches!(
            change,
            KeyChange::Push { is_first: true, .. } | KeyChange::AddEntry { .. }
        );
        let name = match &change {
            KeyChange::SetField { field: name, .. }
            | KeyChange::SetMember { member: name, .. }
            | KeyChange::SetScore { member: name, .. } => Some(Cell::Bytes(name.clone())),
            _ => None,
        };
        self.pending.add(change);
        // The filter can hide the new element.
        self.filter
            .update(cx, |filter, cx| filter.set_value("", window, cx));
        self.show_changes(window, cx);
        let elements = self.elements.iter().enumerate();
        let mut added = elements.filter(|(_, element)| element.source != Source::Read);
        let row = match name {
            // The server can have a removed element with the name.
            Some(name) => {
                let mut elements = self.elements.iter();
                elements.position(|element| element.cells.first() == Some(&name))
            }
            None if is_first => added.next().map(|(row, _)| row),
            None => added.next_back().map(|(row, _)| row),
        };
        if let Some(row) = row {
            self.grid.update(cx, |grid, cx| grid.select(row, 0, cx));
        }
    }

    /// Returns the new text of a key that the server has.
    pub(super) fn new_text(&self, name: &KeyName) -> Option<&Vec<u8>> {
        self.pending.of(name).find_map(|(_, change)| match change {
            KeyChange::SetText { after, .. } => Some(after),
            _ => None,
        })
    }

    /// Returns the new document of a key that the server has.
    pub(super) fn new_document(&self, name: &KeyName) -> Option<&yorozu_core::Data> {
        self.pending.of(name).find_map(|(_, change)| match change {
            KeyChange::SetJson { after, .. } => Some(after),
            _ => None,
        })
    }

    /// Returns whether the open key accepts changes of its value.
    pub(super) fn can_edit(&self) -> bool {
        let Some(open) = &self.open else {
            return false;
        };
        !open.is_gone
            && !self.pending.is_deleted(&open.name)
            && !matches!(self.open_kind(), KeyKind::Unknown(_) | KeyKind::Hidden)
    }
}
