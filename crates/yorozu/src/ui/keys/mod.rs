//! A tab with the keys of a key-value store.

mod bytes;
mod cells;
mod change;
mod dialogs;
mod edits;
mod elements;
mod export;
mod hex;
mod json;
mod list;
mod pending;
mod period;
mod render;
mod scan;
mod select;
mod target;
mod tree;
mod value;
mod viewer;

use std::{collections::HashSet, sync::Arc, time::Duration};

use gpui_kit::{
    AppContext as _, Context, Entity, FocusHandle, Focusable, SharedString, Subscription, Task,
    UniformListScrollHandle, Window,
    component::input::{InputEvent, InputState},
};
use yorozu_core::{Control, DataStore, Error, KeyKind, Place};

use self::{
    elements::Element,
    export::Export,
    list::{ListRow, ListView},
    pending::Pending,
    scan::Scan,
    select::Selection,
    target::{Field, Target},
    value::OpenKey,
    viewer::Viewer,
};
use super::grid::Grid;
use crate::model::{ConnectionId, Connections};

/// The remaining times on the screen change after this time.
const TICK: Duration = Duration::from_secs(1);

/// The state of the last request to the server.
#[derive(Clone, Debug, Default)]
enum Reading {
    /// The first part replaces the content.
    First(Control),
    More(Control),
    #[default]
    Done,
    /// The user stopped the request.
    Stopped,
    Failed(SharedString),
}

pub struct KeysTab {
    connections: Entity<Connections>,
    id: ConnectionId,
    store: Arc<DataStore>,
    place: Place,
    /// The condition for the names.
    pattern: Entity<InputState>,
    /// The condition for the types.
    kind: Option<KeyKind>,
    scan: Scan,
    view: ListView,
    /// The prefixes of the open groups of the tree.
    open_groups: HashSet<Vec<u8>>,
    rows: Vec<ListRow>,
    selection: Selection,
    scroll: UniformListScrollHandle,
    list_focus: FocusHandle,
    /// The key on the right side.
    open: Option<OpenKey>,
    /// Limits the elements that the app read.
    filter: Entity<InputState>,
    /// The elements in the grid.
    elements: Vec<Element>,
    grid: Entity<Grid>,
    /// The field of the grid.
    field: Option<Field>,
    /// The cell that the viewer shows. A text and a document have no cell.
    viewed: Option<Target>,
    /// The selected row and its element at the time when the server received the changes.
    applied: Option<(usize, Element)>,
    viewer: Entity<Viewer>,
    /// Whether the viewer had an editor at the last look.
    is_viewer_editing: bool,
    /// Whether the editor of the viewer has a change that the tab does not know.
    has_new_text: bool,
    pending: Pending,
    /// Explains the work of the sheet that sends the changes.
    work: Option<String>,
    export: Option<Export>,
    /// Draws the remaining times again.
    clock: Option<Task<()>>,
    _subscriptions: Vec<Subscription>,
}

impl Focusable for KeysTab {
    fn focus_handle(&self, _: &gpui_kit::App) -> FocusHandle {
        self.list_focus.clone()
    }
}

/// Returns a number of bytes with its unit, such as `1.2 MB`.
fn size(bytes: u64) -> String {
    const STEP: f64 = 1024.;
    const UNITS: [&str; 4] = ["KB", "MB", "GB", "TB"];
    if bytes < STEP as u64 {
        return crate::format::count(bytes as usize, "byte");
    }
    let mut number = bytes as f64 / STEP;
    let mut unit = 0;
    // The rounded number must not have four digits.
    while number >= STEP - 0.5 && unit + 1 < UNITS.len() {
        number /= STEP;
        unit += 1;
    }
    let digits = usize::from(number < 9.95);
    format!("{number:.digits$} {}", UNITS[unit])
}

/// Returns the state after a request without a result.
fn failure(error: &Error) -> Reading {
    match error {
        Error::Canceled => Reading::Stopped,
        error => Reading::Failed(error.to_string().into()),
    }
}

impl Reading {
    fn control(&self) -> Option<&Control> {
        match self {
            Self::First(control) | Self::More(control) => Some(control),
            _ => None,
        }
    }

    fn is_running(&self) -> bool {
        self.control().is_some()
    }

