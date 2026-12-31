//! The tree with the connections, and the names in their databases.

use std::{collections::HashSet, sync::Arc};

use gpui_kit::{
    AnyElement, App, AppContext as _, ClickEvent, Context, Entity, EventEmitter, FocusHandle,
    Focusable, InteractiveElement as _, IntoElement, ParentElement as _, Render, Role,
    ScrollStrategy, SharedString, StatefulInteractiveElement as _, Styled as _, Subscription,
    UniformListScrollHandle, Window,
    component::{
        ActiveTheme as _, Icon, Sizable as _, StyledExt as _, h_flex,
        input::{Input, InputEvent, InputState},
        list::ListItem,
        menu::{ContextMenuExt as _, PopupMenu, PopupMenuItem},
        scroll::Scrollbar,
        spinner::Spinner,
        v_flex,
    },
    div,
    prelude::FluentBuilder as _,
    px, uniform_list,
};
use yorozu_core::{
    DatabaseKind, Engine, Opens, Place, PlaceEntry, PlaceKind, Relation, RelationKind, Routine,
    RoutineKind, StoreKind, TableName,
};

use super::elements::{caption, icon_button, quiet_icon};
use crate::{
    actions::{
        AddConnection, Collapse, Confirm, Expand, SelectNext, SelectPrevious, TREE_CONTEXT,
        dispatch,
    },
    assets::IconName,
    format,
    model::{ConnectionId, Connections, Entry, Open, OpenStore, SchemaEntry, State},
    theme::{BODY, CAPTION, connection_color, protected_color},
};

const ROW_HEIGHT: f32 = 28.;
/// The distance between the levels of the tree.
const INDENT: f32 = 14.;

/// The titles for the names of a search engine, in the order of the tree. The last one has the
/// names that belong to the product, and it is closed at first.
const GROUPS: [&str; 4] = ["Indexes", "Aliases", "Data streams", SYSTEM_GROUP];
const SYSTEM_GROUP: &str = "System";

/// What the user wants to do with a row.
#[derive(Clone, Debug)]
pub enum SidebarEvent {
    Connect(ConnectionId),
    Disconnect(ConnectionId),
    Edit(ConnectionId),
    Duplicate(ConnectionId),
    Delete(ConnectionId),
    /// Opens an editor, for the database if the connection has several of them.
    OpenEditor(ConnectionId, Option<Place>),
    OpenTable(ConnectionId, TableName),
    OpenPlace(ConnectionId, Place),
    CopyName(String),
    /// Opens an SQL editor with the statement that creates the function.
    OpenRoutine(ConnectionId, Routine),
}

/// A row of the tree.
#[derive(Clone, Debug)]
enum Row {
    Connection(ConnectionId),
    /// An explanation below a connection.
    Message(ConnectionId, SharedString),
    Schema {
        connection: ConnectionId,
        name: SharedString,
        is_open: bool,
        is_reading: bool,
    },
    Relation {
        connection: ConnectionId,
        relation: Arc<Relation>,
        depth: usize,
    },
    Routine {
        connection: ConnectionId,
        routine: Arc<Routine>,
        depth: usize,
    },
    /// A title above the names of a search engine that have the same kind.
    Group {
        connection: ConnectionId,
        title: &'static str,
        is_open: bool,
    },
    /// A part of a database without SQL.
    Place {
        connection: ConnectionId,
        entry: PlaceEntry,
        depth: usize,
        is_open: bool,
        is_reading: bool,
    },
}

pub struct Sidebar {
    connections: Entity<Connections>,
    filter: Entity<InputState>,
    focus: FocusHandle,
    /// The connections that the user closed in the tree.
    closed: HashSet<ConnectionId>,
    /// The schemas, the databases, and the titles whose state differs from the default. The
    /// default is open for the first schema or database of a connection, and for each title
    /// except the one of the product.
    toggled: HashSet<String>,
    rows: Vec<Row>,
    selected: Option<String>,
    scroll: UniformListScrollHandle,
    _subscriptions: [Subscription; 2],
}

impl EventEmitter<SidebarEvent> for Sidebar {}

impl Focusable for Sidebar {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Row {
    fn connection(&self) -> &ConnectionId {
        match self {
            Self::Connection(connection)
            | Self::Message(connection, _)
            | Self::Schema { connection, .. }
            | Self::Relation { connection, .. }
            | Self::Routine { connection, .. }
            | Self::Group { connection, .. }
            | Self::Place { connection, .. } => connection,
        }
    }

