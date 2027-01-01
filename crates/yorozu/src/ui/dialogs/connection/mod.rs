//! The dialog with the settings of a connection.

mod render;
mod warning;

use std::{path::PathBuf, rc::Rc, time::Instant};

use gpui_kit::{
    AnyElement, App, AppContext as _, Context, Div, Entity, Focusable as _,
    InteractiveElement as _, IntoElement, ParentElement as _, PathPromptOptions, Render,
    SharedString, StatefulInteractiveElement as _, Styled as _, Subscription, Window,
    component::{
        ActiveTheme as _, Disableable as _, Icon, Sizable as _, WindowExt as _,
        button::{Button, ButtonVariants as _},
        checkbox::Checkbox,
        dialog::DialogId,
        form::Field,
        h_flex,
        input::{Input, InputContentType, InputEvent, InputState, Textarea, TextareaState},
        v_flex,
    },
    div,
    prelude::FluentBuilder as _,
    px,
};
use yorozu_core::{
    Cluster, Control, DatabaseKind, Engine, Password, Profile, Server, StoreKind, Target, Tls,
    Tunnel,
};

use super::{Dialog, ask_to_discard, choice, form};
use crate::{
    assets::IconName,
    format,
    model::{
        Address, ConnectionId, Connections, Opened, PasswordSource, SavedConnection, parse_address,
    },
    theme::{BODY, CONNECTION_COLOR_COUNT, CONNECTION_COLOR_NAMES, connection_color},
};

const WIDTH: f32 = 660.;
const LABEL_WIDTH: f32 = 120.;
/// The databases, in the order of the choice.
const KINDS: [DatabaseKind; 8] = [
    DatabaseKind::Sql(Engine::PostgreSql),
    DatabaseKind::Sql(Engine::MySql),
    DatabaseKind::Sql(Engine::SqlServer),
    DatabaseKind::Sql(Engine::Sqlite),
    DatabaseKind::Store(StoreKind::MongoDb),
    DatabaseKind::Store(StoreKind::Redis),
    DatabaseKind::Store(StoreKind::Neo4j),
    DatabaseKind::Store(StoreKind::Search),
];
const LOCAL_HOST: &str = "127.0.0.1";
/// The port of Neo4j for encrypted requests. The default port accepts no encryption.
const NEO4J_TLS_PORT: u16 = 7473;

/// The place of the password, without its value.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Source {
    Keychain,
    Ask,
    Command,
    None,
}

const SOURCES: [(Source, &str); 4] = [
    (Source::Keychain, "Keep in the Keychain"),
    (Source::Ask, "Ask each time"),
    (Source::Command, "Run a command"),
    (Source::None, "No password"),
];

/// The choices for the encryption, in the order of the choice.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Encryption {
    Verified,
    Unverified,
    Off,
}

const ENCRYPTIONS: [(Encryption, &str); 3] = [
    (Encryption::Verified, "Check the certificate"),
    (Encryption::Unverified, "Encrypt only"),
    (Encryption::Off, "Off"),
];

/// The result of the last test.
#[derive(Debug, Default)]
enum Test {
    #[default]
    None,
    Running(Control),
    Passed(SharedString),
    Failed(SharedString),
}

/// Explains what the user loses if a connection ends now.
pub type WorkOf = Rc<dyn Fn(&ConnectionId, &App) -> Option<String>>;

