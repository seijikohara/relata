//! The table or the statement of a side.

use std::sync::Arc;

use gpui_kit::{
    App, AppContext as _, Context, Entity, SharedString, Subscription, Window,
    component::{
        input::EditorState,
        select::{SearchableVec, SelectEvent, SelectItem, SelectState},
    },
};
use yorozu_core::{
    Connection, Control, Error, Event, RelationKind, Statement, TableName, TableQuery, plan_script,
};

use super::{CompareTab, Loaded, ROW_LIMIT};
use crate::model::{ConnectionId, Connections};

/// The first content of a side.
#[derive(Clone, Debug, Default)]
pub struct Start {
    pub connection: Option<ConnectionId>,
    pub table: Option<TableName>,
    /// The statement for a side without a table.
    pub sql: SharedString,
}

/// What a side compares.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum Source {
    Table(Option<TableName>),
    /// The statement in the editor.
    Sql,
}

/// A table in the list.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Choice {
    title: SharedString,
    table: TableName,
}

impl SelectItem for Choice {
    type Value = TableName;

    fn title(&self) -> SharedString {
        self.title.clone()
    }

    fn value(&self) -> &TableName {
        &self.table
    }
}

pub(super) type Tables = SelectState<SearchableVec<Choice>>;

/// The fields of a side.
pub(super) struct Input {
    pub id: Option<ConnectionId>,
    pub source: Source,
    pub tables: Entity<Tables>,
    /// The tables that the list has now.
    choices: Vec<Choice>,
    pub editor: Entity<EditorState>,
    _subscription: Subscription,
}

/// Everything that the background needs to read a side.
pub(super) struct Reading {
    connection: Arc<Connection>,
    query: Query,
}

enum Query {
    Table(TableName),
    Sql(Statement),
}

impl Input {
    pub fn new(
        side: usize,
        start: Start,
        window: &mut Window,
        cx: &mut Context<CompareTab>,
    ) -> Self {
        let tables = cx.new(|cx| {
            SelectState::new(SearchableVec::new(Vec::new()), None, window, cx).searchable(true)
        });
        let source = if start.table.is_none() && !start.sql.is_empty() {
            Source::Sql
        } else {
            Source::Table(start.table)
        };
        let editor = cx.new(|cx| {
            EditorState::new(window, cx)
                .language("sql")
                .line_number(false)
                .auto_close(true)
                .placeholder("Write a statement that returns rows")
                .default_value(start.sql)
        });
        let subscription = cx.subscribe(&tables, move |this, _, event, cx| {
            let SelectEvent::Confirm(table) = event;
            this.inputs[side].source = Source::Table(table.clone());
            cx.notify();
        });
        Self {
            id: start.connection,
            source,
            tables,
            choices: Vec::new(),
            editor,
            _subscription: subscription,
        }
    }

    /// Returns what the user selected, or explains what is missing.
    pub fn request(&self, connections: &Entity<Connections>, cx: &App) -> Result<Reading, String> {
        let connections = connections.read(cx);
        let id = self
            .id
            .as_ref()
            .ok_or("Select a connection on both sides.")?;
        let open = connections
            .open(id)
            .ok_or("Connect to the databases of both sides first.")?;
        let connection = open.connection.clone();
        let query = match &self.source {
            Source::Table(table) => {
                Query::Table(table.clone().ok_or("Select a table on both sides.")?)
            }
            Source::Sql => {
                let text = self.editor.read(cx).value();
                let all = 0..text.len();
                // Without changes, a statement that writes has a refusal.
                let mut statements = plan_script(connection.engine(), &text, all, false);
                let one = "Write exactly one statement that returns rows.";
                let statement = statements
                    .pop()
                    .filter(|_| statements.is_empty())
                    .ok_or(one)?;
                if statement.refusal.is_some() {
                    return Err("A comparison runs only statements that read data.".to_owned());
                }
                Query::Sql(statement.statement)
            }
        };
        Ok(Reading { connection, query })
    }
}