    /// Returns whether the user can show and hide the content of the row.
    fn is_group(&self) -> bool {
        match self {
            Self::Connection(_) | Self::Schema { .. } | Self::Group { .. } => true,
            Self::Place { entry, .. } => entry.place.kind.opens() == Opens::Places,
            Self::Message(..) | Self::Relation { .. } | Self::Routine { .. } => false,
        }
    }

    /// Identifies the row after the tree has changed.
    fn key(&self) -> String {
        let connection = self.connection();
        match self {
            Self::Connection(_) => connection.to_string(),
            Self::Message(_, text) => format!("{connection}/!{text}"),
            Self::Schema { name, .. } => schema_key(connection, name),
            Self::Relation { relation, .. } => format!("{connection}/{}", relation.name),
            Self::Routine { routine, .. } => format!(
                "{connection}/{}.{}({})",
                routine.schema, routine.name, routine.arguments
            ),
            Self::Group { title, .. } => group_key(connection, title),
            Self::Place { entry, .. } => place_key(connection, &entry.place),
        }
    }

    /// Returns the name for VoiceOver.
    fn label(&self, connections: &Connections) -> SharedString {
        match self {
            Self::Connection(id) => match connections.entry(id) {
                Some(entry) => {
                    let state = match entry.state {
                        State::Open(_) | State::Store(_) => "connected",
                        State::Connecting(_) => "connecting",
                        State::Closed => "not connected",
                    };
                    let protected = if entry.is_protected() {
                        ", protected"
                    } else {
                        ""
                    };
                    format!("{}, {state}{protected}", entry.saved.name).into()
                }
                None => SharedString::default(),
            },
            Self::Message(_, text) => text.clone(),
            Self::Schema { name, .. } => format!("Schema {name}").into(),
            Self::Relation { relation, .. } => {
                let kind = match relation.kind {
                    RelationKind::Table => "Table",
                    RelationKind::View => "View",
                    RelationKind::MaterializedView => "Materialized view",
                };
                format!("{kind} {}", relation.name.name).into()
            }
            Self::Routine { routine, .. } => {
                let kind = match routine.kind {
                    RoutineKind::Function => "Function",
                    RoutineKind::Procedure => "Procedure",
                };
                format!("{kind} {}", routine.name).into()
            }
            Self::Group { title, .. } => (*title).into(),
            Self::Place { entry, .. } => {
                let place = &entry.place;
                format!("{} {}", place.kind.name(), place.name()).into()
            }
        }
    }
}

fn schema_key(connection: &str, schema: &str) -> String {
    format!("{connection}//{schema}")
}

fn group_key(connection: &str, title: &str) -> String {
    format!("{connection}//{title}")
}

fn place_key(connection: &str, place: &Place) -> String {
    format!("{connection}//{:?}{:?}", place.kind, place.path)
}

/// Returns the short name of a kind of database.
fn kind_mark(kind: DatabaseKind) -> &'static str {
    match kind {
        DatabaseKind::Sql(Engine::MySql) => "My",
        DatabaseKind::Sql(Engine::PostgreSql) => "Pg",
        DatabaseKind::Sql(Engine::Sqlite) => "Lite",
        DatabaseKind::Sql(Engine::SqlServer) => "MS",
        DatabaseKind::Store(StoreKind::MongoDb) => "Mo",
        DatabaseKind::Store(StoreKind::Redis) => "Re",
        DatabaseKind::Store(StoreKind::Neo4j) => "Neo",
        DatabaseKind::Store(StoreKind::Search) => "ES",
    }
}

/// Returns the icon of a part of a database without SQL.
pub fn place_icon(kind: PlaceKind) -> IconName {
    match kind {
        PlaceKind::Database => IconName::Database,
        PlaceKind::Collection => IconName::Braces,
        PlaceKind::TimeSeries => IconName::ChartLine,
        PlaceKind::View => IconName::Eye,
        PlaceKind::KeySpace => IconName::KeyRound,
        PlaceKind::Label => IconName::CircleDot,
        PlaceKind::RelationshipType => IconName::MoveRight,
        PlaceKind::Index => IconName::Braces,
        PlaceKind::Alias => IconName::Link,
        PlaceKind::DataStream => IconName::Layers,
    }
}

