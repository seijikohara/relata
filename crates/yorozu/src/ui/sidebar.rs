//! The tree with the connections, and the names in their databases.

use std::{
    collections::{HashMap, HashSet},
    sync::Arc,
};

use gpui_kit::{
    App, AppContext as _, Context, Div, Entity, EventEmitter, FocusHandle, Focusable,
    InteractiveElement as _, IntoElement, ParentElement as _, Rems, Render, Role, ScrollStrategy,
    SharedString, StatefulInteractiveElement as _, Styled as _, Subscription, TestSupportExt as _,
    Window,
    component::{
        ActiveTheme as _, Icon, Sizable as _, StyledExt as _, h_flex,
        input::{Input, InputEvent, InputState},
        list::ListItem,
        menu::{PopupMenu, PopupMenuItem},
        spinner::Spinner,
        tree::{TreeEvent, TreeItem, TreeState, tree},
        v_flex,
    },
    div,
    prelude::FluentBuilder as _,
    px, rems,
};
use yorozu_core::{
    DatabaseKind, Engine, Opens, Place, PlaceEntry, PlaceKind, Relation, RelationKind, Routine,
    RoutineKind, StoreKind, TableName,
};

use super::elements::{button_caption, button_tag, caption, icon_button, open_state, quiet_icon};
use crate::{
    actions::{AddConnection, Confirm, TREE_CONTEXT, dispatch},
    assets::IconName,
    format,
    model::{ConnectionId, Connections, Entry, Open, OpenStore, SchemaEntry, State},
    theme::{BODY, connection_color, protected_color},
};

const ROW_HEIGHT: f32 = 28.;
/// The distance between the levels of the tree.
const INDENT: f32 = 14.;
/// The smallest width of the mark of a connection. The widest mark, "Neo", fits into it, so the
/// names of all connections start at the same place.
const MARK_WIDTH: Rems = rems(2.375);

/// The titles for the names of a search engine, in the order of the tree. The last one has the
/// names that belong to the product, and it is closed at first.
const GROUPS: [&str; 4] = ["Indexes", "Aliases", "Data streams", SYSTEM_GROUP];
const SYSTEM_GROUP: &str = "System";

/// What the user wants to do with a row.
#[derive(Clone, Debug)]
pub enum SidebarEvent {
    Connect(ConnectionId),
    Disconnect(ConnectionId),
    ReadNames(ConnectionId),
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
    Connection {
        connection: ConnectionId,
        /// Whether the names are visible. `None` for a connection that is not open.
        is_open: Option<bool>,
    },
    /// An explanation below a connection or a database.
    Message {
        connection: ConnectionId,
        text: SharedString,
        depth: usize,
    },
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
    tree: Entity<TreeState>,
    /// The connections that the user closed in the tree.
    closed: HashSet<ConnectionId>,
    /// Whether the user opened or closed a schema, a database, or a title. Without a choice,
    /// the first schema or database of a connection is open, and each title except the one of
    /// the product.
    chosen: HashMap<String, bool>,
    /// The visible rows, in the same order as the entries of `tree`.
    rows: Vec<Row>,
    /// The key of the selected row. The tree can be without this row for a time.
    selected: Option<SharedString>,
    _subscriptions: [Subscription; 4],
}

impl EventEmitter<SidebarEvent> for Sidebar {}

impl Focusable for Sidebar {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.tree.focus_handle(cx)
    }
}

impl Row {
    fn connection(&self) -> &ConnectionId {
        match self {
            Self::Connection { connection, .. }
            | Self::Message { connection, .. }
            | Self::Schema { connection, .. }
            | Self::Relation { connection, .. }
            | Self::Routine { connection, .. }
            | Self::Group { connection, .. }
            | Self::Place { connection, .. } => connection,
        }
    }

    /// Returns whether the content of the row is visible. `None` for a row without content.
    fn is_open(&self) -> Option<bool> {
        match self {
            Self::Connection { is_open, .. } => *is_open,
            Self::Schema { is_open, .. } | Self::Group { is_open, .. } => Some(*is_open),
            Self::Place { entry, is_open, .. } => {
                (entry.place.kind.opens() == Opens::Places).then_some(*is_open)
            }
            Self::Message { .. } | Self::Relation { .. } | Self::Routine { .. } => None,
        }
    }

    fn depth(&self) -> usize {
        match self {
            Self::Connection { .. } => 0,
            Self::Schema { .. } | Self::Group { .. } => 1,
            Self::Message { depth, .. }
            | Self::Relation { depth, .. }
            | Self::Routine { depth, .. }
            | Self::Place { depth, .. } => *depth,
        }
    }

