//! The value of the key on the right side.

use std::{
    sync::Arc,
    time::{Duration, Instant},
};

use gpui_kit::{AppContext as _, Context, Focusable as _, SharedString, Window};
use yorozu_core::{Control, Error, KeyContent, KeyItems, KeyKind, KeyName, Mark, Value};

use super::{
    KeysTab, Reading,
    elements::{Cell, Element, Known, changed, columns, created, document, main_column},
    failure,
    scan::{Key, keys, now},
    target::Target,
    viewer::{Content, Shown},
};
use crate::ui::{
    grid::{GridColumn, GridRow, RowMark},
    notices,
};

/// The key on the right side.
pub struct OpenKey {
    pub name: KeyName,
    /// `None` before the first answer, and for a key that the server does not have yet.
    pub key: Option<Key>,
    /// The elements that the app read.
    pub items: KeyItems,
    pub next: Option<Mark>,
    pub reading: Reading,
    /// Whether the server does not have the key any more.
    pub is_gone: bool,
    /// Whether the app read the value at the end of its time. The clock of the server can
    /// differ, and a stop or a failure stays on the screen until the user reads again.
    is_end_read: bool,
    /// The number of the last request. An answer to an earlier one is too old.
    request: u64,
}

impl OpenKey {
    /// Returns the time until the server deletes the key.
    pub fn remaining(&self, now: Instant) -> Option<Duration> {
        self.key.as_ref()?.remaining(now)
    }
}

/// Reads a part of a value. The function returns `None` for a missing key.
type Answer = Result<Option<KeyContent>, Error>;

impl KeysTab {
    /// Shows a key. Returns `false` if the open editor contains a text that is not a value.
    pub(super) fn open_key(
        &mut self,
        name: KeyName,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if self.open.as_ref().is_some_and(|open| open.name == name) {
            return true;
        }
        if !self.settle(window, cx) {
            return false;
        }
        let request = self.close_key(window, cx);
        self.open = Some(OpenKey {
            name,
            key: None,
            items: KeyItems::Unknown,
            next: None,
            reading: Reading::Done,
            is_gone: false,
            is_end_read: false,
            request,
        });
        self.read_value(true, window, cx);
        self.show_value(window, cx);
        true
    }

    /// Removes the key from the right side. Returns the number of the last request.
    pub(super) fn close_key(&mut self, window: &mut Window, cx: &mut Context<Self>) -> u64 {
        let request = self.open.take().map_or(0, |open| {
            open.reading.stop();
            open.request
        });
        self.viewed = None;
        self.field = None;
        self.applied = None;
        self.elements = Vec::new();
        // The next key has no selected cell.
        self.grid.update(cx, |grid, cx| {
            grid.set_content(Vec::new(), Vec::new(), false, cx);
        });
        self.filter
            .update(cx, |filter, cx| filter.set_value("", window, cx));
        self.viewer
            .update(cx, |viewer, cx| viewer.show(None, window, cx));
        cx.notify();
        request
    }

    /// Returns whether the server does not have the key yet.
    pub(super) fn is_created(&self) -> bool {
        let open = self.open.as_ref();
        open.is_some_and(|open| self.pending.created(&open.name).is_some())
    }

    /// Reads the first part of the value again, or the next part.
    pub(super) fn read_value(
        &mut self,
        is_first: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.is_created() {
            return;
        }
        let Some(open) = &mut self.open else {
            return;
        };
        let after = open.next.clone().filter(|_| !is_first);
        if !is_first && (after.is_none() || open.reading.is_running()) {
            return;
        }
        open.reading.stop();
        open.request += 1;
        let (request, name, control) = (open.request, open.name.clone(), Control::default());
        open.reading = if is_first {
            Reading::First(control.clone())
        } else {
            Reading::More(control.clone())
        };
        let (store, place) = (self.store.clone(), self.place.clone());
        let answer = cx.background_spawn({
            let name = name.clone();
            async move { keys(&store)?.read(&place, &name, after.as_ref(), &control) }
        });
        cx.spawn_in(window, async move |this, cx| {
            let answer = answer.await;
            // The tab can be closed.
            let _ = this.update_in(cx, |this, window, cx| {
                let is_present = this
                    .open
                    .as_ref()
                    .is_some_and(|open| open.request == request && open.name == name);
                if is_present {
                    this.receive_value(is_first, answer, window, cx);
                }
            });
        })
        .detach();
        cx.notify();
    }

    /// Continues with the elements that the app did not read yet.
    pub fn read_more_elements(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.read_value(false, window, cx);
    }