/// Returns the title of the parts of a database with the same kind.
pub fn place_group(kind: PlaceKind) -> &'static str {
    match kind {
        PlaceKind::Database | PlaceKind::KeySpace => "Databases",
        PlaceKind::Collection | PlaceKind::TimeSeries => "Collections",
        PlaceKind::View => "Views",
        PlaceKind::Label => "Labels",
        PlaceKind::RelationshipType => "Relationships",
        PlaceKind::Index => "Indexes",
        PlaceKind::Alias => "Aliases",
        PlaceKind::DataStream => "Data streams",
    }
}

/// Returns the title above a name of a search engine. The other databases have no titles.
fn group_of(entry: &PlaceEntry) -> Option<&'static str> {
    match entry.place.kind {
        PlaceKind::Index | PlaceKind::Alias | PlaceKind::DataStream if entry.is_system => {
            Some(SYSTEM_GROUP)
        }
        kind @ (PlaceKind::Index | PlaceKind::Alias | PlaceKind::DataStream) => {
            Some(place_group(kind))
        }
        _ => None,
    }
}

/// Returns the name of a part of a database for the screen.
pub fn place_name(place: &Place) -> SharedString {
    name_with(place, "Database").into()
}

/// Returns the name of a part of a database for the middle of a sentence.
pub fn place_in_sentence(place: &Place) -> String {
    name_with(place, "database")
}

/// Returns the name of a place. A Redis database has only a number, which needs a noun.
fn name_with(place: &Place, noun: &str) -> String {
    match place.kind {
        PlaceKind::KeySpace => format!("{noun} {}", place.name()),
        _ => place.name().to_owned(),
    }
}

/// Explains a tree without names below a connection.
fn empty_text(kind: StoreKind) -> &'static str {
    match kind {
        StoreKind::MongoDb => "No collections yet. Create one in a console.",
        StoreKind::Redis => "The server has no database.",
        StoreKind::Neo4j => "No nodes yet. Create one in a console.",
        StoreKind::Search => "No indexes yet. Create one in a console.",
    }
}

impl Sidebar {
    pub fn new(
        connections: Entity<Connections>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let filter = cx.new(|cx| InputState::new(window, cx).placeholder("Filter the names"));
        let subscriptions = [
            cx.observe(&connections, |this, _, cx| this.update_rows(cx)),
            cx.subscribe_in(&filter, window, |this, _, event, window, cx| match event {
                InputEvent::Change => this.update_rows(cx),
                InputEvent::PressEnter { .. } => {
                    this.select_first_match(cx);
                    this.focus.focus(window, cx);
                }
                _ => {}
            }),
        ];
        let mut sidebar = Self {
            connections,
            filter,
            focus: cx.focus_handle(),
            closed: HashSet::new(),
            toggled: HashSet::new(),
            rows: Vec::new(),
            selected: None,
            scroll: UniformListScrollHandle::new(),
            _subscriptions: subscriptions,
        };
        sidebar.update_rows(cx);
        sidebar
    }

    /// Moves the keyboard focus to the filter.
    pub fn focus_filter(&self, window: &mut Window, cx: &mut Context<Self>) {
        self.filter
            .update(cx, |filter, cx| filter.focus(window, cx));
    }

    /// Selects a table without opening it.
    pub fn select_table(&mut self, connection: &str, table: &TableName, cx: &mut Context<Self>) {
        self.selected = Some(format!("{connection}/{table}"));
        cx.notify();
    }

    /// Selects a part of a database without SQL, without opening it.
    pub fn select_place(&mut self, connection: &str, place: &Place, cx: &mut Context<Self>) {
        self.selected = Some(place_key(connection, place));
        cx.notify();
    }

    fn update_rows(&mut self, cx: &mut Context<Self>) {
        let query = self.filter.read(cx).value().trim().to_lowercase();
        let connections = self.connections.read(cx);
        self.rows = connections
            .entries()
            .iter()
            .flat_map(|entry| self.rows_of(entry, &query))
            .collect();
        cx.notify();
    }

    fn rows_of(&self, entry: &Entry, query: &str) -> Vec<Row> {
        let id = &entry.saved.id;
        let is_closed = query.is_empty() && self.closed.contains(id);
        let content = match &entry.state {
            _ if is_closed => Vec::new(),
            State::Open(open) => self.schema_rows(entry, open, query),
            State::Store(open) => self.place_rows(id, open, query),
            State::Closed | State::Connecting(_) => Vec::new(),
        };
        let matches_name = entry.saved.name.to_lowercase().contains(query);
        if content.is_empty() && !matches_name {
            return Vec::new();
        }
        [vec![Row::Connection(id.clone())], content].concat()
    }

