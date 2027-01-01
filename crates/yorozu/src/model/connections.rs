//! The connections, their state, and the names in their databases.

mod places;

use std::{
    sync::{Arc, Weak},
    time::{Duration, Instant, SystemTime},
};

use gpui_kit::{
    App, AppContext as _, AsyncApp, Context, EventEmitter, SharedString, Task, WeakEntity,
};
use yorozu_core::{
    Catalog, ColumnDefinition, Connection, Control, DataStore, DatabaseKind, Engine, Error,
    ForeignKey, Password, Profile, Relation, Routine, Schema, ServerInfo, Session, StoreKind,
    TableName,
};

pub use self::places::{OpenStore, PlaceList};

use super::{ConnectionId, PasswordSource, SavedConnection};
use crate::{secrets::Secrets, store::Store};

const FILE: &str = "connections.json";
/// The number of schemas that the app reads without a request of the user. A
/// server can have thousands of them.
const SCHEMA_LIMIT: usize = 20;
/// The time between two checks of a [`Deadline`]. After the Mac wakes up, a
/// connection accepts changes at most this long.
const DEADLINE_CHECK: Duration = Duration::from_secs(1);

/// All connections of the user.
#[derive(Debug)]
pub struct Connections {
    store: Store,
    secrets: Arc<dyn Secrets>,
    entries: Vec<Entry>,
    /// Whether the app can replace the file. See
    /// [`Loaded::is_replaceable`](crate::store::Loaded::is_replaceable).
    is_replaceable: bool,
}

/// A connection and its state.
#[derive(Debug)]
pub struct Entry {
    pub saved: SavedConnection,
    pub state: State,
}

/// Whether the app is connected.
#[derive(Debug, Default)]
pub enum State {
    #[default]
    Closed,
    /// The value cancels the attempt.
    Connecting(Control),
    Open(Open),
    Store(OpenStore),
}

/// A database that accepted the sign-in.
#[derive(Debug)]
pub enum Opened {
    Sql(Connection),
    Store(DataStore),
}

/// An open connection to a database with SQL.
#[derive(Debug)]
pub struct Open {
    pub connection: Arc<Connection>,
    pub schemas: Vec<SchemaEntry>,
    /// The names for the completion in an editor.
    pub catalog: Catalog,
    /// The reason why the app cannot read the schemas.
    pub problem: Option<SharedString>,
    /// The schema that the app uses if the connection selects none. It stays the same while
    /// it exists, also after the user creates a schema before it.
    first: Option<String>,
    reading: Reading,
    /// The sessions of the editors that changed the names in a transaction that is still open.
    /// The app does not read the names without a request of the user while the list has a
    /// session. A session without an editor does not count, because its transaction ended.
    uncommitted: Vec<Weak<Session>>,
    /// Whether the names changed after the start of the last reading.
    is_outdated: bool,
    permission: Permission,
}

/// Whether the app reads the names now.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Reading {
    #[default]
    Idle,
    Running,
    /// The names can have changed after the start, so the app reads them once more.
    Outdated,
}

/// The time in which a protected connection accepts changes.
#[derive(Debug, Default)]
struct Permission {
    ends_at: Option<Deadline>,
    /// Protects the connection at the end.
    _expiry: Option<Task<()>>,
}

/// The end of a period, on two clocks.
///
/// An [`Instant`] does not advance while the Mac sleeps. The user can change the
/// [`SystemTime`]. The clock that reaches the end first therefore counts.
#[derive(Clone, Copy, Debug)]
struct Deadline {
    instant: Instant,
    time: SystemTime,
}

impl Deadline {
    fn after(period: Duration, instant: Instant, time: SystemTime) -> Self {
        Self {
            instant: instant + period,
            time: time + period,
        }
    }

    /// Returns the time until the end.
    fn remaining(&self, instant: Instant, time: SystemTime) -> Duration {
        let awake = self.instant.saturating_duration_since(instant);
        let real = self.time.duration_since(time).unwrap_or_default();
        awake.min(real)
    }
}

