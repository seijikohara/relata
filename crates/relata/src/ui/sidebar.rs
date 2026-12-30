//! The tree with the connections, their schemas, tables, and functions.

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
use relata_core::{Engine, Relation, RelationKind, Routine, RoutineKind, TableName};

use super::elements::{caption, icon_button, quiet_icon};
use crate::{
    actions::{
        AddConnection, Collapse, Confirm, Expand, SelectNext, SelectPrevious, TREE_CONTEXT,
        dispatch,
    },
    assets::IconName,
    format,
    model::{ConnectionId, Connections, Entry, Open, SchemaEntry, State},
    theme::{BODY, CAPTION, connection_color, protected_color},
};

const ROW_HEIGHT: f32 = 28.;
/// The distance between the levels of the tree.
const INDENT: f32 = 14.;

/// What the user wants to do with a row.
#[derive(Clone, Debug)]
pub enum SidebarEvent {
    Connect(ConnectionId),
    Disconnect(ConnectionId),
    Edit(ConnectionId),
    Duplicate(ConnectionId),
    Delete(ConnectionId),
    OpenSql(ConnectionId),
    OpenTable(ConnectionId, TableName),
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
}

pub struct Sidebar {
    connections: Entity<Connections>,
    filter: Entity<InputState>,
    focus: FocusHandle,
    /// The connections that the user closed in the tree.
    closed: HashSet<ConnectionId>,
    /// The schemas whose state differs from the default. The default is open for
    /// the first schema of a connection.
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
            | Self::Routine { connection, .. } => connection,
        }
    }

    /// Identifies the row after the tree has changed.
    fn key(&self) -> String {
        let connection = self.connection();
        match self {
            Self::Connection(_) => connection.to_string(),
            Self::Message(..) => format!("{connection}/!"),
            Self::Schema { name, .. } => schema_key(connection, name),
            Self::Relation { relation, .. } => format!("{connection}/{}", relation.name),
            Self::Routine { routine, .. } => format!(
                "{connection}/{}.{}({})",
                routine.schema, routine.name, routine.arguments
            ),
        }
    }

    /// Returns the name for VoiceOver.
    fn label(&self, connections: &Connections) -> SharedString {
        match self {
            Self::Connection(id) => match connections.entry(id) {
                Some(entry) => {
                    let state = match entry.state {
                        State::Open(_) => "connected",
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
        }
    }
}

fn schema_key(connection: &str, schema: &str) -> String {
    format!("{connection}//{schema}")
}

/// Returns the short name of a kind of database.
pub fn engine_mark(engine: Engine) -> &'static str {
    match engine {
        Engine::MySql => "My",
        Engine::PostgreSql => "Pg",
        Engine::Sqlite => "Lite",
        Engine::SqlServer => "MS",
    }
}

impl Sidebar {
    pub fn new(
        connections: Entity<Connections>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let filter = cx.new(|cx| InputState::new(window, cx).placeholder("Filter tables"));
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
        let head = Row::Connection(id.clone());
        let matches_name = entry.saved.name.to_lowercase().contains(query);
        let Some(open) = entry.open() else {
            return if matches_name { vec![head] } else { Vec::new() };
        };
        let mut rows = vec![head];
        if query.is_empty() && self.closed.contains(id) {
            return rows;
        }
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
            if schema.schema.is_system && entry.saved.engine() == Engine::Sqlite {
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
        if rows.len() == 1 && !query.is_empty() && !matches_name {
            return Vec::new();
        }
        if rows.len() == 1 && query.is_empty() && open.problem.is_none() {
            rows.push(Row::Message(id.clone(), self.empty_text(open)));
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
        let is_name = |row: &Row| matches!(row, Row::Relation { .. } | Row::Routine { .. });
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
                    Some(State::Open(_)) => self.toggle(position, cx),
                    Some(State::Connecting(_)) | None => {}
                }
            }
            Row::Schema { .. } => self.toggle(position, cx),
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
            Row::Message(..) => {}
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
                self.connections.read(cx).open(id).is_some() && !self.closed.contains(id)
            }
            Row::Schema { is_open, .. } => *is_open,
            _ if !opens => {
                // The key selects the row that contains the table.
                let parent = self.rows[..position]
                    .iter()
                    .rposition(|row| matches!(row, Row::Connection(_) | Row::Schema { .. }));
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
            } => line(1)
                .child(chevron(*is_open, cx))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .text_color(cx.theme().muted_foreground)
                        .child(name.clone()),
                )
                .when(*is_reading, |this| this.child(Spinner::new().xsmall())),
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
                .children(relation.estimated_rows.map(|rows| {
                    caption(format::rough(rows), cx)
                        .flex_none()
                        .font_family(cx.theme().mono_font_family.clone())
                })),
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
        let is_open = entry.open().is_some();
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
                .child(engine_mark(entry.saved.engine())),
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
            State::Open(_) => Some(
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
            let connections = sidebar.read(cx).connections.read(cx);
            let is_closed = connections
                .entry(&id)
                .is_some_and(|entry| matches!(entry.state, State::Closed));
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
                    IconName::FileCode,
                    "New SQL editor",
                    SidebarEvent::OpenSql(id.clone()),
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
                            "No table has this name"
                        } else {
                            "No connections yet"
                        };
                        this.child(caption(text, cx).px_4().py_2())
                    }),
            )
    }
}