    /// Returns the schemas and the tables of a database with SQL.
    fn schema_rows(&self, entry: &Entry, open: &Open, query: &str) -> Vec<Row> {
        let id = &entry.saved.id;
        let mut rows = Vec::new();
        if let Some(problem) = &open.problem {
            rows.push(Row::Message(id.clone(), problem.clone()));
        }
        // A level with only one schema gives no information.
        let user_schemas = open
            .schemas
            .iter()
            .filter(|entry| !entry.schema.is_system)
            .count();
        let is_flat = user_schemas == 1;
        let first = open
            .default_schema()
            .map(|entry| entry.schema.name.as_str());
        let mut schemas: Vec<&SchemaEntry> = open.schemas.iter().collect();
        schemas.sort_by_key(|entry| {
            (
                entry.schema.is_system,
                Some(entry.schema.name.as_str()) != first,
            )
        });
        for schema in schemas {
            let name = schema.schema.name.as_str();
            let has_header = !is_flat || schema.schema.is_system;
            // A system schema of a file has no use for the user.
            if schema.schema.is_system && entry.saved.engine() == Some(Engine::Sqlite) {
                continue;
            }
            let is_open = if query.is_empty() {
                !has_header || (Some(name) == first) != self.toggled.contains(&schema_key(id, name))
            } else {
                true
            };
            let content = if is_open {
                content_rows(id, schema, query, if has_header { 2 } else { 1 })
            } else {
                Vec::new()
            };
            if !query.is_empty() && content.is_empty() {
                continue;
            }
            if has_header {
                rows.push(Row::Schema {
                    connection: id.clone(),
                    name: name.to_owned().into(),
                    is_open,
                    is_reading: schema.is_reading && schema.content.is_none(),
                });
            }
            rows.extend(content);
        }
        if rows.is_empty() && query.is_empty() {
            rows.push(Row::Message(id.clone(), self.empty_text(open)));
        }
        rows
    }

    /// Returns the databases and the collections of a database without SQL.
    fn place_rows(&self, id: &ConnectionId, open: &OpenStore, query: &str) -> Vec<Row> {
        let has = |entry: &&PlaceEntry| {
            query.is_empty() || place_name(&entry.place).to_lowercase().contains(query)
        };
        let content = |entry: &PlaceEntry, depth: usize| Row::Place {
            connection: id.clone(),
            entry: entry.clone(),
            depth,
            is_open: false,
            is_reading: false,
        };
        let mut rows = Vec::new();
        let mut is_reading = false;
        let mut read = |parent: Option<&Place>, rows: &mut Vec<Row>| {
            let list = open.places(parent);
            let entries = list.and_then(|list| list.entries.clone());
            is_reading |= entries.is_none() && list.is_none_or(|list| list.is_reading);
            if let Some(problem) = list.and_then(|list| list.problem.clone()) {
                rows.push(Row::Message(id.clone(), problem));
            }
            entries
        };
        let outermost = read(None, &mut rows).unwrap_or_default();
        // A level with only one database gives no information.
        let is_flat = outermost.iter().filter(|entry| !entry.is_system).count() == 1;
        let first = open.default_place();
        let is_group = |entry: &PlaceEntry| entry.place.kind.opens() == Opens::Places;
        let mut entries: Vec<&PlaceEntry> = outermost.iter().collect();
        entries.sort_by_key(|entry| {
            let is_first = !is_group(entry) || Some(&entry.place) == first.as_ref();
            (entry.is_system, !is_first)
        });
        for title in GROUPS {
            let members = outermost
                .iter()
                .filter(|entry| group_of(entry) == Some(title));
            let mut members = members.filter(has).peekable();
            if members.peek().is_none() {
                continue;
            }
            let is_toggled = self.toggled.contains(&group_key(id, title));
            let is_open = !query.is_empty() || (title != SYSTEM_GROUP) != is_toggled;
            rows.push(Row::Group {
                connection: id.clone(),
                title,
                is_open,
            });
            if is_open {
                rows.extend(members.map(|entry| content(entry, 2)));
            }
        }
        entries.retain(|entry| group_of(entry).is_none());
        for entry in entries {
            if !is_group(entry) {
                rows.extend(Some(entry).filter(has).map(|entry| content(entry, 1)));
                continue;
            }
            let has_header = !is_flat || entry.is_system;
            let is_toggled = self.toggled.contains(&place_key(id, &entry.place));
            let is_open = !query.is_empty()
                || !has_header
                || (Some(&entry.place) == first.as_ref()) != is_toggled;
            let mut inner = Vec::new();
            if is_open {
                let depth = if has_header { 2 } else { 1 };
                let places = read(Some(&entry.place), &mut inner).unwrap_or_default();
                inner.extend(places.iter().filter(has).map(|entry| content(entry, depth)));
            }
            if !query.is_empty() && inner.is_empty() {
                continue;
            }
            if has_header {
                let list = open.places(Some(&entry.place));
                rows.push(Row::Place {
                    connection: id.clone(),
                    entry: entry.clone(),
                    depth: 1,
                    is_open,
                    is_reading: list.is_some_and(|list| list.is_reading && list.entries.is_none()),
                });
            }
            rows.extend(inner);
        }
        // The names of the product do not show the user how to start.
        let has_only_system = matches!(
            rows.as_slice(),
            [Row::Group { title, .. }, ..] if *title == SYSTEM_GROUP
        );
        if (rows.is_empty() || has_only_system) && query.is_empty() {
            let text = if is_reading {
                "Reading the names…"
            } else {
                empty_text(open.store.kind())
            };
            rows.insert(0, Row::Message(id.clone(), text.into()));
        }
        rows
    }