/// A schema and its content.
#[derive(Clone, Debug)]
pub struct SchemaEntry {
    pub schema: Schema,
    /// `None` until the app has read the names.
    pub content: Option<Arc<SchemaContent>>,
    pub is_reading: bool,
}

/// The names in a schema.
#[derive(Clone, Debug, Default)]
pub struct SchemaContent {
    pub relations: Vec<Relation>,
    pub routines: Vec<Routine>,
}

/// Something that happened to a connection.
#[derive(Clone, Debug)]
pub enum ConnectionsEvent {
    Opened(ConnectionId),
    /// The app is not connected any more.
    Closed(ConnectionId),
    Failed(ConnectionId, SharedString),
}

impl EventEmitter<ConnectionsEvent> for Connections {}

impl Opened {
    /// Connects to a database of any kind. The function blocks until the sign-in ends.
    ///
    /// # Errors
    ///
    /// Returns an error if the password command, the SSH tunnel, or the sign-in fails.
    pub fn open(profile: Profile, password: Password, control: &Control) -> Result<Self, Error> {
        Ok(match profile.kind() {
            DatabaseKind::Sql(_) => Self::Sql(Connection::open(profile, password, control)?),
            DatabaseKind::Store(_) => Self::Store(DataStore::open(profile, password, control)?),
        })
    }

    /// Describes the server.
    pub fn info(&self) -> ServerInfo {
        match self {
            Self::Sql(connection) => connection.info().clone(),
            Self::Store(store) => store.info(),
        }
    }

    /// Ends the connection, and waits for the server.
    pub fn close(&self) {
        match self {
            Self::Sql(connection) => {
                connection.close();
            }
            Self::Store(store) => store.close(),
        }
    }
}

impl Entry {
    /// Returns the open connection to a database with SQL.
    pub fn open(&self) -> Option<&Open> {
        match &self.state {
            State::Open(open) => Some(open),
            State::Closed | State::Connecting(_) | State::Store(_) => None,
        }
    }

    /// Returns the open database without SQL.
    pub fn store(&self) -> Option<&OpenStore> {
        match &self.state {
            State::Store(open) => Some(open),
            State::Closed | State::Connecting(_) | State::Open(_) => None,
        }
    }

    /// Returns whether the app is connected.
    pub fn is_open(&self) -> bool {
        matches!(self.state, State::Open(_) | State::Store(_))
    }

    /// Returns whether the connection rejects changes now.
    pub fn is_protected(&self) -> bool {
        match &self.state {
            State::Open(open) => !open.connection.allows_changes(),
            State::Store(open) => !open.store.allows_changes(),
            State::Closed | State::Connecting(_) => self.saved.profile.is_protected,
        }
    }

    /// Returns the time until the connection rejects changes again.
    pub fn remaining_time(&self, cx: &App) -> Option<Duration> {
        let permission = match &self.state {
            State::Open(open) => &open.permission,
            State::Store(open) => &open.permission,
            State::Closed | State::Connecting(_) => return None,
        };
        let now = cx.background_executor().now();
        Some(permission.ends_at?.remaining(now, SystemTime::now()))
    }

    /// Allows or rejects changes. Returns `None` without an open connection.
    fn set_permission(&mut self, permission: Permission) -> Option<()> {
        let allows_changes = permission.ends_at.is_some();
        match &mut self.state {
            State::Open(open) => {
                open.connection.set_allows_changes(allows_changes);
                open.permission = permission;
            }
            State::Store(open) => {
                open.store.set_allows_changes(allows_changes);
                open.permission = permission;
            }
            State::Closed | State::Connecting(_) => return None,
        }
        Some(())
    }
}

impl Open {
    /// Returns the schema that statements use without a qualification.
    pub fn default_schema(&self) -> Option<&SchemaEntry> {
        let name = default_schema_name(&self.connection);
        let mut schemas = self.schemas.iter();
        schemas
            .clone()
            .find(|entry| Some(entry.schema.name.as_str()) == name)
            .or_else(|| schemas.find(|entry| Some(&entry.schema.name) == self.first.as_ref()))
    }

