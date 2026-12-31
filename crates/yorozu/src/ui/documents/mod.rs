//! A tab with the documents of a collection, or with the parts of a graph.

mod bar;
mod cells;
pub mod columns;
mod commands;
mod edits;
mod export;
mod field;
pub mod grid;
pub(in crate::ui) mod json;
mod menu;
mod order;
mod panel;
pub mod pending;
mod reading;
mod render;
mod structure;
mod values;

use std::sync::Arc;

use gpui_kit::{
    App, AppContext as _, Context, Entity, EventEmitter, FocusHandle, Focusable, SharedString,
    Subscription, Window,
    component::input::{InputEvent, InputState},
};
use yorozu_core::{Data, DataStore, Documents, Error, Place, PlaceKind, SyntaxProblem};

use self::{
    columns::{Words, is_graph},
    field::Field,
    grid::{Body, Grid, GridEvent, Row},
    panel::Panel,
    pending::{Change, Key, Pending},
    reading::{Content, Count, Query, Reading},
    structure::Description,
};
use crate::{
    model::{ConnectionId, Connections},
    settings::Settings,
    ui::{data_tree::DataTree, grid::RowMark},
};

/// The part of the place that the tab shows.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum View {
    #[default]
    Documents,
    Structure,
}

/// What the window has to do for the tab.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DocumentsEvent {
    /// Opens a console, and runs a text in a database.
    RunText { place: Place, text: String },
}

/// Why the place refuses changes.
#[derive(Default)]
struct Refusals {
    /// The reason against new documents.
    insert: Option<SharedString>,
    /// The reason against changes of the present documents.
    change: Option<SharedString>,
}

pub struct DocumentsTab {
    connections: Entity<Connections>,
    id: ConnectionId,
    store: Arc<DataStore>,
    place: Place,
    words: Words,
    view: View,
    condition: Entity<InputState>,
    /// Why the text of the condition is not valid.
    condition_problem: Option<SyntaxProblem>,
    sorting: Entity<InputState>,
    /// Why the text of the order is not valid.
    sorting_problem: Option<SharedString>,
    /// The documents that the user wants to see.
    query: Query,
    content: Content,
    reading: Reading,
    /// The number of the last request. An older answer has no use.
    request: u64,
    count: Count,
    count_request: u64,
    pending: Pending,
    /// What a sheet writes to the database now, and what the user loses if it stops.
    writing: Option<SharedString>,
    refusals: Refusals,
    field: Option<Field>,
    panel: Panel,
    description: Description,
    grid: Entity<Grid>,
    _subscriptions: Vec<Subscription>,
}

impl EventEmitter<DocumentsEvent> for DocumentsTab {}

impl Focusable for DocumentsTab {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.grid.focus_handle(cx)
    }
}

/// Returns the documents of a store.
fn documents(store: &DataStore) -> Result<&dyn Documents, Error> {
    let missing = || Error::NotPossible("This database has no documents.".to_owned());
    store.documents().ok_or_else(missing)
}

