//! The list of the keys on the left side.

mod render;

use std::collections::HashSet;

use gpui_kit::{App, Context, KeyDownEvent, Modifiers, ScrollStrategy, Window};
use yorozu_core::{KeyChange, KeyName};

pub use self::render::{EXPIRY_WIDTH, SIZE_WIDTH, kind_mark, shorten};
use super::{
    KeysTab,
    select::{Extent, RowId},
    tree::{self, Row},
};
use crate::{
    format,
    ui::{dialogs::Dialog, elements::copy},
};

/// How the list shows the names.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ListView {
    /// All names in the order of the server.
    #[default]
    List,
    /// The names in groups. A colon separates the levels.
    Tree,
}

/// A row of the list.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ListRow {
    /// A key that the server does not have yet.
    Created(KeyName),
    Read(Row),
}

impl KeysTab {
    /// Creates the rows after a change of the keys or of the view.
    pub(super) fn update_rows(&mut self) {
        let created = self.pending.iter().filter_map(|change| match change {
            KeyChange::Create { name, .. } => Some(ListRow::Created(name.clone())),
            _ => None,
        });
        let mut rows: Vec<ListRow> = created.collect();
        match self.view {
            ListView::List => rows.extend((0..self.scan.keys.len()).map(|index| {
                ListRow::Read(Row::Key {
                    index,
                    start: 0,
                    depth: 0,
                })
            })),
            ListView::Tree => {
                let names = self.scan.keys.iter().map(|key| &key.entry.name);
                let names: Vec<&KeyName> = names.collect();
                rows.extend(
                    tree::rows(&names, &self.open_groups)
                        .into_iter()
                        .map(ListRow::Read),
                );
            }
        }
        self.rows = rows;
        // The user must see every selected row, because a deletion concerns all of them.
        let ids: HashSet<RowId> = self.row_ids().into_iter().collect();
        self.selection.retain(|id| ids.contains(id));
    }

    pub(super) fn set_view(&mut self, view: ListView, cx: &mut Context<Self>) {
        self.view = view;
        self.update_rows();
        cx.notify();
    }

    fn row_id(&self, row: &ListRow) -> RowId {
        match row {
            ListRow::Created(name) => RowId::Key(name.clone()),
            ListRow::Read(Row::Group { prefix, .. }) => RowId::Group(prefix.clone()),
            ListRow::Read(Row::Key { index, .. }) => {
                RowId::Key(self.scan.keys[*index].entry.name.clone())
            }
        }
    }

    fn row_ids(&self) -> Vec<RowId> {
        self.rows.iter().map(|row| self.row_id(row)).collect()
    }

    /// Returns the keys of the selected rows. A group contains the keys that the app read.
    pub(super) fn selected_keys(&self) -> Vec<KeyName> {
        let mut selected = Vec::new();
        let mut known = HashSet::new();
        for row in &self.rows {
            let id = self.row_id(row);
            if !self.selection.contains(&id) {
                continue;
            }
            match id {
                RowId::Key(name) => {
                    if known.insert(name.clone()) {
                        selected.push(name);
                    }
                }
                RowId::Group(prefix) => {
                    let names = self.scan.keys.iter().map(|key| &key.entry.name);
                    for name in names.filter(|name| name.0.starts_with(&prefix)) {
                        if known.insert(name.clone()) {
                            selected.push(name.clone());
                        }
                    }
                }
            }
        }
        selected
    }

    /// Selects a row, and shows its key.
    pub(super) fn select_row(
        &mut self,
        position: usize,
        extent: Extent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(row) = self.rows.get(position) else {
            return;
        };
        let id = self.row_id(row);
        if let (RowId::Key(name), Extent::One) = (&id, extent)
            && !self.open_key(name.clone(), window, cx)
        {
            return;
        }
        let mut selection = std::mem::take(&mut self.selection);
        selection.select(id, extent, || self.row_ids());
        self.selection = selection;
        self.scroll
            .scroll_to_item(position, ScrollStrategy::Nearest);
        cx.notify();
    }

    /// Selects a key if the list shows it.
    pub(super) fn select_name(&mut self, name: &KeyName) {
        let id = RowId::Key(name.clone());
        self.selection.clear();
        if let Some(position) = self.rows.iter().position(|row| self.row_id(row) == id) {
            self.selection.select(id, Extent::One, Vec::new);
            self.scroll
                .scroll_to_item(position, ScrollStrategy::Nearest);
        }
    }

    fn cursor_position(&self) -> Option<usize> {
        let cursor = self.selection.cursor()?;
        self.rows.iter().position(|row| self.row_id(row) == *cursor)
    }