/// The fields of the dialog.
struct Form {
    connections: Entity<Connections>,
    work_of: WorkOf,
    dialog: Option<DialogId>,
    /// Whether the Keychain stores the password now.
    is_saving: bool,
    /// Whether the user adds a connection. A copy of a connection is not new, because
    /// the original tells whether the server needs a password.
    is_new: bool,
    /// The connection before the change.
    saved: SavedConnection,
    kind: DatabaseKind,
    color: u8,
    source: Source,
    /// Whether the app selected “No password” because of a URL. The next URL can change the
    /// source back to the Keychain.
    has_automatic_source: bool,
    encryption: Encryption,
    is_protected: bool,
    /// Whether the DNS contains the servers of a MongoDB cluster.
    is_seed_list: bool,
    url: Entity<InputState>,
    /// The number of characters in the URL before the last change.
    url_length: usize,
    name: Entity<InputState>,
    file: Entity<InputState>,
    host: Entity<InputState>,
    port: Entity<InputState>,
    user: Entity<InputState>,
    database: Entity<InputState>,
    /// More settings of a MongoDB cluster.
    options: Entity<InputState>,
    password: Entity<InputState>,
    command: Entity<InputState>,
    ca_file: Entity<InputState>,
    tunnel: Entity<InputState>,
    tunnel_arguments: Entity<InputState>,
    startup: Entity<TextareaState>,
    test: Test,
    problem: Option<SharedString>,
    _subscriptions: Vec<Subscription>,
}

/// Asks for the settings of a new connection.
pub fn add(connections: &Entity<Connections>, window: &mut Window, cx: &mut App) {
    let color = next_color(connections, cx);
    let server = Server {
        host: String::new(),
        port: 0,
        user: String::new(),
        database: None,
        tls: Tls::Verified { ca_file: None },
        tunnel: None,
    };
    let mut saved = SavedConnection::new("", color, Profile::new(Target::PostgreSql(server)));
    saved.password = PasswordSource::Keychain;
    let work_of: WorkOf = Rc::new(|_, _| None);
    open("Add a connection", saved, connections, work_of, window, cx);
}

/// Shows the settings of an existing connection. If the new settings end the
/// connection, the user has to confirm the loss of `work_of` first.
pub fn edit(
    connections: &Entity<Connections>,
    saved: SavedConnection,
    work_of: WorkOf,
    window: &mut Window,
    cx: &mut App,
) {
    open(
        "Edit the connection",
        saved,
        connections,
        work_of,
        window,
        cx,
    );
}

/// Returns the first color that no connection has.
pub fn next_color(connections: &Entity<Connections>, cx: &App) -> u8 {
    let entries = connections.read(cx).entries();
    let count = entries.len();
    let is_free = |color: &u8| entries.iter().all(|entry| entry.saved.color != *color);
    (0..CONNECTION_COLOR_COUNT as u8)
        .find(is_free)
        .unwrap_or((count % CONNECTION_COLOR_COUNT) as u8)
}

fn open(
    title: &'static str,
    saved: SavedConnection,
    connections: &Entity<Connections>,
    work_of: WorkOf,
    window: &mut Window,
    cx: &mut App,
) {
    let form = cx.new(|cx| Form::new(connections.clone(), saved, work_of, window, cx));
    let (ready, running, saving) = (form.clone(), form.clone(), form.clone());
    let focus = form.read(cx).url.focus_handle(cx);
    let dialog = Dialog::new(title, "Save")
        .width(WIDTH)
        .ready_when(move |cx| ready.read(cx).read(cx).is_ok())
        .open_while(move |cx| running.read(cx).is_saving)
        .open(
            form.clone(),
            Some(focus),
            move |window, cx| {
                saving.update(cx, |form, cx| form.ask_and_save(window, cx));
                // The dialog closes after the Keychain has the password.
                false
            },
            window,
            cx,
        );
    form.update(cx, |form, _| form.dialog = Some(dialog));
}