    /// Creates the names for the completion without the content of the schemas.
    fn empty_catalog(connection: &Connection) -> Catalog {
        let schema = default_schema_name(connection).map(str::to_owned);
        Catalog::new(connection.engine(), schema.into_iter().collect())
    }
}

impl Connections {
    /// Reads the connections. The second value names the connections that the app
    /// could not read, and the file that contains them now.
    pub fn load(store: Store, secrets: Arc<dyn Secrets>) -> (Self, Option<String>) {
        let loaded = store.read_list::<SavedConnection>(FILE);
        let entries = loaded
            .content
            .into_iter()
            .map(|saved| Entry {
                saved,
                state: State::Closed,
            })
            .collect();
        let connections = Self {
            store,
            secrets,
            entries,
            is_replaceable: loaded.is_replaceable,
        };
        (connections, loaded.problem)
    }

    /// Returns all connections in the order of the user.
    pub fn entries(&self) -> &[Entry] {
        &self.entries
    }

    /// Returns a connection.
    pub fn entry(&self, id: &str) -> Option<&Entry> {
        self.entries.iter().find(|entry| entry.saved.id == id)
    }

    fn entry_mut(&mut self, id: &str) -> Option<&mut Entry> {
        self.entries.iter_mut().find(|entry| entry.saved.id == id)
    }

    /// Returns the open connection to a database with SQL.
    pub fn open(&self, id: &str) -> Option<&Open> {
        self.entry(id)?.open()
    }

    fn open_mut(&mut self, id: &str) -> Option<&mut Open> {
        match &mut self.entry_mut(id)?.state {
            State::Open(open) => Some(open),
            State::Closed | State::Connecting(_) | State::Store(_) => None,
        }
    }

    /// Returns the place for the passwords.
    pub fn secrets(&self) -> &Arc<dyn Secrets> {
        &self.secrets
    }

    /// Returns whether [`Self::save`] closes a connection, because its settings
    /// are old then.
    pub fn closes(&self, saved: &SavedConnection) -> bool {
        self.entry(&saved.id).is_some_and(|entry| {
            let has_same_target =
                entry.saved.profile == saved.profile && entry.saved.password == saved.password;
            !has_same_target && !matches!(entry.state, State::Closed)
        })
    }

    /// Adds a connection, or replaces the one with the same identifier. See
    /// [`Self::closes`].
    ///
    /// # Errors
    ///
    /// Returns an error if the file is not writable.
    pub fn save(&mut self, saved: SavedConnection, cx: &mut Context<Self>) -> std::io::Result<()> {
        let (id, closes) = (saved.id.clone(), self.closes(&saved));
        match self.entry_mut(&id) {
            Some(entry) => {
                entry.saved = saved;
                if closes {
                    self.disconnect(&id, cx);
                }
            }
            None => self.entries.push(Entry {
                saved,
                state: State::Closed,
            }),
        }
        cx.notify();
        self.write()
    }

    /// Closes a connection, and forgets it with its password.
    ///
    /// # Errors
    ///
    /// Returns an error if the file is not writable.
    pub fn remove(&mut self, id: &str, cx: &mut Context<Self>) -> std::io::Result<()> {
        self.disconnect(id, cx);
        self.entries.retain(|entry| entry.saved.id != id);
        let (secrets, id) = (self.secrets.clone(), id.to_owned());
        cx.background_spawn(async move {
            if let Err(error) = secrets.delete(&id) {
                log::warn!("The password of a deleted connection stays in the Keychain: {error}");
            }
        })
        .detach();
        cx.notify();
        self.write()
    }

    fn write(&self) -> std::io::Result<()> {
        if !self.is_replaceable {
            let problem = format!(
                "{FILE} contains the only copy of connections that Yorozu could not read. Move \
                 the file to another folder, and open Yorozu again."
            );
            return Err(std::io::Error::other(problem));
        }
        let saved: Vec<&SavedConnection> = self.entries.iter().map(|entry| &entry.saved).collect();
        self.store.write(FILE, &saved)
    }