    /// Identifies the row after the tree has changed.
    fn key(&self) -> String {
        let connection = self.connection();
        match self {
            Self::Connection { .. } => connection.to_string(),
            Self::Message { text, .. } => format!("{connection}/!{text}"),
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

    /// Returns the texts for VoiceOver. The component `Tree` accepts only a name for a row, so
    /// the name also contains the state.
    fn label(&self, connections: &Connections) -> SharedString {
        let name = self.name(connections);
        let open_state = self.is_open().map(|is_open| open_state(is_open).to_owned());
        let texts = [name.to_string()].into_iter().chain(open_state);
        let texts: Vec<_> = texts.chain(self.state(connections)).collect();
        texts.join(", ").into()
    }

    /// Returns what the row shows after its name, as VoiceOver reads it.
    fn state(&self, connections: &Connections) -> Vec<String> {
        let reading = |is_reading: bool| is_reading.then(|| "reading the names".to_owned());
        match self {
            Self::Connection { connection, .. } => {
                let Some(entry) = connections.entry(connection) else {
                    return Vec::new();
                };
                let state = match entry.state {
                    State::Open(_) | State::Store(_) => "connected",
                    State::Connecting(_) => "connecting",
                    State::Closed => "not connected",
                };
                let protection = match entry.saved.profile.is_protected {
                    true if entry.is_protected() => Some("protected"),
                    true => Some("changes allowed"),
                    false => None,
                };
                let product = entry.saved.kind().name();
                let texts = [Some(state), protection, Some(product)];
                texts.into_iter().flatten().map(ToOwned::to_owned).collect()
            }
            Self::Schema { is_reading, .. } => reading(*is_reading).into_iter().collect(),
            Self::Place { entry, .. } if self.is_open().is_none() => {
                entry.count.map(format::rough).into_iter().collect()
            }
            Self::Place { is_reading, .. } => reading(*is_reading).into_iter().collect(),
            Self::Relation { relation, .. } => {
                let rows = relation.estimated_rows.map(format::rough);
                rows.into_iter().collect()
            }
            Self::Message { .. } | Self::Routine { .. } | Self::Group { .. } => Vec::new(),
        }
    }

    /// Returns the name with the kind of the row.
    fn name(&self, connections: &Connections) -> SharedString {
        match self {
            Self::Connection { connection, .. } => connections
                .entry(connection)
                .map(|entry| entry.saved.name.clone())
                .unwrap_or_default(),
            Self::Message { text, .. } => text.clone(),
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
        DatabaseKind::Store(StoreKind::DynamoDb) => "Dy",
        DatabaseKind::Store(StoreKind::Cassandra) => "Ca",
    }
}

/// Returns the icon of a part of a database without SQL.
pub fn place_icon(kind: PlaceKind) -> IconName {
    match kind {
        PlaceKind::Database | PlaceKind::Namespace => IconName::Database,
        PlaceKind::Collection => IconName::Braces,
        PlaceKind::TimeSeries => IconName::ChartLine,
        PlaceKind::View => IconName::Eye,
        PlaceKind::KeySpace => IconName::KeyRound,
        PlaceKind::Label => IconName::CircleDot,
        PlaceKind::RelationshipType => IconName::MoveRight,
        PlaceKind::Index | PlaceKind::SecondaryIndex => IconName::Braces,
        PlaceKind::Alias => IconName::Link,
        PlaceKind::DataStream => IconName::Layers,
        PlaceKind::Table => IconName::Table2,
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
        PlaceKind::Index | PlaceKind::SecondaryIndex => "Indexes",
        PlaceKind::Alias => "Aliases",
        PlaceKind::DataStream => "Data streams",
        PlaceKind::Namespace => "Keyspaces",
        PlaceKind::Table => "Tables",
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

/// Returns the items of the tree for rows in the order of the screen.
fn tree_items(mut rows: &[Row], connections: &Connections) -> Vec<TreeItem> {
    let mut items = Vec::new();
    while let [row, next @ ..] = rows {
        let is_inside = |next: &&Row| next.depth() > row.depth();
        let (content, others) = next.split_at(next.iter().take_while(is_inside).count());
        items.push(
            TreeItem::new(row.key(), row.label(connections))
                .folder(row.is_open().is_some())
                .expanded(row.is_open() == Some(true))
                .children(tree_items(content, connections)),
        );
        rows = others;
    }
    items
}

/// Explains a tree without names below a connection.
fn empty_text(kind: StoreKind) -> &'static str {
    match kind {
        StoreKind::MongoDb => "No collections yet. Create one in a console.",
        StoreKind::Redis => "The server has no database.",
        StoreKind::Neo4j => "No nodes yet. Create one in a console.",
        StoreKind::Search => "No indexes yet. Create one in a console.",
        StoreKind::DynamoDb => "No tables yet. Create one in a console.",
        StoreKind::Cassandra => "No keyspaces yet. Create one in a console.",
    }
}

/// Explains a tree without tables of the user below a connection. Returns `None` if the app
/// could not read a schema, because nobody knows then whether the schema has a table.
fn empty_schemas_text(open: &Open) -> Option<&'static str> {
    let schemas = open.schemas.iter().filter(|entry| !entry.schema.is_system);
    let unread: Vec<_> = schemas.filter(|entry| entry.content.is_none()).collect();
    if open.schemas.is_empty() || unread.iter().any(|entry| entry.is_reading) {
        Some("Reading the tables…")
    } else {
        unread
            .is_empty()
            .then_some("No tables yet. Create one with SQL.")
    }
}

impl Sidebar {
    pub fn new(
        connections: Entity<Connections>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let filter = cx.new(|cx| InputState::new(window, cx).placeholder("Filter the names"));
        let tree = cx.new(|cx| TreeState::new(cx));
        let subscriptions = [
            cx.observe(&tree, |this, _, cx| this.follow_selection(cx)),
            cx.subscribe(&tree, Self::handle_tree),
            cx.observe(&connections, |this, _, cx| this.update_rows(cx)),
            cx.subscribe_in(&filter, window, |this, _, event, window, cx| match event {
                InputEvent::Change => this.update_rows(cx),
                InputEvent::PressEnter { .. } => {
                    this.select_first_match(cx);
                    this.tree.update(cx, |tree, cx| tree.focus(window, cx));
                }
                _ => {}
            }),
        ];
        let mut sidebar = Self {
            connections,
            filter,
            tree,
            closed: HashSet::new(),
            chosen: HashMap::new(),
            rows: Vec::new(),
            selected: None,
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
        self.show_selection(format!("{connection}/{table}"), cx);
    }

    /// Selects a part of a database without SQL, without opening it.
    pub fn select_place(&mut self, connection: &str, place: &Place, cx: &mut Context<Self>) {
        self.show_selection(place_key(connection, place), cx);
    }

    fn show_selection(&mut self, key: String, cx: &mut Context<Self>) {
        let key = SharedString::from(key);
        self.tree.update(cx, |tree, cx| {
            tree.set_selected_index(tree.index_of(&key), cx);
        });
        self.selected = Some(key);
    }

    /// Keeps the key of the row that the user selected in the tree.
    fn follow_selection(&mut self, cx: &App) {
        let selected = self.tree.read(cx).selected_item();
        // Without a selection, the selected row is not visible now, and can return.
        if let Some(item) = selected {
            self.selected = Some(item.id.clone());
        }
    }

    /// Shows or hides the content of the row that the user opened or closed.
    fn handle_tree(&mut self, tree: Entity<TreeState>, event: &TreeEvent, cx: &mut Context<Self>) {
        let (TreeEvent::Expanded(key) | TreeEvent::Collapsed(key)) = event;
        // The tree has other entries only below the row.
        if let Some(position) = tree.read(cx).index_of(key) {
            self.set_open(position, matches!(event, TreeEvent::Expanded(_)), cx);
        }
    }

    fn query(&self, cx: &App) -> String {
        self.filter.read(cx).value().trim().to_lowercase()
    }

    fn update_rows(&mut self, cx: &mut Context<Self>) {
        self.follow_selection(cx);
        let query = self.query(cx);
        let connections = self.connections.read(cx);
        self.rows = connections
            .entries()
            .iter()
            .flat_map(|entry| self.rows_of(entry, &query))
            .collect();
        let items = tree_items(&self.rows, connections);
        self.tree.update(cx, |tree, cx| {
            // The new items have no selection.
            tree.set_items(items, cx);
            let position = self.selected.as_ref().and_then(|key| tree.index_of(key));
            tree.set_selected_index(position, cx);
        });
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
        let connection = Row::Connection {
            connection: id.clone(),
            is_open: entry.is_open().then_some(!is_closed),
        };
        [vec![connection], content].concat()
    }

    /// Returns the schemas and the tables of a database with SQL.
    fn schema_rows(&self, entry: &Entry, open: &Open, query: &str) -> Vec<Row> {
        let id = &entry.saved.id;
        let mut rows = Vec::new();
        // Whether the rows contain more than the schemas of the server.
        let mut has_own_rows = false;
        if let Some(problem) = &open.problem {
            rows.push(message(id, problem.clone(), 1));
            has_own_rows = true;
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
                !has_header || self.is_open(&schema_key(id, name), Some(name) == first)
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
            has_own_rows |= !schema.schema.is_system && (has_header || !content.is_empty());
            rows.extend(content);
        }
        if !has_own_rows
            && query.is_empty()
            && let Some(text) = empty_schemas_text(open)
        {
            rows.insert(0, message(id, text.into(), 1));
        }
        rows
    }

    /// Returns whether the content of a row is visible. `default` counts until the user opens
    /// or closes the row.
    fn is_open(&self, key: &str, default: bool) -> bool {
        self.chosen.get(key).copied().unwrap_or(default)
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
        let mut read = |parent: Option<&PlaceEntry>, depth: usize, rows: &mut Vec<Row>| {
            let list = open.places(parent.map(|entry| &entry.place));
            let entries = list.and_then(|list| list.entries.clone());
            let is_system = parent.is_some_and(|entry| entry.is_system);
            is_reading |=
                !is_system && entries.is_none() && list.is_none_or(|list| list.is_reading);
            if let Some(problem) = list.and_then(|list| list.problem.clone()) {
                rows.push(message(id, problem, depth));
            }
            entries
        };
        let outermost = read(None, 1, &mut rows).unwrap_or_default();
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
            let is_open =
                !query.is_empty() || self.is_open(&group_key(id, title), title != SYSTEM_GROUP);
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
            let is_first = Some(&entry.place) == first.as_ref();
            let is_open = !query.is_empty()
                || !has_header
                || self.is_open(&place_key(id, &entry.place), is_first);
            let mut inner = Vec::new();
            if is_open {
                let depth = if has_header { 2 } else { 1 };
                let places = read(Some(entry), depth, &mut inner).unwrap_or_default();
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
        let is_system = |row: &Row| match row {
            Row::Group { title, .. } => *title == SYSTEM_GROUP,
            Row::Place { entry, .. } => entry.is_system,
            _ => false,
        };
        let has_only_system = rows.iter().filter(|row| row.depth() == 1).all(is_system);
        if has_only_system && query.is_empty() {
            let text = if is_reading {
                "Reading the names…"
            } else {
                empty_text(open.store.kind())
            };
            rows.insert(0, message(id, text.into(), 1));
        }
        rows
    }

    fn select_first_match(&mut self, cx: &mut Context<Self>) {
        let is_name = |row: &Row| {
            let is_other = matches!(row, Row::Connection { .. } | Row::Message { .. });
            row.is_open().is_none() && !is_other
        };
        if let Some(position) = self.rows.iter().position(is_name) {
            self.tree.update(cx, |tree, cx| {
                tree.scroll_to_item(position, ScrollStrategy::Nearest);
                tree.set_selected_index(Some(position), cx);
            });
        }
    }

    /// Performs the main command of a row without content.
    fn open_row(&self, position: usize, cx: &mut Context<Self>) {
        let Some(row) = self.rows.get(position).cloned() else {
            return;
        };
        match row {
            Row::Connection { connection, .. } => {
                let entry = self.connections.read(cx).entry(&connection);
                if entry.is_some_and(|entry| matches!(entry.state, State::Closed)) {
                    cx.emit(SidebarEvent::Connect(connection));
                }
            }
            Row::Place {
                connection, entry, ..
            } if entry.place.kind.opens() != Opens::Places => {
                cx.emit(SidebarEvent::OpenPlace(connection, entry.place));
            }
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
            Row::Place { .. } | Row::Schema { .. } | Row::Group { .. } | Row::Message { .. } => {}
        }
    }

    /// Performs the main command of the selected row. The tree has no command for a name.
    fn confirm(&mut self, cx: &mut Context<Self>) {
        let Some(position) = self.tree.read(cx).selected_index() else {
            return;
        };
        match self.rows.get(position).and_then(Row::is_open) {
            Some(is_open) => self.set_open(position, !is_open, cx),
            None => self.open_row(position, cx),
        }
    }

    /// Shows or hides the content of a row.
    fn set_open(&mut self, position: usize, opens: bool, cx: &mut Context<Self>) {
        // A filter shows all names that match.
        let row = self
            .rows
            .get(position)
            .filter(|_| self.query(cx).is_empty());
        if let Some(row) = row.filter(|row| row.is_open() != Some(opens)).cloned() {
            self.toggle(row, cx);
        }
        self.update_rows(cx);
    }

    fn toggle(&mut self, row: Row, cx: &mut Context<Self>) {
        let key = row.key();
        if let Row::Connection { connection, .. } = row {
            if !self.closed.remove(&connection) {
                self.closed.insert(connection);
            }
            return;
        }
        self.chosen.insert(key, row.is_open() != Some(true));
        self.connections.update(cx, |connections, cx| match row {
            Row::Schema {
                connection, name, ..
            } => connections.read_schema(&connection, &name, cx),
            Row::Place {
                connection, entry, ..
            } => {
                let open = connections.store(&connection);
                let list = open.and_then(|open| open.places(Some(&entry.place)));
                if list.is_none_or(|list| list.entries.is_none() && !list.is_reading) {
                    connections.read_places(&connection, Some(entry.place), cx);
                }
            }
            _ => {}
        });
    }

    fn render_row(&self, position: usize, cx: &mut Context<Self>) -> ListItem {
        let item = ListItem::new(("row", position))
            .h(px(ROW_HEIGHT))
            .p_0()
            .rounded(cx.theme().radius);
        let Some(row) = self.rows.get(position) else {
            return item;
        };
        let line = |depth: usize| {
            h_flex()
                .size_full()
                .min_w_0()
                .gap_1p5()
                .pr_2()
                .pl(px(6. + INDENT * depth as f32))
                .text_size(BODY)
        };
        let group = |line: Div, name: SharedString, is_open: bool, is_reading: bool| {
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
            button_caption(format::rough(number), cx)
                .flex_none()
                .font_family(cx.theme().mono_font_family.clone())
        };
        let content = match row {
            Row::Connection {
                connection,
                is_open,
            } => match self.connections.read(cx).entry(connection) {
                Some(entry) => render_connection(entry, *is_open == Some(true), line(0), cx),
                None => line(0),
            },
            Row::Message { text, depth, .. } => line(*depth)
                // The icon of the row above is over the text.
                .child(div().flex_none().w_1())
                .child(button_caption(text.clone(), cx).truncate()),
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
                if row.is_open().is_some() {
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
        // A click also selects the row, and the tree then shows or hides the content.
        item.child(content)
            .on_click(cx.listener(move |this, _, _, cx| this.open_row(position, cx)))
    }
}

/// Returns an explanation below a connection or a database.
fn message(connection: &ConnectionId, text: SharedString, depth: usize) -> Row {
    Row::Message {
        connection: connection.clone(),
        text,
        depth,
    }
}

/// Adds the content of the row of a connection. `is_open` tells whether its names are visible.
fn render_connection(entry: &Entry, is_open: bool, line: Div, cx: &App) -> Div {
    let theme = cx.theme();
    let color = connection_color(entry.saved.color, cx);
    let is_connected = entry.is_open();
    line.child(chevron(is_open, cx))
        .child(
            button_tag(kind_mark(entry.saved.kind()), color)
                .min_w(MARK_WIDTH)
                .justify_center(),
        )
        .child(
            div()
                .id("connection-name")
                .test_support()
                .flex_1()
                .min_w_0()
                .truncate()
                .when(is_connected, |this| this.font_medium())
                .when(!is_connected, |this| {
                    this.text_color(theme.muted_foreground)
                })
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
        Row::Connection { .. } => {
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
                .when(entry.is_some_and(Entry::is_open), |menu| {
                    let event = SidebarEvent::ReadNames(id.clone());
                    menu.item(item(IconName::RefreshCw, "Read the names again", event))
                })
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
            let first = if row.is_open().is_some() {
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
        Row::Message { .. } => menu,
    }
}

impl Render for Sidebar {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let (rows, sidebar) = (cx.entity(), cx.entity());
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
            .when(self.rows.is_empty(), |this| {
                let text = if self.query(cx).is_empty() {
                    "No connections yet"
                } else {
                    "Nothing has this name"
                };
                this.child(caption(text, cx).flex_none().px_4().py_2())
            })
            .child(
                div()
                    .id("connections")
                    .flex_1()
                    .min_h_0()
                    .key_context(TREE_CONTEXT)
                    .role(Role::Group)
                    .aria_label("Connections")
                    .on_action(cx.listener(|this, _: &Confirm, _, cx| this.confirm(cx)))
                    .child(
                        tree(&self.tree, move |position, _, _, _, cx| {
                            rows.update(cx, |this, cx| this.render_row(position, cx))
                        })
                        .context_menu(move |position, _, menu, _, cx| {
                            match sidebar.read(cx).rows.get(position) {
                                Some(row) => row_menu(menu, &sidebar, row, cx),
                                None => menu,
                            }
                        })
                        .px_1p5(),
                    ),
            )
    }
}