impl Form {
    fn new(
        connections: Entity<Connections>,
        saved: SavedConnection,
        work_of: WorkOf,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let is_known = connections.read(cx).entry(&saved.id).is_some();
        let is_new = is_new(&saved, is_known);
        let password_hint = password_hint(&saved, is_known);
        let user_hint = user_hint(saved.kind());
        let mut subscriptions = Vec::new();
        let mut field = |value: String, placeholder: &'static str, window: &mut Window| {
            let input = cx.new(|cx| {
                InputState::new(window, cx)
                    .default_value(value)
                    .placeholder(placeholder)
            });
            subscriptions.push(cx.subscribe_in(&input, window, Self::handle_input));
            input
        };
        let server = saved.profile.server();
        let text = |read: fn(&Server) -> String| server.map(read).unwrap_or_default();
        let port = server.map(|server| server.port).filter(|port| *port != 0);
        let command = match &saved.password {
            PasswordSource::Command(command) => command.clone(),
            _ => String::new(),
        };
        let ca_file = match server.map(|server| &server.tls) {
            Some(Tls::Verified {
                ca_file: Some(file),
            }) => file.to_string_lossy().into_owned(),
            _ => String::new(),
        };
        let file = match &saved.profile.target {
            Target::Sqlite(file) => file.to_string_lossy().into_owned(),
            _ => String::new(),
        };
        let (is_seed_list, options) = match &saved.profile.target {
            Target::MongoDb(cluster) => (cluster.is_seed_list, cluster.options.clone()),
            _ => Default::default(),
        };
        let tunnel = server.and_then(|server| server.tunnel.clone());
        let url = field(String::new(), "postgres://user@host:5432/database", window);
        let name = field(saved.name.to_string(), "Name in the sidebar", window);
        let file = field(file, "~/shop.sqlite", window);
        let host = field(text(|server| server.host.clone()), LOCAL_HOST, window);
        let port = field(
            port.map(|port| port.to_string()).unwrap_or_default(),
            "Default",
            window,
        );
        let user = field(text(|server| server.user.clone()), user_hint, window);
        let database = field(
            text(|server| server.database.clone().unwrap_or_default()),
            "The server selects one",
            window,
        );
        let options = field(options, "replicaSet=rs0&authSource=admin", window);
        let password = field(String::new(), password_hint, window);
        let command = field(
            command,
            "aws rds generate-db-auth-token --hostname …",
            window,
        );
        let ca_file = field(ca_file, "The certificates of macOS", window);
        let destination = tunnel.as_ref().map(|tunnel| tunnel.destination.clone());
        let arguments = tunnel.map(|tunnel| tunnel.arguments.join(" "));
        let tunnel = field(
            destination.unwrap_or_default(),
            "A host of ~/.ssh/config, or user@host",
            window,
        );
        let tunnel_arguments = field(arguments.unwrap_or_default(), "-p 2222", window);
        password.update(cx, |password, cx| password.set_masked(true, window, cx));
        let startup = cx.new(|cx| {
            TextareaState::new(window, cx)
                .rows(2)
                .default_value(saved.profile.startup.join(";\n"))
                .placeholder("SET TIME ZONE 'UTC'")
        });
        Self {
            kind: saved.kind(),
            color: saved.color,
            source: match saved.password {
                PasswordSource::None => Source::None,
                PasswordSource::Keychain => Source::Keychain,
                PasswordSource::Ask => Source::Ask,
                PasswordSource::Command(_) => Source::Command,
            },
            has_automatic_source: false,
            encryption: match server.map(|server| &server.tls) {
                Some(Tls::Off) => Encryption::Off,
                Some(Tls::Unverified) => Encryption::Unverified,
                Some(Tls::Verified { .. }) | None => Encryption::Verified,
            },
            is_protected: saved.profile.is_protected,
            is_seed_list,
            connections,
            work_of,
            dialog: None,
            is_saving: false,
            is_new,
            saved,
            url,
            url_length: 0,
            name,
            file,
            host,
            port,
            user,
            database,
            options,
            password,
            command,
            ca_file,
            tunnel,
            tunnel_arguments,
            startup,
            test: Test::None,
            problem: None,
            _subscriptions: subscriptions,
        }
    }

    fn handle_input(
        &mut self,
        input: &Entity<InputState>,
        event: &InputEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let is_url = *input == self.url;
        match event {
            InputEvent::Change => {
                self.forget_results(cx);
                if is_url {
                    self.read_url(window, cx);
                }
            }
            InputEvent::Blur if is_url && parse_address(&input.read(cx).value()).is_some() => {
                self.clear_url(window, cx);
            }
            _ => {}
        }
    }

    /// Copies the parts of the URL to the fields. A URL that the user pasted
    /// disappears, because it can contain a password. A URL that the user types
    /// disappears after the user leaves the field.
    fn read_url(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let text = self.url.read(cx).value();
        let length = text.chars().count();
        let is_pasted = length > self.url_length + 1;
        self.url_length = length;
        if let Some(address) = parse_address(&text) {
            self.fill(address, window, cx);
            if is_pasted {
                self.clear_url(window, cx);
            }
        }
    }

    fn clear_url(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.url_length = 0;
        self.url
            .update(cx, |input, cx| input.set_value("", window, cx));
    }

    /// The results belong to the previous values.
    fn forget_results(&mut self, cx: &mut Context<Self>) {
        if let Test::Running(control) = &self.test {
            control.cancel();
        }
        self.test = Test::None;
        self.problem = None;
        cx.notify();
    }

    /// Changes the kind of the database, and explains the field for the user name.
    fn select_kind(&mut self, kind: DatabaseKind, window: &mut Window, cx: &mut Context<Self>) {
        self.kind = kind;
        self.user.update(cx, |input, cx| {
            input.set_placeholder(user_hint(kind), window, cx);
        });
    }

    /// Copies the parts of a URL to the fields.
    fn fill(&mut self, address: Address, window: &mut Window, cx: &mut Context<Self>) {
        self.select_kind(address.kind, window, cx);
        self.problem = address.problem.map(SharedString::from);
        self.is_seed_list = address.is_seed_list;
        let mut set = |input: &Entity<InputState>, value: String| {
            input.update(cx, |input, cx| input.set_value(value, window, cx));
        };
        if let Some(file) = address.file {
            set(&self.file, file.to_string_lossy().into_owned());
        }
        set(&self.host, address.host);
        let port = address.port.map(|port| port.to_string());
        set(&self.port, port.unwrap_or_default());
        let has_user = !address.user.is_empty();
        set(&self.user, address.user);
        set(&self.database, address.database.unwrap_or_default());
        set(&self.options, address.options);
        if let Some(password) = address.password {
            set(&self.password, password);
            self.source = Source::Keychain;
            self.has_automatic_source = false;
        } else if self.is_new && !self.is_file() {
            // A server without SQL can accept a connection without a sign-in.
            let needs_password = has_user || matches!(self.kind, DatabaseKind::Sql(_));
            // The other sources are a choice of the user.
            if needs_password && self.has_automatic_source {
                self.source = Source::Keychain;
                self.has_automatic_source = false;
            } else if !needs_password && self.source == Source::Keychain {
                self.source = Source::None;
                self.has_automatic_source = true;
            }
        }
        match address.tls {
            Some(Tls::Off) => self.encryption = Encryption::Off,
            Some(Tls::Unverified) => self.encryption = Encryption::Unverified,
            Some(Tls::Verified { ca_file }) => {
                self.encryption = Encryption::Verified;
                let ca_file = ca_file.map(|file| file.to_string_lossy().into_owned());
                set(&self.ca_file, ca_file.unwrap_or_default());
            }
            None => {}
        }
    }

    /// Returns whether a new server without SQL has no user name and no password. The
    /// Keychain would store nothing, and every sign-in would fail.
    fn has_no_sign_in(&self, cx: &App) -> bool {
        self.is_new
            && matches!(self.kind, DatabaseKind::Store(_))
            && self.user.read(cx).value().trim().is_empty()
            && self.entered_password(cx).is_none()
    }

    /// Creates the connection from the fields. The error is empty if a required
    /// field has no value yet.
    fn read(&self, cx: &App) -> Result<SavedConnection, SharedString> {
        let text = |input: &Entity<InputState>| input.read(cx).value().trim().to_owned();
        let optional = |input| Some(text(input)).filter(|text| !text.is_empty());
        let target = if self.is_file() {
            let file = optional(&self.file).ok_or_else(SharedString::default)?;
            Target::Sqlite(expand_home(&file))
        } else {
            let server = Server {
                host: optional(&self.host).unwrap_or_else(|| LOCAL_HOST.to_owned()),
                port: match optional(&self.port) {
                    Some(port) => port
                        .parse()
                        .map_err(|_| "The port must be a number from 1 to 65535.")?,
                    None => self.default_port().unwrap_or_default(),
                },
                user: match (optional(&self.user), self.kind) {
                    (Some(user), _) => user,
                    // A server without SQL can accept a connection without a sign-in.
                    (None, DatabaseKind::Store(_)) => String::new(),
                    (None, DatabaseKind::Sql(_)) => return Err(SharedString::default()),
                },
                database: self.read_database(optional(&self.database))?,
                tls: match self.encryption {
                    Encryption::Off => Tls::Off,
                    Encryption::Unverified => Tls::Unverified,
                    Encryption::Verified => Tls::Verified {
                        ca_file: optional(&self.ca_file).map(|file| expand_home(&file)),
                    },
                },
                tunnel: optional(&self.tunnel).map(|destination| Tunnel {
                    destination,
                    arguments: text(&self.tunnel_arguments)
                        .split_whitespace()
                        .map(str::to_owned)
                        .collect(),
                }),
            };
            match self.kind {
                DatabaseKind::Sql(Engine::MySql) => Target::MySql(server),
                DatabaseKind::Sql(Engine::PostgreSql) => Target::PostgreSql(server),
                DatabaseKind::Sql(Engine::SqlServer | Engine::Sqlite) => Target::SqlServer(server),
                DatabaseKind::Store(StoreKind::MongoDb) => {
                    let cluster = Cluster {
                        server,
                        is_seed_list: self.is_seed_list,
                        options: text(&self.options),
                    };
                    // The file with the connections must not contain a secret.
                    cluster
                        .check_options()
                        .map_err(|error| SharedString::from(error.to_string()))?;
                    Target::MongoDb(cluster)
                }
                DatabaseKind::Store(StoreKind::Redis) => Target::Redis(server),
                DatabaseKind::Store(StoreKind::Neo4j) => Target::Neo4j(server),
                DatabaseKind::Store(StoreKind::Search) => Target::Search(server),
                DatabaseKind::Store(StoreKind::DynamoDb) => Target::DynamoDb(server),
                DatabaseKind::Store(StoreKind::Cassandra) => Target::Cassandra(server),
            }
        };
        let startup = self.startup.read(cx).value();
        let profile = Profile {
            target,
            startup: match self.kind {
                DatabaseKind::Sql(engine) => {
                    yorozu_sql::split_statements(engine.dialect(), &startup)
                        .iter()
                        .map(|statement| startup[statement.range.clone()].to_owned())
                        .collect()
                }
                DatabaseKind::Store(_) => Vec::new(),
            },
            is_protected: self.is_protected,
            connect_timeout: self.saved.profile.connect_timeout,
        };
        let password = match self.source {
            _ if self.is_file() => PasswordSource::None,
            Source::None => PasswordSource::None,
            Source::Keychain if self.has_no_sign_in(cx) => PasswordSource::None,
            Source::Keychain => PasswordSource::Keychain,
            Source::Ask => PasswordSource::Ask,
            Source::Command => {
                PasswordSource::Command(optional(&self.command).ok_or_else(SharedString::default)?)
            }
        };
        let mut saved = SavedConnection {
            id: self.saved.id.clone(),
            name: SharedString::default(),
            color: self.color,
            profile,
            password,
        };
        saved.name = optional(&self.name)
            .unwrap_or_else(|| default_name(&saved))
            .into();
        Ok(saved)
    }

    fn is_file(&self) -> bool {
        self.kind == DatabaseKind::Sql(Engine::Sqlite)
    }

    /// Returns the port for an empty field.
    fn default_port(&self) -> Option<u16> {
        match self.kind {
            DatabaseKind::Store(StoreKind::Neo4j) if self.encryption != Encryption::Off => {
                Some(NEO4J_TLS_PORT)
            }
            kind => kind.default_port(),
        }
    }

    /// Checks the first database. The databases of Redis have a number and no name. A search
    /// engine has no databases, and its settings do not show the field.
    fn read_database(&self, name: Option<String>) -> Result<Option<String>, SharedString> {
        let has_numbers = self.kind == DatabaseKind::Store(StoreKind::Redis);
        match name {
            _ if self.kind == DatabaseKind::Store(StoreKind::Search) => Ok(None),
            Some(name) if has_numbers && name.parse::<u32>().is_err() => {
                Err("The database of a Redis server is a number, such as 0.".into())
            }
            name => Ok(name),
        }
    }

    /// Returns the password in the field.
    fn entered_password(&self, cx: &App) -> Option<String> {
        // A space can be a part of a password.
        Some(self.password.read(cx).value().to_string()).filter(|password| !password.is_empty())
    }

    /// Connects once, and shows the version of the server.
    fn test(&mut self, cx: &mut Context<Self>) {
        let Ok(saved) = self.read(cx) else {
            return;
        };
        let control = Control::default();
        self.test = Test::Running(control.clone());
        let entered = self.entered_password(cx);
        let secrets = self.connections.read(cx).secrets().clone();
        let testing = cx.background_spawn({
            let control = control.clone();
            async move {
                let password = match (&saved.password, entered) {
                    (PasswordSource::Keychain | PasswordSource::Ask, Some(password)) => {
                        Password::text(password)
                    }
                    (PasswordSource::Keychain, None) => secrets
                        .read(&saved.id)
                        .map_err(|error| error.to_string())?
                        .map_or_else(Password::none, Password::text),
                    (PasswordSource::Command(command), _) => Password::command(command.clone()),
                    (PasswordSource::Ask | PasswordSource::None, _) => Password::none(),
                };
                let start = Instant::now();
                let connection = Opened::open(saved.profile, password, &control)
                    .map_err(|error| error.to_string())?;
                let elapsed = start.elapsed();
                let info = connection.info();
                let text = format!(
                    "Connected to {} {} in {}",
                    info.product,
                    info.version,
                    format::duration(elapsed)
                );
                connection.close();
                Ok::<_, String>(text)
            }
        });
        cx.spawn(async move |this, cx| {
            let result = testing.await;
            // The dialog can be closed.
            let _ = this.update(cx, |this, cx| {
                if control.is_canceled() {
                    return;
                }
                this.test = match result {
                    Ok(text) => Test::Passed(text.into()),
                    Err(error) => Test::Failed(error.into()),
                };
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    /// Saves the settings. If they end the connection, the user has to confirm
    /// the loss of unfinished work first.
    fn ask_and_save(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Ok(saved) = self.read(cx) else {
            return;
        };
        let work = if self.connections.read(cx).closes(&saved) {
            (self.work_of)(&saved.id, cx)
        } else {
            None
        };
        if work.is_none() {
            self.save(saved, window, cx);
            return;
        }
        let form = cx.entity();
        let save = move |window: &mut Window, cx: &mut App| {
            form.update(cx, |form, cx| form.save(saved.clone(), window, cx));
        };
        ask_to_discard("Save", work, save, window, cx);
    }

    /// Stores the password first. A connection without its password would fail.
    fn save(&mut self, saved: SavedConnection, window: &mut Window, cx: &mut Context<Self>) {
        self.is_saving = true;
        cx.notify();
        let secrets = self.connections.read(cx).secrets().clone();
        let entered = self.entered_password(cx);
        let had_password = self.saved.password == PasswordSource::Keychain;
        let storing = cx.background_spawn({
            let (id, source) = (saved.id.clone(), saved.password.clone());
            async move {
                match (source, entered) {
                    (PasswordSource::Keychain, Some(password)) => secrets.write(&id, &password),
                    (PasswordSource::Keychain, None) => Ok(()),
                    _ if had_password => secrets.delete(&id),
                    _ => Ok(()),
                }
            }
        });
        cx.spawn_in(window, async move |this, cx| {
            let result = storing.await;
            let _ = this.update_in(cx, |this, window, cx| {
                this.is_saving = false;
                let result = result
                    .map_err(|error| format!("Yorozu cannot change the Keychain: {error}"))
                    .and_then(|()| {
                        this.connections
                            .update(cx, |connections, cx| connections.save(saved, cx))
                            .map_err(|error| {
                                format!(
                                    "Yorozu cannot write the file with the connections: {error}"
                                )
                            })
                    });
                match result {
                    Ok(()) => {
                        if let Some(dialog) = this.dialog {
                            window.close_dialog_by_id(dialog, cx);
                        }
                    }
                    Err(error) => {
                        this.problem = Some(error.into());
                        cx.notify();
                    }
                }
            });
        })
        .detach();
    }

    fn select_file(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let selection = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some("Select".into()),
        });
        cx.spawn_in(window, async move |this, cx| {
            let Ok(Ok(Some(files))) = selection.await else {
                return;
            };
            if let Some(file) = files.into_iter().next() {
                let _ = this.update_in(cx, |this, window, cx| {
                    let text = file.to_string_lossy().into_owned();
                    this.file
                        .update(cx, |input, cx| input.set_value(text, window, cx));
                    this.forget_results(cx);
                });
            }
        })
        .detach();
    }
}

/// Explains an empty field for the user name.
fn user_hint(kind: DatabaseKind) -> &'static str {
    match kind {
        DatabaseKind::Store(StoreKind::Search) => "Leave the field empty for an API key",
        _ => "User",
    }
}

/// Explains an empty field for the password. `is_known` tells whether the app
/// saved the connection before.
fn password_hint(saved: &SavedConnection, is_known: bool) -> &'static str {
    match (&saved.password, is_known) {
        (PasswordSource::Keychain, true) => "Leave empty to keep the password",
        // The Keychain has a password for each identifier, and a copy has a new
        // one.
        (PasswordSource::Keychain, false) if !saved.name.is_empty() => {
            "The copy does not contain the password"
        }
        _ => "Password",
    }
}