    /// Connects. `password` is the answer of the user if the connection asks
    /// for it.
    pub fn connect(&mut self, id: &str, password: Option<String>, cx: &mut Context<Self>) {
        let secrets = self.secrets.clone();
        let Some(entry) = self.entry_mut(id) else {
            return;
        };
        if !matches!(entry.state, State::Closed) {
            return;
        }
        let control = Control::default();
        entry.state = State::Connecting(control.clone());
        let saved = entry.saved.clone();
        let opening = cx.background_spawn({
            let control = control.clone();
            async move {
                let password = read_password(&saved, password, secrets.as_ref())?;
                Opened::open(saved.profile, password, &control)
                    .map_err(|error| SharedString::from(error.to_string()))
            }
        });
        let id = ConnectionId::from(id.to_owned());
        cx.spawn(async move |this, cx| {
            let result = opening.await;
            // The window can be closed.
            let _ = this.update(cx, |this, cx| {
                this.finish_connecting(id, &control, result, cx);
            });
        })
        .detach();
        cx.notify();
    }

    fn finish_connecting(
        &mut self,
        id: ConnectionId,
        control: &Control,
        result: Result<Opened, SharedString>,
        cx: &mut Context<Self>,
    ) {
        // The user can have canceled the attempt, or deleted the connection.
        let Some(entry) = self.entry_mut(&id).filter(|_| !control.is_canceled()) else {
            if let Ok(opened) = result {
                cx.background_spawn(async move { opened.close() }).detach();
            }
            return;
        };
        match result {
            Ok(opened) => self.finish(id, opened, cx),
            Err(error) => {
                entry.state = State::Closed;
                cx.emit(ConnectionsEvent::Failed(id, error));
                cx.notify();
            }
        }
    }

    /// Uses a database that accepted the sign-in.
    fn finish(&mut self, id: ConnectionId, opened: Opened, cx: &mut Context<Self>) {
        let Some(entry) = self.entry_mut(&id) else {
            return;
        };
        entry.state = match opened {
            Opened::Sql(connection) => State::Open(Open {
                catalog: Open::empty_catalog(&connection),
                connection: Arc::new(connection),
                schemas: Vec::new(),
                problem: None,
                first: None,
                reading: Reading::default(),
                uncommitted: Vec::new(),
                is_outdated: false,
                permission: Permission::default(),
            }),
            Opened::Store(store) => State::Store(OpenStore::new(store)),
        };
        self.refresh(&id, cx);
        cx.emit(ConnectionsEvent::Opened(id));
        cx.notify();
    }

    /// Ends a connection, or cancels the attempt to connect.
    pub fn disconnect(&mut self, id: &str, cx: &mut Context<Self>) {
        let Some(entry) = self.entry_mut(id) else {
            return;
        };
        let id = entry.saved.id.clone();
        match std::mem::take(&mut entry.state) {
            State::Closed => return,
            State::Connecting(control) => control.cancel(),
            // The functions wait for the server.
            State::Open(open) => {
                cx.background_spawn(async move { open.connection.close() })
                    .detach();
            }
            State::Store(open) => {
                cx.background_spawn(async move { open.store.close() })
                    .detach();
            }
        }
        cx.emit(ConnectionsEvent::Closed(id));
        cx.notify();
    }

    /// Ends all connections. The task ends when the servers have answered.
    pub fn close_all(&mut self, cx: &mut Context<Self>) -> Task<()> {
        let closing: Vec<Task<()>> = self
            .entries
            .iter_mut()
            .filter_map(|entry| match std::mem::take(&mut entry.state) {
                State::Open(open) => Some(cx.background_spawn(async move {
                    open.connection.close();
                })),
                State::Store(open) => Some(cx.background_spawn(async move { open.store.close() })),
                State::Connecting(control) => {
                    control.cancel();
                    None
                }
                State::Closed => None,
            })
            .collect();
        cx.background_spawn(async move {
            for closing in closing {
                closing.await;
            }
        })
    }