impl Reading {
    /// Reads the rows. The function blocks.
    pub fn read(self, control: &Control) -> Result<Loaded, Error> {
        // The other tabs can read rows at the same time.
        let session = self.connection.open_session(control)?;
        match self.query {
            Query::Table(name) => {
                let structure = session.table(&name, control)?;
                let query = TableQuery {
                    page_size: ROW_LIMIT,
                    ..TableQuery::default()
                };
                let page = session.table_page(&structure, &query, None, control)?;
                Ok(Loaded {
                    structure: Some(structure),
                    columns: page.columns,
                    is_complete: page.next.is_none(),
                    rows: page.rows,
                })
            }
            Query::Sql(statement) => {
                let mut results = 0;
                let (mut columns, mut rows) = (Vec::new(), Vec::new());
                let outcome =
                    session.run(&statement, ROW_LIMIT, control, &mut |event| match event {
                        Event::Columns(found) => {
                            results += 1;
                            columns = found.to_vec();
                            rows.clear();
                        }
                        Event::Rows(found) => rows.extend(found),
                        _ => {}
                    })?;
                if results != 1 {
                    return Err(Error::NotPossible(
                        "Write exactly one statement that returns rows.".to_owned(),
                    ));
                }
                Ok(Loaded {
                    structure: None,
                    columns,
                    rows,
                    is_complete: outcome.rest.is_none(),
                })
            }
        }
    }
}

impl CompareTab {
    /// Offers the tables that the app knows now. After another connection, a
    /// table with the same name stays selected.
    pub(super) fn update_tables(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        for side in 0..self.inputs.len() {
            let choices = self.choices(side, cx);
            let input = &mut self.inputs[side];
            if input.choices == choices {
                continue;
            }
            input.choices.clone_from(&choices);
            if let Source::Table(Some(table)) = &input.source
                && !choices.is_empty()
            {
                let same = choices.iter().find(|choice| choice.table == *table);
                let same_name = || {
                    let mut choices = choices.iter();
                    choices.find(|choice| choice.table.name == table.name)
                };
                let found = same.or_else(same_name).map(|choice| choice.table.clone());
                input.source = Source::Table(found);
            }
            let selected = match &input.source {
                Source::Table(table) => table.clone(),
                Source::Sql => None,
            };
            input.tables.update(cx, |tables, cx| {
                tables.set_items(SearchableVec::new(choices), window, cx);
                match &selected {
                    Some(table) => tables.set_selected_value(table, window, cx),
                    None => tables.set_selected_index(None, window, cx),
                }
            });
        }
        cx.notify();
    }

    fn choices(&self, side: usize, cx: &App) -> Vec<Choice> {
        let connections = self.connections.read(cx);
        let id = self.inputs[side].id.as_ref();
        let Some(open) = id.and_then(|id| connections.open(id)) else {
            return Vec::new();
        };
        let default = open.default_schema().map(|entry| &entry.schema.name);
        open.schemas
            .iter()
            .filter(|entry| !entry.schema.is_system)
            .filter_map(|entry| entry.content.as_ref())
            .flat_map(|content| &content.relations)
            .map(|relation| {
                let table = relation.name.clone();
                let is_default = Some(&table.schema) == default;
                let name = if is_default {
                    table.name.clone()
                } else {
                    table.to_string()
                };
                let title = if relation.kind == RelationKind::Table {
                    name
                } else {
                    format!("{name} (view)")
                };
                Choice {
                    title: title.into(),
                    table,
                }
            })
            .collect()
    }

    /// Selects the connection of a side.
    pub(super) fn set_connection(
        &mut self,
        side: usize,
        id: ConnectionId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.inputs[side].id = Some(id.clone());
        if self.connections.read(cx).open(&id).is_none() {
            cx.emit(super::CompareEvent::Connect(id));
        }
        // The other database can have the same names.
        self.inputs[side].choices.clear();
        self.update_tables(window, cx);
    }

    pub(super) fn set_source(&mut self, side: usize, is_sql: bool, cx: &mut Context<Self>) {
        let input = &mut self.inputs[side];
        input.source = if is_sql {
            Source::Sql
        } else {
            Source::Table(input.tables.read(cx).selected_value().cloned())
        };
        cx.notify();
    }
}