/// Returns a name for a connection without one.
fn default_name(saved: &SavedConnection) -> String {
    if let Target::Sqlite(file) = &saved.profile.target {
        let name = file.file_stem().unwrap_or_default();
        return name.to_string_lossy().into_owned();
    }
    let Some(server) = saved.profile.server() else {
        return String::new();
    };
    match (&saved.profile.target, &server.database) {
        (Target::Redis(_), Some(number)) => format!("Database {number} on {}", server.host),
        (_, Some(database)) => format!("{database} on {}", server.host),
        (_, None) => server.host.clone(),
    }
}

/// Replaces the tilde at the start of a path.
fn expand_home(path: &str) -> PathBuf {
    match (path.strip_prefix("~/"), std::env::home_dir()) {
        (Some(rest), Some(home)) => home.join(rest),
        _ => PathBuf::from(path),
    }
}

/// Returns whether the user adds a connection. A copy has the name of its original.
fn is_new(saved: &SavedConnection, is_known: bool) -> bool {
    !is_known && saved.name.is_empty()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_saved_password_stays_after_an_empty_field() {
        let hint = |name: &str, password, is_known| {
            let profile = Profile::new(Target::Sqlite(PathBuf::from("/shop.db")));
            let mut saved = SavedConnection::new(name.to_owned(), 0, profile);
            saved.password = password;
            password_hint(&saved, is_known)
        };
        let keep = "Leave empty to keep the password";
        assert_eq!(hint("Shop", PasswordSource::Keychain, true), keep);
        // The Keychain has nothing for a connection with another source.
        assert_eq!(hint("Shop", PasswordSource::Ask, true), "Password");
        assert_eq!(hint("", PasswordSource::Keychain, false), "Password");
        assert_eq!(
            hint("Shop copy", PasswordSource::Keychain, false),
            "The copy does not contain the password"
        );
    }

    #[test]
    fn a_copy_is_not_a_new_connection() {
        let is_new = |name: &str, is_known| {
            let profile = Profile::new(Target::Sqlite(PathBuf::from("/shop.db")));
            super::is_new(&SavedConnection::new(name.to_owned(), 0, profile), is_known)
        };
        assert!(is_new("", false));
        assert!(!is_new("Shop copy", false));
        assert!(!is_new("Shop", true));
    }
}