    /// Allows changes in a protected connection for a time.
    pub fn allow_changes(&mut self, id: &str, time: Duration, cx: &mut Context<Self>) {
        let executor = cx.background_executor().clone();
        let deadline = Deadline::after(time, executor.now(), SystemTime::now());
        let expiry = cx.spawn({
            let id = id.to_owned();
            async move |this, cx| {
                loop {
                    let remaining = deadline.remaining(executor.now(), SystemTime::now());
                    if remaining.is_zero() {
                        break;
                    }
                    executor.timer(remaining.min(DEADLINE_CHECK)).await;
                }
                let _ = this.update(cx, |this, cx| this.protect(&id, cx));
            }
        });
        let permission = Permission {
            ends_at: Some(deadline),
            _expiry: Some(expiry),
        };
        self.entry_mut(id)
            .and_then(|entry| entry.set_permission(permission));
        cx.notify();
    }

    /// Rejects changes in a protected connection again.
    pub fn protect(&mut self, id: &str, cx: &mut Context<Self>) {
        self.entry_mut(id)
            .and_then(|entry| entry.set_permission(Permission::default()));
        cx.notify();
    }

    /// Reads the names in the database again, also during an open transaction. The previous
    /// names stay until the answer. During another reading, the app reads once more at its end.
    pub fn refresh(&mut self, id: &str, cx: &mut Context<Self>) {
        self.read_places(id, None, cx);
        let Some(open) = self.open_mut(id) else {
            return;
        };
        open.is_outdated = false;
        if open.reading != Reading::Idle {
            open.reading = Reading::Outdated;
            return;
        }
        open.reading = Reading::Running;
        let connection = open.connection.clone();
        let id = ConnectionId::from(id.to_owned());
        cx.spawn(async move |this, cx| {
            loop {
                let reading = cx.background_spawn({
                    let connection = connection.clone();
                    async move { connection.main().schemas(&Control::default()) }
                });
                let result = reading.await;
                let names = this.update(cx, |this, cx| {
                    this.set_schemas(&id, &connection, result, cx)
                });
                for name in names.unwrap_or_default() {
                    read_schema(&this, &id, &connection, name, cx).await;
                }
                let repeats = this.update(cx, |this, _| this.finish_reading(&id, &connection));
                if !repeats.unwrap_or(false) {
                    break;
                }
            }
        })
        .detach();
    }

    /// Ends a reading of the names. Returns whether the names can have changed meanwhile.
    fn finish_reading(&mut self, id: &str, connection: &Arc<Connection>) -> bool {
        let Some(open) = self.open_mut(id).filter(|open| open.is(connection)) else {
            return false;
        };
        let repeats = open.reading == Reading::Outdated;
        open.reading = if repeats {
            Reading::Running
        } else {
            Reading::Idle
        };
        repeats
    }

    /// Reads the names again after statements of an editor changed them.
    ///
    /// The main session does not see the changes of an open transaction, and can wait for its
    /// locks. All tabs with tables use the main session. The app therefore waits until no
    /// transaction with changed names is open in any editor of the connection, and then reads
    /// the names once.
    ///
    /// Call the function after each run, after the end of a transaction, and after the end of
    /// an editor. Pass the last handle of the editor if the editor is closed, because the
    /// session and its transaction end with the handle.
    pub fn follow_session(
        &mut self,
        id: &str,
        session: Arc<Session>,
        changed_names: bool,
        cx: &mut Context<Self>,
    ) {
        let Some(open) = self.open_mut(id) else {
            return;
        };
        if changed_names && session.is_in_transaction() {
            let own = Arc::downgrade(&session);
            if !open.uncommitted.iter().any(|other| other.ptr_eq(&own)) {
                open.uncommitted.push(own);
            }
        } else {
            open.is_outdated |= changed_names;
        }
        drop(session);
        let count = open.uncommitted.len();
        open.uncommitted.retain(|session| {
            let session = session.upgrade();
            session.is_some_and(|session| session.is_in_transaction())
        });
        open.is_outdated |= open.uncommitted.len() < count;
        if open.is_outdated && open.uncommitted.is_empty() {
            self.refresh(id, cx);
        }
    }