    fn step(&mut self, is_down: bool, extent: Extent, window: &mut Window, cx: &mut Context<Self>) {
        if self.rows.is_empty() {
            return;
        }
        let position = match (self.cursor_position(), is_down) {
            (None, _) => 0,
            (Some(position), true) => (position + 1).min(self.rows.len() - 1),
            (Some(position), false) => position.saturating_sub(1),
        };
        self.select_row(position, extent, window, cx);
    }

    /// Opens or closes a group. Returns `false` for a key.
    fn toggle(&mut self, position: usize, is_open: Option<bool>, cx: &mut Context<Self>) -> bool {
        let Some(ListRow::Read(Row::Group {
            prefix,
            is_open: was_open,
            ..
        })) = self.rows.get(position)
        else {
            return false;
        };
        if is_open == Some(*was_open) {
            return false;
        }
        if *was_open {
            self.open_groups.remove(prefix);
        } else {
            self.open_groups.insert(prefix.clone());
        }
        self.update_rows();
        cx.notify();
        true
    }

    /// Closes the group at the cursor, or moves the cursor to the group around it.
    fn collapse(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(position) = self.cursor_position() else {
            return;
        };
        if self.toggle(position, Some(false), cx) {
            return;
        }
        let depth = |row: &ListRow| match row {
            ListRow::Read(Row::Group { depth, .. } | Row::Key { depth, .. }) => *depth,
            ListRow::Created(_) => 0,
        };
        let own = depth(&self.rows[position]);
        let parent = self.rows[..position]
            .iter()
            .rposition(|row| matches!(row, ListRow::Read(Row::Group { .. })) && depth(row) < own);
        if let Some(parent) = parent {
            self.select_row(parent, Extent::One, window, cx);
        }
    }

    fn confirm(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(position) = self.cursor_position() else {
            return;
        };
        if !self.toggle(position, None, cx) {
            self.focus_value(window, cx);
        }
    }

    /// Handles the keys that have no command.
    fn press(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let (key, modifiers) = (event.keystroke.key.as_str(), event.keystroke.modifiers);
        let extent = match modifiers {
            Modifiers { shift: true, .. } => Extent::Range,
            _ => Extent::One,
        };
        let has_command = modifiers.platform || modifiers.control || modifiers.alt;
        match key {
            "down" | "up" if modifiers.shift && !has_command => {
                self.step(key == "down", extent, window, cx);
            }
            "home" if !has_command => self.select_row(0, extent, window, cx),
            "end" if !has_command => {
                self.select_row(self.rows.len().saturating_sub(1), extent, window, cx);
            }
            "a" if modifiers.platform => {
                self.selection.select_all(self.row_ids());
                cx.notify();
            }
            _ => return,
        }
        cx.stop_propagation();
    }

    /// Copies the names of the selected keys, one in each line.
    fn copy_names(&self, window: &mut Window, cx: &mut App) {
        let names = self.selected_keys();
        if names.is_empty() {
            return;
        }
        let count = names.len();
        let names: Vec<String> = names.iter().map(ToString::to_string).collect();
        let what = if count == 1 {
            "the name".to_owned()
        } else {
            format::count(count, "name")
        };
        copy(names.join("\n"), &what, window, cx);
    }

    /// Marks the selected keys for deletion, or keeps them if all of them have the mark.
    pub(super) fn delete_selected(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let names = self.selected_keys();
        let groups = self.selection.iter().filter_map(|id| match id {
            RowId::Group(prefix) => Some(KeyName(prefix.clone()).to_string()),
            RowId::Key(_) => None,
        });
        let mut groups: Vec<String> = groups.collect();
        let is_deleted = names.iter().all(|name| self.pending.is_deleted(name));
        if groups.is_empty() || is_deleted {
            self.delete_keys(&names, window, cx);
            return;
        }
        groups.sort();
        let count = format::count(names.len(), "key");
        let place = match groups.as_slice() {
            [group] => format!(" that start with {group}"),
            _ => String::new(),
        };
        let explanation = format!(
            "The deletion concerns only the {count}{place} in the list. Keys that Yorozu did \
             not read stay. The server deletes nothing before you review the changes."
        );
        let tab = cx.weak_entity();
        Dialog::new(format!("Delete {count}?"), "Delete")
            .dangerous()
            .confirm(
                explanation,
                move |window, cx| {
                    let _ = tab.update(cx, |tab, cx| tab.delete_keys(&names, window, cx));
                },
                window,
                cx,
            );
    }
}