    fn stop(&self) {
        if let Some(control) = self.control() {
            control.cancel();
        }
    }
}

impl KeysTab {
    pub fn new(
        connections: Entity<Connections>,
        id: ConnectionId,
        store: Arc<DataStore>,
        place: Place,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let pattern =
            cx.new(|cx| InputState::new(window, cx).placeholder("All names, or session:*"));
        let filter =
            cx.new(|cx| InputState::new(window, cx).placeholder("Filter the read elements"));
        let grid = cx.new(|cx| Grid::new("Elements", window, cx));
        let viewer = cx.new(Viewer::new);
        let subscriptions = vec![
            cx.observe(&connections, |_, _, cx| cx.notify()),
            cx.subscribe_in(&pattern, window, |this, _, event, window, cx| {
                if matches!(event, InputEvent::PressEnter { .. }) {
                    this.read_keys(window, cx);
                }
            }),
            cx.subscribe_in(&filter, window, |this, _, event, window, cx| {
                if matches!(event, InputEvent::Change) {
                    this.filter_elements(window, cx);
                }
            }),
            cx.subscribe_in(&grid, window, |this, _, event, window, cx| {
                this.handle_grid(event, window, cx);
            }),
            cx.subscribe_in(&viewer, window, |this, _, event, window, cx| {
                this.handle_viewer(*event, window, cx);
            }),
            cx.observe_in(&viewer, window, |this, viewer, window, cx| {
                let viewer = viewer.read(cx);
                this.has_new_text = viewer.is_changed(cx);
                let is_editing = viewer.is_editing();
                let was_editing = std::mem::replace(&mut this.is_viewer_editing, is_editing);
                if was_editing && !is_editing {
                    // The value could change while the editor was open.
                    this.show_selected(window, cx);
                }
            }),
        ];
        let mut tab = Self {
            connections,
            id,
            store,
            place,
            pattern,
            kind: None,
            scan: Scan::default(),
            view: ListView::default(),
            open_groups: HashSet::new(),
            rows: Vec::new(),
            selection: Selection::default(),
            scroll: UniformListScrollHandle::new(),
            list_focus: cx.focus_handle().tab_stop(true),
            open: None,
            filter,
            elements: Vec::new(),
            grid,
            field: None,
            viewed: None,
            applied: None,
            viewer,
            is_viewer_editing: false,
            has_new_text: false,
            pending: Pending::default(),
            work: None,
            export: None,
            clock: None,
            _subscriptions: subscriptions,
        };
        tab.set_grid_menu(cx);
        tab.read_keys(window, cx);
        tab
    }

    /// Returns the connection that the content comes from.
    pub fn connection(&self) -> &ConnectionId {
        &self.id
    }

    /// Returns the place that the tab shows.
    pub fn place(&self) -> &Place {
        &self.place
    }

    /// Returns the elements of the open key.
    pub fn grid(&self) -> &Entity<Grid> {
        &self.grid
    }

    /// Reads the content again.
    pub fn refresh(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.read_keys(window, cx);
        self.read_value(true, window, cx);
    }

    /// Moves the keyboard focus to the condition.
    pub fn find(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.pattern.update(cx, |pattern, cx| {
            pattern.focus(window, cx);
            pattern.select_all(window, cx);
        });
    }

    /// Schedules the next look at the remaining times. A hidden tab needs none, because only
    /// a drawn tab calls the function.
    fn watch_clock(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.clock.is_some() || !self.has_expiry() {
            return;
        }
        self.clock = Some(cx.spawn_in(window, async move |this, cx| {
            cx.background_executor().timer(TICK).await;
            // The tab can be closed.
            let _ = this.update_in(cx, |this, window, cx| {
                this.clock = None;
                this.check_expiry(window, cx);
                cx.notify();
            });
        }));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_size_has_two_or_three_digits() {
        for (bytes, expected) in [
            (0, "0 bytes"),
            (1, "1 byte"),
            (1_023, "1,023 bytes"),
            (1_536, "1.5 KB"),
            (262_144, "256 KB"),
            (1_048_575, "1.0 MB"),
            (5 << 40, "5.0 TB"),
        ] {
            assert_eq!(size(bytes), expected);
        }
    }
}