impl DocumentsTab {
    pub fn new(
        connections: Entity<Connections>,
        id: ConnectionId,
        store: Arc<DataStore>,
        place: Place,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let words = Words::of(place.kind);
        let example = store.documents().map(|all| all.example(&place));
        let condition = cx.new(|cx| {
            InputState::new(window, cx).placeholder(format!(
                "Condition, such as {}",
                example.unwrap_or_default()
            ))
        });
        let sorting = cx
            .new(|cx| InputState::new(window, cx).placeholder("Order, such as name, created desc"));
        let grid = cx.new(|cx| Grid::new(place.name().to_owned(), window, cx));
        let subscriptions = vec![
            cx.subscribe_in(&grid, window, Self::handle_grid),
            cx.subscribe_in(&condition, window, |this, _, event, window, cx| {
                this.handle_condition(event, window, cx);
            }),
            cx.subscribe_in(&sorting, window, |this, _, event, window, cx| {
                this.handle_sorting(event, window, cx);
            }),
            cx.observe_global::<Settings>(|_, cx| cx.notify()),
            // The menu and the commands depend on the protection of the connection.
            cx.observe(&connections, |_, _, cx| cx.notify()),
        ];
        let menu = menu::build(cx.weak_entity(), &grid, cx);
        grid.update(cx, |grid, cx| grid.set_menu(menu, cx));
        let tree = cx.new(|cx| DataTree::new(title(words.one), Data::Null, cx));
        let mut tab = Self {
            content: Content::new(place.kind),
            connections,
            id,
            store,
            place,
            words,
            view: View::default(),
            condition,
            condition_problem: None,
            sorting,
            sorting_problem: None,
            query: Query::default(),
            reading: Reading::Done,
            request: 0,
            count: Count::Unknown,
            count_request: 0,
            pending: Pending::default(),
            writing: None,
            refusals: Refusals::default(),
            field: None,
            panel: Panel::new(tree),
            description: Description::default(),
            grid,
            _subscriptions: subscriptions,
        };
        tab.load(window, cx);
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

    /// Returns the table with the documents.
    pub fn grid(&self) -> &Entity<Grid> {
        &self.grid
    }

    /// Returns the condition and the order that the user applied last.
    pub fn query(&self) -> (&str, &[(String, yorozu_core::Direction)]) {
        (&self.query.filter, &self.query.order)
    }

    /// Returns why the texts of the condition and of the order are not valid.
    pub fn query_problem(&self) -> Option<&str> {
        let problem = self.condition_problem.as_ref();
        problem
            .map(|problem| problem.message.as_str())
            .or(self.sorting_problem.as_deref())
    }

    /// Returns the number of documents, if the server counted them.
    pub fn total(&self) -> Option<u64> {
        match self.count {
            Count::Known(count) => Some(count),
            _ => None,
        }
    }

    /// Returns why the tab does not show the newest documents.
    pub fn reading_problem(&self) -> Option<&str> {
        match &self.reading {
            Reading::Failed(problem) => Some(problem),
            Reading::Stopped => Some("Stopped"),
            _ => None,
        }
    }

    /// Explains what the user loses if the tab closes now.
    pub fn unfinished_work(&self) -> Option<String> {
        if let Some(writing) = &self.writing {
            return Some(writing.to_string());
        }
        if !self.pending.is_empty() {
            let description = self.pending.describe(self.place.name());
            return Some(format!("{description}. {}", self.pending.explain()));
        }
        if self.field.as_ref().is_some_and(|field| field.is_changed) {
            let place = self.place.name();
            return Some(format!(
                "The text of a field in {place} is not a change yet."
            ));
        }
        self.panel.has_changes().then(|| {
            format!(
                "The text of a {} in {} is not a change yet.",
                self.words.one,
                self.place.name()
            )
        })
    }

    /// Reads the content again. A wrong text in an editor stops the command.
    pub fn refresh(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.settle(window, cx) {
            self.reload(window, cx);
        }
    }

    /// Moves the keyboard focus to the condition.
    pub fn find(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.view = View::Documents;
        self.condition.update(cx, |condition, cx| {
            condition.focus(window, cx);
            condition.select_all(window, cx);
        });
        cx.notify();
    }

    /// Selects the documents or the structure.
    pub fn show(&mut self, view: View, window: &mut Window, cx: &mut Context<Self>) {
        self.view = view;
        if view == View::Structure {
            self.describe_place(window, cx);
        }
        cx.notify();
    }

    /// Returns whether the content comes from a graph.
    fn is_graph(&self) -> bool {
        is_graph(self.place.kind)
    }

    /// Returns the content of a new document without fields.
    fn blank(&self) -> Data {
        let name = self.place.name().to_owned();
        match self.place.kind {
            PlaceKind::Label => Data::Node(Box::new(yorozu_core::Node {
                id: String::new(),
                labels: vec![name],
                properties: Vec::new(),
            })),
            PlaceKind::RelationshipType => {
                Data::Relationship(Box::new(yorozu_core::Relationship {
                    id: String::new(),
                    kind: name,
                    start: String::new(),
                    end: String::new(),
                    properties: Vec::new(),
                }))
            }
            _ => Data::Object(Vec::new()),
        }
    }

    /// Returns the documents with the changes of the user. The new ones are at the end.
    fn rows(&self) -> Vec<Row> {
        let stored = self.content.documents.iter().map(|stored| {
            let content = Body::Stored(stored.document.clone());
            let (value, before, mark) = match self.pending.get(&stored.key) {
                Some(Change::Updated { before, after }) => {
                    let after = Body::Changed(after.clone());
                    (after, Some(before.clone()), RowMark::Updated)
                }
                Some(Change::Deleted { .. }) => (content, None, RowMark::Deleted),
                _ => (content, None, RowMark::None),
            };
            Row {
                key: stored.key.clone(),
                value,
                before,
                mark,
            }
        });
        let new = self.pending.changes().iter().filter_map(|change| {
            let Change::Added { value, .. } = change else {
                return None;
            };
            Some(Row {
                key: change.key(),
                value: Body::Changed(value.clone()),
                before: None,
                mark: RowMark::Added,
            })
        });
        stored.chain(new).collect()
    }

    /// Returns whether the last rows of the table are new.
    fn has_new_rows(&self) -> bool {
        let mut changes = self.pending.changes().iter();
        changes.any(|change| matches!(change, Change::Added { .. }))
    }

    /// Passes the documents and the changes to the table.
    fn show_content(&mut self, cx: &mut Context<Self>) {
        for change in self.pending.changes() {
            if let Change::Added { value, .. } | Change::Updated { after: value, .. } = change {
                self.content.columns.add(value);
            }
        }
        let rows = self.rows();
        // The new rows are the last ones, so the user asks for the next page.
        let has_more = self.content.next.is_some() && !self.has_new_rows();
        let selected = self.selected_row(cx).map(|row| row.key);
        self.grid.update(cx, |grid, cx| {
            let column = grid.selected_cell(cx).map(|(_, column)| column);
            let columns = self.content.columns.list();
            grid.set_content(columns, &self.query.order, rows, has_more, cx);
            // Another number of documents moves the selected one.
            let position = grid
                .rows(cx)
                .iter()
                .position(|row| Some(&row.key) == selected.as_ref());
            if let (Some(row), Some(column)) = (position, column)
                && grid.selected_cell(cx) != Some((row, column))
            {
                grid.select(row, column, cx);
            }
        });
        self.place_field(cx);
        self.update_panel(cx);
        cx.notify();
    }

    fn handle_grid(
        &mut self,
        _: &Entity<Grid>,
        event: &GridEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match event {
            GridEvent::Sort(columns) => self.sort_by(columns, window, cx),
            GridEvent::NeedMore => self.load_more(window, cx),
            GridEvent::Select => {
                self.leave_editors(window, cx);
                self.update_panel(cx);
                cx.notify();
            }
            GridEvent::Edit(row, column) => self.edit_cell(*row, *column, window, cx),
            GridEvent::Change => self.follow_field(cx),
            GridEvent::Accept(step) => self.accept_field(*step, window, cx),
            GridEvent::Cancel => self.cancel_field(window, cx),
        }
    }

    fn handle_condition(
        &mut self,
        event: &InputEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match event {
            InputEvent::Change => self.check_condition(cx),
            InputEvent::PressEnter { .. } => self.apply_query(window, cx),
            InputEvent::Focus | InputEvent::Blur => {}
        }
    }

    fn handle_sorting(&mut self, event: &InputEvent, window: &mut Window, cx: &mut Context<Self>) {
        match event {
            InputEvent::Change => {
                self.sorting_problem = None;
                cx.notify();
            }
            InputEvent::PressEnter { .. } => self.apply_query(window, cx),
            InputEvent::Focus | InputEvent::Blur => {}
        }
    }

    /// Returns the row with the keyboard focus.
    fn selected_row(&self, cx: &App) -> Option<Row> {
        let grid = self.grid.read(cx);
        let (row, _) = grid.selected_cell(cx)?;
        grid.rows(cx).get(row).cloned()
    }

    /// Returns the position of a row in the table.
    fn position(&self, key: &Key, cx: &App) -> Option<usize> {
        let rows = self.grid.read(cx).rows(cx);
        rows.iter().position(|row| row.key == *key)
    }
}

/// Returns a word with a large first letter.
fn title(word: &str) -> String {
    let mut characters = word.chars();
    let first = characters.next().map(|first| first.to_ascii_uppercase());
    first.into_iter().chain(characters).collect()
}

impl Drop for DocumentsTab {
    fn drop(&mut self) {
        self.stop_requests();
    }
}