    fn empty_text(&self, open: &Open) -> SharedString {
        let is_reading = open.schemas.is_empty()
            || open
                .schemas
                .iter()
                .any(|schema| schema.is_reading && schema.content.is_none());
        if is_reading {
            "Reading the tables…".into()
        } else {
            "No tables yet. Create one with SQL.".into()
        }
    }

    fn position(&self) -> Option<usize> {
        let selected = self.selected.as_ref()?;
        self.rows.iter().position(|row| row.key() == *selected)
    }

    fn select(&mut self, position: usize, cx: &mut Context<Self>) {
        if let Some(row) = self.rows.get(position) {
            self.selected = Some(row.key());
            self.scroll
                .scroll_to_item(position, ScrollStrategy::Nearest);
            cx.notify();
        }
    }

    fn select_first_match(&mut self, cx: &mut Context<Self>) {
        let is_name = |row: &Row| !row.is_group() && !matches!(row, Row::Message(..));
        if let Some(position) = self.rows.iter().position(is_name) {
            self.select(position, cx);
        }
    }

    fn step(&mut self, is_down: bool, cx: &mut Context<Self>) {
        let last = self.rows.len().saturating_sub(1);
        let position = match (self.position(), is_down) {
            (None, _) => 0,
            (Some(position), true) => (position + 1).min(last),
            (Some(position), false) => position.saturating_sub(1),
        };
        self.select(position, cx);
    }

    /// Performs the main command of a row.
    fn activate(&mut self, position: usize, cx: &mut Context<Self>) {
        self.select(position, cx);
        let Some(row) = self.rows.get(position).cloned() else {
            return;
        };
        match row {
            Row::Connection(id) => {
                let connections = self.connections.read(cx);
                match connections.entry(&id).map(|entry| &entry.state) {
                    Some(State::Closed) => cx.emit(SidebarEvent::Connect(id)),
                    Some(State::Open(_) | State::Store(_)) => self.toggle(position, cx),
                    Some(State::Connecting(_)) | None => {}
                }
            }
            row if row.is_group() => self.toggle(position, cx),
            Row::Place {
                connection, entry, ..
            } => cx.emit(SidebarEvent::OpenPlace(connection, entry.place)),
            Row::Relation {
                connection,
                relation,
                ..
            } => cx.emit(SidebarEvent::OpenTable(connection, relation.name.clone())),
            Row::Routine {
                connection,
                routine,
                ..
            } => cx.emit(SidebarEvent::OpenRoutine(connection, (*routine).clone())),
            Row::Schema { .. } | Row::Group { .. } | Row::Message(..) => {}
        }
    }