    /// Reads the names in a schema that the app did not read at the start.
    pub fn read_schema(&mut self, id: &str, schema: &str, cx: &mut Context<Self>) {
        let Some(open) = self.open(id) else {
            return;
        };
        let connection = open.connection.clone();
        let is_known = |entry: &SchemaEntry| entry.is_reading || entry.content.is_some();
        if open
            .schemas
            .iter()
            .any(|entry| entry.schema.name == schema && is_known(entry))
        {
            return;
        }
        let (id, schema) = (ConnectionId::from(id.to_owned()), schema.to_owned());
        cx.spawn(async move |this, cx| read_schema(&this, &id, &connection, schema, cx).await)
            .detach();
    }

    /// Stores the schemas, and returns the names of those to read next.
    fn set_schemas(
        &mut self,
        id: &str,
        connection: &Arc<Connection>,
        result: Result<Vec<Schema>, Error>,
        cx: &mut Context<Self>,
    ) -> Vec<String> {
        cx.notify();
        let Some(open) = self.open_mut(id).filter(|open| open.is(connection)) else {
            return Vec::new();
        };
        let schemas = match result {
            Ok(schemas) => schemas,
            Err(error) => {
                open.problem = Some(error.to_string().into());
                return Vec::new();
            }
        };
        open.problem = None;
        let mut previous = std::mem::take(&mut open.schemas);
        open.schemas = schemas
            .into_iter()
            .map(|schema| {
                let position = previous
                    .iter()
                    .position(|entry| entry.schema.name == schema.name);
                let known = position.map(|position| previous.remove(position));
                SchemaEntry {
                    schema,
                    is_reading: known.as_ref().is_some_and(|entry| entry.is_reading),
                    content: known.and_then(|entry| entry.content),
                }
            })
            .collect();
        // The completion forgets the schemas that do not exist any more. The app reads the
        // content of the other ones next.
        if !previous.is_empty() {
            open.catalog = Open::empty_catalog(connection);
        }
        for entry in &open.schemas {
            open.catalog.add_schema(&entry.schema.name);
        }
        let user_schemas = open.schemas.iter().filter(|entry| !entry.schema.is_system);
        let names: Vec<&String> = user_schemas.map(|entry| &entry.schema.name).collect();
        if !open
            .first
            .as_ref()
            .is_some_and(|first| names.contains(&first))
        {
            open.first = names.first().map(|name| (*name).clone());
        }
        let is_known = |entry: &SchemaEntry| entry.is_reading || entry.content.is_some();
        let first = open.default_schema();
        let first_name = first.map(|entry| &entry.schema.name);
        let others = open
            .schemas
            .iter()
            .filter(|entry| !entry.schema.is_system || is_known(entry))
            .filter(|entry| Some(&entry.schema.name) != first_name);
        // The user can have opened a schema after the limit.
        first
            .into_iter()
            .chain(others)
            .enumerate()
            .filter(|(position, entry)| *position < SCHEMA_LIMIT || is_known(entry))
            .map(|(_, entry)| entry.schema.name.clone())
            .collect()
    }

    fn schema_mut(
        &mut self,
        id: &str,
        connection: &Arc<Connection>,
        schema: &str,
    ) -> Option<&mut SchemaEntry> {
        let open = self.open_mut(id).filter(|open| open.is(connection))?;
        open.schemas
            .iter_mut()
            .find(|entry| entry.schema.name == schema)
    }
}

impl Open {
    fn is(&self, connection: &Arc<Connection>) -> bool {
        Arc::ptr_eq(&self.connection, connection)
    }
}

/// Returns the schema that a new session uses.
fn default_schema_name(connection: &Connection) -> Option<&str> {
    match connection.engine() {
        Engine::MySql => connection.info().database.as_deref(),
        Engine::PostgreSql => Some("public"),
        Engine::Sqlite => Some("main"),
        Engine::SqlServer => Some("dbo"),
    }
}