    pub fn stop_elements(&self) {
        if let Some(open) = &self.open {
            open.reading.stop();
        }
    }

    fn receive_value(
        &mut self,
        is_first: bool,
        answer: Answer,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let now = now(cx);
        let Some(open) = &mut self.open else {
            return;
        };
        match answer {
            Ok(None) => {
                open.is_gone = true;
                open.reading = Reading::Done;
                open.next = None;
                if let Some(key) = self.scan.key_mut(&open.name) {
                    key.is_gone = true;
                }
            }
            Ok(Some(content)) => {
                let key = Key::new(content.entry, now);
                let mut known = Known::new(&open.items);
                if is_first {
                    open.items = content.items;
                } else if known.append(&mut open.items, content.items).is_err() {
                    // Another client replaced the key with another type.
                    self.read_value(true, window, cx);
                    return;
                }
                open.next = content.next;
                open.is_gone = false;
                // Another time has its own end.
                open.is_end_read &= key.remaining(now).is_some_and(|time| time.is_zero());
                open.reading = Reading::Done;
                if let Some(old) = self.scan.key_mut(&open.name) {
                    *old = key.clone();
                }
                open.key = Some(key);
            }
            // The mark of the next part belongs to an earlier value.
            Err(Error::Conflict(_)) if !is_first => {
                self.read_value(true, window, cx);
                return;
            }
            Err(error) => open.reading = failure(&error),
        }
        cx.notify();
        let earlier = self.update_elements(cx);
        self.fill_grid(cx);
        self.follow_selection(earlier, cx);
        self.show_elements(window, cx);
    }

    /// Returns the type of the open key.
    pub(super) fn open_kind(&self) -> KeyKind {
        let Some(open) = &self.open else {
            return KeyItems::Unknown.kind();
        };
        match (self.pending.created(&open.name), &open.key) {
            (Some((items, _)), _) => items.kind(),
            (None, Some(key)) => key.entry.kind,
            (None, None) => KeyItems::Unknown.kind(),
        }
    }

    /// Shows the value with the changes that the server does not have yet. An open editor
    /// keeps its text.
    pub(super) fn show_value(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        cx.notify();
        if self.open.is_none() {
            return;
        }
        self.update_elements(cx);
        self.show_elements(window, cx);
    }

    /// Returns the elements of the open key with the changes that the server does not have
    /// yet.
    pub(super) fn all_elements(&self) -> Vec<Element> {
        let Some(open) = self.open.as_ref().filter(|open| !open.is_gone) else {
            return Vec::new();
        };
        match self.pending.created(&open.name) {
            Some((items, _)) => created(items),
            None => changed(&open.items, self.pending.of(&open.name)),
        }
    }

    fn show_elements(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.fill_grid(cx);
        self.follow_editors(window, cx);
        if !self.viewer.read(cx).is_editing() {
            self.show_selected(window, cx);
        }
    }

    fn fill_grid(&self, cx: &mut Context<Self>) {
        let columns = columns(self.open_kind()).iter().map(|column| GridColumn {
            name: column.name.into(),
            type_name: SharedString::default(),
            kind: column.kind,
            mark: None,
            sort: None,
        });
        let (columns, rows) = (columns.collect(), self.elements.iter().map(row).collect());
        self.grid.update(cx, |grid, cx| {
            grid.set_content(columns, rows, false, cx);
        });
    }

    /// Shows the elements that contain the text of the filter.
    pub(super) fn filter_elements(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.open.is_some() && self.settle(window, cx) {
            self.show_value(window, cx);
        }
    }

    /// Shows the complete text or document of the key, or the selected cell.
    pub(super) fn show_selected(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(open) = &self.open else {
            return;
        };
        let kind = self.open_kind();
        let items = match self.pending.created(&open.name) {
            Some((items, _)) => Some(items),
            None => open.key.is_some().then_some(&open.items),
        };
        let is_deleted = self.pending.is_deleted(&open.name);
        let fixed = if is_deleted {
            Some("Keep the key before you edit it")
        } else {
            open.is_gone.then_some("The key does not exist any more")
        };
        let mut viewed = None;
        let shown = match items {
            Some(KeyItems::Text(text)) => Some(Shown {
                label: "Value".into(),
                content: Content::Bytes(Arc::new(
                    self.new_text(&open.name).unwrap_or(text).clone(),
                )),
                is_complete: open.next.is_none(),
                fixed,
            }),
            Some(KeyItems::Json(document)) => Some(Shown {
                label: "Document".into(),
                content: Content::Json(Arc::new(
                    self.new_document(&open.name).unwrap_or(document).clone(),
                )),
                is_complete: true,
                fixed,
            }),
            _ => {
                let cell = self.grid.read(cx).selected_cell(cx);
                cell.and_then(|(row, column)| {
                    let (element, column) = (self.elements.get(row)?, shown_column(kind, column));
                    viewed = Some(Target::new(kind, element, column));
                    Some(cell_content(kind, element, column, fixed))
                })
            }
        };
        self.viewed = viewed;
        self.viewer
            .update(cx, |viewer, cx| viewer.show(shown, window, cx));
    }