    /// Shows or hides the content of a row.
    fn toggle(&mut self, position: usize, cx: &mut Context<Self>) {
        match self.rows.get(position).cloned() {
            Some(Row::Connection(id)) => {
                if !self.closed.remove(&id) {
                    self.closed.insert(id);
                }
            }
            Some(Row::Schema {
                connection, name, ..
            }) => {
                let key = schema_key(&connection, &name);
                if !self.toggled.remove(&key) {
                    self.toggled.insert(key);
                }
                self.connections.update(cx, |connections, cx| {
                    connections.read_schema(&connection, &name, cx);
                });
            }
            Some(Row::Group {
                connection, title, ..
            }) => {
                let key = group_key(&connection, title);
                if !self.toggled.remove(&key) {
                    self.toggled.insert(key);
                }
            }
            Some(Row::Place {
                connection, entry, ..
            }) => {
                let key = place_key(&connection, &entry.place);
                if !self.toggled.remove(&key) {
                    self.toggled.insert(key);
                }
                self.connections.update(cx, |connections, cx| {
                    let open = connections.store(&connection);
                    let list = open.and_then(|open| open.places(Some(&entry.place)));
                    if list.is_none_or(|list| list.entries.is_none()) {
                        connections.read_places(&connection, Some(entry.place), cx);
                    }
                });
            }
            _ => return,
        }
        self.update_rows(cx);
    }

    /// Shows or hides the content of the selected row with a key.
    fn set_open(&mut self, opens: bool, cx: &mut Context<Self>) {
        let Some(position) = self.position() else {
            return;
        };
        let is_open = match &self.rows[position] {
            Row::Connection(id) => {
                let entry = self.connections.read(cx).entry(id);
                entry.is_some_and(Entry::is_open) && !self.closed.contains(id)
            }
            Row::Schema { is_open, .. } | Row::Group { is_open, .. } => *is_open,
            Row::Place { is_open, .. } if self.rows[position].is_group() => *is_open,
            _ if !opens => {
                // The key selects the row that contains the table.
                let parent = self.rows[..position].iter().rposition(Row::is_group);
                if let Some(parent) = parent {
                    self.select(parent, cx);
                }
                return;
            }
            _ => return,
        };
        if is_open != opens {
            self.toggle(position, cx);
        }
    }

    fn render_row(&self, position: usize, row: &Row, cx: &mut Context<Self>) -> AnyElement {
        let line = |depth: usize| {
            h_flex()
                .size_full()
                .min_w_0()
                .gap_1p5()
                .pr_2()
                .pl(px(6. + INDENT * depth as f32))
                .text_size(BODY)
        };
        let group = |line: gpui_kit::Div, name: SharedString, is_open: bool, is_reading: bool| {
            line.child(chevron(is_open, cx))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .text_color(cx.theme().muted_foreground)
                        .child(name),
                )
                .when(is_reading, |this| this.child(Spinner::new().xsmall()))
        };
        let number = |number: u64| {
            caption(format::rough(number), cx)
                .flex_none()
                .font_family(cx.theme().mono_font_family.clone())
        };
        let content = match row {
            Row::Connection(id) => match self.connections.read(cx).entry(id) {
                Some(entry) => self.render_connection(entry, line(0), cx),
                None => line(0),
            },
            Row::Message(_, text) => line(1).pl_6().child(caption(text.clone(), cx).truncate()),
            Row::Schema {
                name,
                is_open,
                is_reading,
                ..
            } => group(line(1), name.clone(), *is_open, *is_reading),
            Row::Group { title, is_open, .. } => group(line(1), (*title).into(), *is_open, false),
            Row::Place {
                entry,
                depth,
                is_open,
                is_reading,
                ..
            } => {
                let name = place_name(&entry.place);
                if row.is_group() {
                    group(line(*depth), name, *is_open, *is_reading)
                } else {
                    line(*depth)
                        .child(quiet_icon(place_icon(entry.place.kind), cx))
                        .child(div().flex_1().min_w_0().truncate().child(name))
                        .children(entry.count.map(number))
                }
            }
            Row::Relation {
                relation, depth, ..
            } => line(*depth)
                .child(quiet_icon(
                    match relation.kind {
                        RelationKind::Table => IconName::Table2,
                        RelationKind::View | RelationKind::MaterializedView => IconName::Eye,
                    },
                    cx,
                ))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .child(SharedString::from(relation.name.name.clone())),
                )
                .children(relation.estimated_rows.map(number)),
            Row::Routine { routine, depth, .. } => line(*depth)
                .child(quiet_icon(IconName::SquareFunction, cx))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .child(SharedString::from(routine.name.clone())),
                ),
        };
        let is_selected = self.selected.as_ref() == Some(&row.key());
        let menu_row = row.clone();
        let this = cx.entity();
        let item = ListItem::new(("row", position))
            .w_full()
            .h(px(ROW_HEIGHT))
            .p_0()
            .rounded(cx.theme().radius)
            .selected(is_selected)
            .accessibility_label(row.label(self.connections.read(cx)))
            .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
                this.focus.focus(window, cx);
                this.activate(position, cx);
            }))
            .child(content);
        div()
            .id(("menu", position))
            .w_full()
            .px_1p5()
            .child(item)
            .context_menu(move |menu, _, cx| row_menu(menu, &this, &menu_row, cx))
            .into_any_element()
    }

    fn render_connection(&self, entry: &Entry, line: gpui_kit::Div, cx: &App) -> gpui_kit::Div {
        let theme = cx.theme();
        let color = connection_color(entry.saved.color, cx);
        let is_open = entry.is_open();
        line.child(chevron(
            is_open && !self.closed.contains(&entry.saved.id),
            cx,
        ))
        .child(
            div()
                .flex_none()
                .min_w(px(24.))
                .px_1()
                .rounded_sm()
                .bg(color.opacity(0.14))
                .text_color(color)
                .text_size(CAPTION)
                .font_semibold()
                .text_center()
                .child(kind_mark(entry.saved.kind())),
        )
        .child(
            div()
                .flex_1()
                .min_w_0()
                .truncate()
                .when(is_open, |this| this.font_medium())
                .when(!is_open, |this| this.text_color(theme.muted_foreground))
                .child(entry.saved.name.clone()),
        )
        .when(entry.saved.profile.is_protected, |this| {
            let icon = if entry.is_protected() {
                IconName::Lock
            } else {
                IconName::LockOpen
            };
            this.child(Icon::new(icon).xsmall().text_color(protected_color(cx)))
        })
        .children(match entry.state {
            State::Open(_) | State::Store(_) => Some(
                div()
                    .flex_none()
                    .size(px(7.))
                    .rounded_full()
                    .bg(theme.green)
                    .into_any_element(),
            ),
            State::Connecting(_) => Some(Spinner::new().xsmall().into_any_element()),
            State::Closed => None,
        })
    }
}