/// Reads the names in one schema.
async fn read_schema(
    this: &WeakEntity<Connections>,
    id: &str,
    connection: &Arc<Connection>,
    schema: String,
    cx: &mut AsyncApp,
) {
    let mark = |is_reading, cx: &mut AsyncApp| {
        let _ = this.update(cx, |this, cx| {
            if let Some(entry) = this.schema_mut(id, connection, &schema) {
                entry.is_reading = is_reading;
                cx.notify();
            }
        });
    };
    mark(true, cx);
    let reading = cx.background_spawn({
        let (connection, schema) = (connection.clone(), schema.clone());
        async move { read_content(&connection, &schema) }
    });
    match reading.await {
        Ok((content, columns, foreign_keys)) => {
            let _ = this.update(cx, |this, _| {
                if let Some(entry) = this.schema_mut(id, connection, &schema) {
                    entry.content = Some(Arc::new(content));
                }
                if let Some(open) = this.open_mut(id).filter(|open| open.is(connection)) {
                    open.catalog.set_schema(&schema, columns, foreign_keys);
                }
            });
        }
        Err(error) => log::warn!("The names in the schema {schema} are not available: {error}"),
    }
    mark(false, cx);
}

/// The names in a schema, the columns of its tables, and its references.
type Names = (
    SchemaContent,
    Vec<(TableName, Vec<ColumnDefinition>)>,
    Vec<ForeignKey>,
);

fn read_content(connection: &Connection, schema: &str) -> Result<Names, Error> {
    let (session, control) = (connection.main(), Control::default());
    let content = SchemaContent {
        relations: session.relations(schema, &control)?,
        routines: session.routines(schema, &control)?,
    };
    let columns = session.columns(schema, &control)?;
    Ok((content, columns, session.foreign_keys(schema, &control)?))
}

fn read_password(
    saved: &SavedConnection,
    entered: Option<String>,
    secrets: &dyn Secrets,
) -> Result<Password, SharedString> {
    // DynamoDB accepts no connection without a key.
    let (secret, advice) = match saved.kind() {
        DatabaseKind::Store(StoreKind::DynamoDb) => ("secret access key", ""),
        _ => (
            "password",
            " If the server needs no password, select “No password”.",
        ),
    };
    match &saved.password {
        PasswordSource::None => Ok(Password::none()),
        PasswordSource::Ask => Ok(entered.map_or_else(Password::none, Password::text)),
        PasswordSource::Command(command) => Ok(Password::command(command.clone())),
        PasswordSource::Keychain => match secrets.read(&saved.id) {
            Ok(Some(password)) => Ok(Password::text(password)),
            Ok(None) => Err(format!(
                "The Keychain has no {secret} for this connection. Edit the connection, and \
                 enter the {secret} again.{advice}"
            )
            .into()),
            Err(error) => Err(format!(
                "Yorozu cannot read the {secret} in the Keychain: {error}. Allow the access, or \
                 enter the {secret} again."
            )
            .into()),
        },
    }
}

#[cfg(test)]
mod tests {
    use std::{fs::Permissions, os::unix::fs::PermissionsExt as _, path::Path};

    use yorozu_core::{Server, Target, Tls};

    use super::*;
    use crate::secrets::Memory;

    #[test]
    fn the_first_clock_at_the_end_counts() {
        let minutes = |minutes: u64| Duration::from_secs(minutes * 60);
        let (instant, time) = (Instant::now(), SystemTime::now());
        let deadline = Deadline::after(minutes(15), instant, time);
        let remaining = |awake: u64, real: u64| {
            deadline.remaining(instant + minutes(awake), time + minutes(real))
        };
        assert_eq!(remaining(0, 0), minutes(15));
        assert_eq!(remaining(5, 5), minutes(10));
        // The Mac slept for the night.
        assert_eq!(remaining(1, 600), Duration::ZERO);
        // The user set the clock back.
        let earlier = time - minutes(60);
        assert_eq!(
            deadline.remaining(instant + minutes(15), earlier),
            Duration::ZERO
        );
    }