    /// Moves the keyboard focus to the value.
    pub(super) fn focus_value(&self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(open) = &self.open else {
            return;
        };
        if columns(self.open_kind()).is_empty() || open.is_gone {
            self.viewer.focus_handle(cx).focus(window, cx);
            return;
        }
        self.grid.update(cx, |grid, cx| {
            if grid.selected_cell(cx).is_none() && !grid.rows(cx).is_empty() {
                grid.select(0, 0, cx);
            }
        });
        self.grid.focus_handle(cx).focus(window, cx);
    }

    /// Returns whether the open key has an element with the name or the value. The app knows
    /// only the elements that it read.
    pub(super) fn has_element(&self, first: &[u8]) -> bool {
        self.all_elements().iter().any(|element| {
            element.mark != RowMark::Deleted
                && matches!(&element.cells[0], Cell::Bytes(name) if name == first)
        })
    }

    /// Returns whether a time on the screen changes.
    pub(super) fn has_expiry(&self) -> bool {
        let is_running = |key: &Key| key.entry.expires_in.is_some() && !key.is_gone;
        let open = self.open.as_ref().and_then(|open| open.key.as_ref());
        open.is_some_and(is_running) || self.scan.keys.iter().any(is_running)
    }

    /// Reads the open key again if its time ended.
    pub(super) fn check_expiry(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let now = now(cx);
        let Some(open) = &mut self.open else {
            return;
        };
        let has_ended = open.remaining(now).is_some_and(|time| time.is_zero());
        let is_ready = !open.is_gone && matches!(open.reading, Reading::Done);
        if has_ended && is_ready && !open.is_end_read {
            open.is_end_read = true;
            self.read_value(true, window, cx);
        }
    }

    /// Shows a problem that has no other place on the screen.
    pub(super) fn show_problem(
        &self,
        title: &str,
        problem: impl Into<SharedString>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        notices::show_error(title.to_owned(), problem.into(), window, cx);
    }
}

fn row(element: &Element) -> GridRow {
    GridRow {
        values: element
            .cells
            .iter()
            .map(|cell| Value::Text(cell.text()))
            .collect(),
        mark: element.mark,
        changed: element.changed.clone(),
        ..GridRow::default()
    }
}

/// Returns the column for the view of the complete value. A position has no content of its
/// own.
fn shown_column(kind: KeyKind, column: usize) -> usize {
    match kind {
        KeyKind::Hash => column,
        kind => main_column(kind),
    }
}

pub(super) fn cell_content(
    kind: KeyKind,
    element: &Element,
    column: usize,
    fixed: Option<&'static str>,
) -> Shown {
    let name = |cell: &Cell| super::list::shorten(cell.text().as_bytes());
    let label = match (kind, column) {
        (KeyKind::Hash, 0) => "Name".into(),
        (KeyKind::Hash, _) => name(&element.cells[0]),
        (KeyKind::SortedSet, 1) => "Score".into(),
        (KeyKind::List, _) => format!("Element {}", element.cells[0].text()).into(),
        (KeyKind::Stream, _) => format!("Entry {}", element.cells[1].text()).into(),
        _ => SharedString::from("Value"),
    };
    let content = match &element.cells[column] {
        Cell::Bytes(bytes) => Content::Bytes(Arc::new(bytes.clone())),
        Cell::Label(text) => Content::Bytes(Arc::new(text.clone().into_bytes())),
        Cell::Fields(fields) => Content::Json(Arc::new(document(fields))),
    };
    let fixed = fixed.or(match (kind, element.mark) {
        (KeyKind::Stream, _) => Some("The server cannot change an entry of a stream"),
        (_, RowMark::Deleted) => Some("Keep the element before you edit it"),
        _ => None,
    });
    Shown {
        label,
        content,
        is_complete: true,
        fixed,
    }
}