fn chevron(is_open: bool, cx: &App) -> Icon {
    let icon = if is_open {
        IconName::ChevronDown
    } else {
        IconName::ChevronRight
    };
    quiet_icon(icon, cx).xsmall()
}

/// Returns the tables, the views, and the functions of a schema.
fn content_rows(id: &ConnectionId, entry: &SchemaEntry, query: &str, depth: usize) -> Vec<Row> {
    let Some(content) = &entry.content else {
        return Vec::new();
    };
    let has = |name: &str| query.is_empty() || name.to_lowercase().contains(query);
    let relations = |is_table: bool| {
        content
            .relations
            .iter()
            .filter(move |relation| (relation.kind == RelationKind::Table) == is_table)
            .filter(|relation| has(&relation.name.name))
            .map(|relation| Row::Relation {
                connection: id.clone(),
                relation: Arc::new(relation.clone()),
                depth,
            })
    };
    let routines = content
        .routines
        .iter()
        .filter(|routine| has(&routine.name))
        .map(|routine| Row::Routine {
            connection: id.clone(),
            routine: Arc::new(routine.clone()),
            depth,
        });
    relations(true)
        .chain(relations(false))
        .chain(routines)
        .collect()
}

fn row_menu(menu: PopupMenu, sidebar: &Entity<Sidebar>, row: &Row, cx: &App) -> PopupMenu {
    let item = |icon: IconName, label: &'static str, event: SidebarEvent| {
        let sidebar = sidebar.clone();
        PopupMenuItem::new(label)
            .icon(Icon::new(icon))
            .on_click(move |_, _, cx| {
                sidebar.update(cx, |_, cx| cx.emit(event.clone()));
            })
    };
    let id = row.connection().clone();
    match row {
        Row::Connection(_) => {
            let entry = sidebar.read(cx).connections.read(cx).entry(&id);
            let is_closed = entry.is_some_and(|entry| matches!(entry.state, State::Closed));
            let has_sql = entry.is_some_and(|entry| entry.saved.engine().is_some());
            let (icon, editor) = if has_sql {
                (IconName::FileCode, "New SQL editor")
            } else {
                (IconName::SquareTerminal, "New console")
            };
            let connect = if is_closed {
                item(IconName::Plug, "Connect", SidebarEvent::Connect(id.clone()))
            } else {
                item(
                    IconName::Unplug,
                    "Disconnect",
                    SidebarEvent::Disconnect(id.clone()),
                )
            };
            menu.item(connect)
                .item(item(
                    icon,
                    editor,
                    SidebarEvent::OpenEditor(id.clone(), None),
                ))
                .separator()
                .item(item(
                    IconName::Pencil,
                    "Edit…",
                    SidebarEvent::Edit(id.clone()),
                ))
                .item(item(
                    IconName::Plus,
                    "Duplicate",
                    SidebarEvent::Duplicate(id.clone()),
                ))
                .separator()
                .item(item(IconName::X, "Delete…", SidebarEvent::Delete(id)).danger())
        }
        Row::Relation { relation, .. } => menu
            .item(item(
                IconName::Table2,
                "Open",
                SidebarEvent::OpenTable(id, relation.name.clone()),
            ))
            .item(item(
                IconName::Copy,
                "Copy name",
                SidebarEvent::CopyName(relation.name.name.clone()),
            )),
        Row::Routine { routine, .. } => menu
            .item(item(
                IconName::FileCode,
                "Show definition",
                SidebarEvent::OpenRoutine(id, (**routine).clone()),
            ))
            .item(item(
                IconName::Copy,
                "Copy name",
                SidebarEvent::CopyName(routine.name.clone()),
            )),
        Row::Schema { name, .. } => menu.item(item(
            IconName::Copy,
            "Copy name",
            SidebarEvent::CopyName(name.to_string()),
        )),
        Row::Group { .. } => menu.item(item(
            IconName::SquareTerminal,
            "New console",
            SidebarEvent::OpenEditor(id, None),
        )),
        Row::Place { entry, .. } => {
            let place = &entry.place;
            let first = if row.is_group() {
                item(
                    IconName::SquareTerminal,
                    "New console",
                    SidebarEvent::OpenEditor(id, Some(place.clone())),
                )
            } else {
                item(
                    place_icon(place.kind),
                    "Open",
                    SidebarEvent::OpenPlace(id, place.clone()),
                )
            };
            menu.item(first).item(item(
                IconName::Copy,
                "Copy name",
                SidebarEvent::CopyName(place.name().to_owned()),
            ))
        }
        Row::Message(..) => menu,
    }
}