    #[test]
    fn a_missing_secret_has_the_name_of_its_field() {
        let server = Server {
            host: "db".to_owned(),
            port: 443,
            user: String::new(),
            database: None,
            tls: Tls::Off,
            tunnel: None,
        };
        for (target, expected) in [
            (Target::Redis(server.clone()), "no password"),
            (Target::DynamoDb(server), "no secret access key"),
        ] {
            let mut saved = SavedConnection::new("Shop", 1, Profile::new(target));
            saved.password = PasswordSource::Keychain;
            let problem = read_password(&saved, None, &Memory::default()).unwrap_err();
            assert!(problem.contains(expected), "{problem}");
            // DynamoDB accepts no connection without a key.
            let is_optional = problem.contains("select “No password”");
            assert_eq!(is_optional, expected == "no password", "{problem}");
        }
    }

    const DAMAGED: &str = r#"{ "id": "2", "name": "Old shop", "color": "green", "extra": [1] }"#;

    fn load(folder: &Path) -> (Vec<String>, Option<String>) {
        let store = Store::in_folder(folder);
        let (connections, problem) = Connections::load(store, Arc::new(Memory::default()));
        let entries = connections.entries().iter();
        let names = entries.map(|entry| entry.saved.name.to_string()).collect();
        (names, problem)
    }

    /// Returns the files that contain the settings of the damaged connection.
    fn files_with_damage(folder: &Path) -> Vec<String> {
        let files = std::fs::read_dir(folder).unwrap();
        files
            .map(|file| file.unwrap())
            .filter(|file| {
                let text = std::fs::read_to_string(file.path()).unwrap();
                text.contains("Old shop") && text.contains("extra")
            })
            .map(|file| file.file_name().to_string_lossy().into_owned())
            .collect()
    }

    #[test]
    fn a_damaged_connection_does_not_hide_the_others() {
        let folder = tempfile::tempdir().unwrap();
        let shop = SavedConnection::for_file(Path::new("/shop.db"), 1);
        let games = SavedConnection::for_file(Path::new("/games.db"), 2);
        let text = format!(
            "[{}, {DAMAGED}, {}]",
            serde_json::to_string(&shop).unwrap(),
            serde_json::to_string(&games).unwrap()
        );
        std::fs::write(folder.path().join(FILE), text).unwrap();

        let (names, problem) = load(folder.path());
        assert_eq!(names, ["shop", "games"]);
        let problem = problem.unwrap();
        assert!(problem.contains("Old shop"), "{problem}");
        let files = files_with_damage(folder.path());
        assert_eq!(files.len(), 1, "{files:?}");
        assert!(files[0].starts_with("connections-damaged-"), "{files:?}");
        assert!(problem.contains(&files[0]), "{problem}");

        // The next start has nothing to report.
        assert_eq!(load(folder.path()), (names, None));
        assert_eq!(files_with_damage(folder.path()), files);
    }

    #[test]
    fn the_only_copy_of_a_damaged_connection_stays() {
        let folder = tempfile::tempdir().unwrap();
        std::fs::write(folder.path().join(FILE), format!("[{DAMAGED}]")).unwrap();
        // The app cannot create another file in this folder.
        let set_writable = |is_writable: bool| {
            let mode = if is_writable { 0o700 } else { 0o500 };
            std::fs::set_permissions(folder.path(), Permissions::from_mode(mode)).unwrap();
        };
        set_writable(false);
        let store = Store::in_folder(folder.path());
        let (connections, problem) = Connections::load(store, Arc::new(Memory::default()));
        set_writable(true);
        assert!(problem.unwrap().contains("could not move"));
        assert!(connections.write().is_err());
        assert_eq!(files_with_damage(folder.path()), [FILE]);
    }

    #[test]
    fn a_file_without_a_list_stays_available() {
        let folder = tempfile::tempdir().unwrap();
        std::fs::write(folder.path().join(FILE), format!("[{DAMAGED}")).unwrap();
        let (names, problem) = load(folder.path());
        assert!(names.is_empty());
        assert!(problem.unwrap().contains("connections-damaged-"));
        assert_eq!(files_with_damage(folder.path()).len(), 1);
    }
}