impl Render for Sidebar {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let has_rows = !self.rows.is_empty();
        v_flex()
            .size_full()
            .bg(cx.theme().sidebar)
            .border_r_1()
            .border_color(cx.theme().border)
            .child(
                h_flex()
                    .flex_none()
                    .gap_1()
                    .px_2()
                    .py_2()
                    .child(
                        div().flex_1().min_w_0().child(
                            Input::new(&self.filter)
                                .small()
                                .cleanable(true)
                                .prefix(quiet_icon(IconName::Search, cx)),
                        ),
                    )
                    .child(
                        icon_button("add-connection", IconName::Plus, "Add a connection")
                            .on_click(dispatch(AddConnection)),
                    ),
            )
            .child(
                div()
                    .id("tree")
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .track_focus(&self.focus)
                    .key_context(TREE_CONTEXT)
                    .role(Role::Tree)
                    .aria_label("Connections")
                    .on_action(cx.listener(|this, _: &SelectNext, _, cx| this.step(true, cx)))
                    .on_action(cx.listener(|this, _: &SelectPrevious, _, cx| this.step(false, cx)))
                    .on_action(cx.listener(|this, _: &Expand, _, cx| this.set_open(true, cx)))
                    .on_action(cx.listener(|this, _: &Collapse, _, cx| this.set_open(false, cx)))
                    .on_action(cx.listener(|this, _: &Confirm, _, cx| {
                        if let Some(position) = this.position() {
                            this.activate(position, cx);
                        }
                    }))
                    .when(has_rows, |this| {
                        this.child(
                            uniform_list(
                                "rows",
                                self.rows.len(),
                                cx.processor(|this, range: std::ops::Range<usize>, _, cx| {
                                    range
                                        .filter_map(|position| {
                                            let row = this.rows.get(position)?.clone();
                                            Some(this.render_row(position, &row, cx))
                                        })
                                        .collect()
                                }),
                            )
                            .track_scroll(&self.scroll)
                            .size_full(),
                        )
                        .child(Scrollbar::vertical(&self.scroll))
                    })
                    .when(!has_rows, |this| {
                        let is_filtered = !self.filter.read(cx).value().is_empty();
                        let text = if is_filtered {
                            "Nothing has this name"
                        } else {
                            "No connections yet"
                        };
                        this.child(caption(text, cx).px_4().py_2())
                    }),
            )
    }
}
