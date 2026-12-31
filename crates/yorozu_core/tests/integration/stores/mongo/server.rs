//! Starts MongoDB for the tests.

use std::{
    fs::{self, Permissions},
    os::unix::fs::PermissionsExt as _,
    process::Child,
    sync::{Arc, Mutex, Weak},
    time::Duration,
};

use mongodb::{
    Client, ClientSession,
    bson::{Document, doc},
    options::{ClientOptions, Credential, Tls as DriverTls, TlsOptions},
};
use tokio::runtime::Runtime;
use yorozu_core::{
    Cluster, Control, DataStore, Error, Password, Place, PlaceKind, Profile, Server, Target, Tls,
};

use crate::servers::{Files, PASSWORD, USER, free_port, program, supervise, wait_until};

/// The name of the group of servers.
pub const GROUP: &str = "rs0";
/// The time that the driver of the tests waits for a server.
const SELECTION: Duration = Duration::from_secs(20);
/// The memory for the data of a server, in gigabytes.
const CACHE: &str = "0.25";

/// How a server starts.
#[derive(Clone, Copy, Default)]
pub struct Settings {
    /// Whether the server asks for a password.
    pub has_users: bool,
    /// Whether the server accepts only encrypted connections.
    pub has_tls: bool,
    /// Whether the server is a member of a group.
    pub is_member: bool,
}

/// A running server, and another client that changes its data.
pub struct Mongo {
    pub port: u16,
    pub files: Files,
    settings: Settings,
    process: Mutex<Option<Child>>,
    runtime: Runtime,
}

impl Drop for Mongo {
    fn drop(&mut self) {
        self.stop();
    }
}

impl Mongo {
    /// Starts a server, and creates the user if the server asks for a password.
    pub fn start(settings: Settings) -> Self {
        let server = Self::start_empty(settings);
        if settings.is_member {
            let member = doc! { "_id": 0, "host": format!("localhost:{}", server.port) };
            let config = doc! { "_id": GROUP, "members": [member] };
            server.admin(doc! { "replSetInitiate": config });
            server.wait_for_primary();
        }
        if settings.has_users {
            // The server permits the first user without a password.
            let role = doc! { "role": "root", "db": "admin" };
            let client = server.client_as(None);
            let command = doc! { "createUser": USER, "pwd": PASSWORD, "roles": [role] };
            let admin = client.database("admin");
            let request = async { admin.run_command(command).await };
            server.runtime.block_on(request).unwrap();
        }
        server
    }

    /// Starts a server that belongs to no group yet.
    pub fn start_empty(settings: Settings) -> Self {
        let files = Files::new();
        fs::create_dir(files.path("data")).unwrap();
        let pem = [files.path("server.key"), files.path("server.pem")];
        let pem = pem.map(|path| fs::read_to_string(path).unwrap()).concat();
        fs::write(files.path("server-all.pem"), pem).unwrap();
        fs::write(files.path("key"), "c2VjcmV0c2VjcmV0").unwrap();
        fs::set_permissions(files.path("key"), Permissions::from_mode(0o600)).unwrap();
        let server = Self {
            port: free_port(),
            files,
            settings,
            process: Mutex::default(),
            runtime: Runtime::new().unwrap(),
        };
        server.launch();
        server
    }

    /// Starts the program again, for example after [`Self::stop`].
    pub fn launch(&self) {
        let port = self.port.to_string();
        let (data, folder) = (self.files.text("data"), self.files.text(""));
        let mut arguments = vec!["--dbpath", &data, "--port", &port, "--bind_ip", "127.0.0.1"];
        arguments.extend(["--unixSocketPrefix", &folder]);
        arguments.extend(["--wiredTigerCacheSizeGB", CACHE]);
        let (certificate, authority) =
            (self.files.text("server-all.pem"), self.files.text("ca.pem"));
        if self.settings.has_tls {
            arguments.extend(["--tlsMode", "requireTLS", "--tlsCAFile", &authority]);
            arguments.extend(["--tlsCertificateKeyFile", &certificate]);
            arguments.push("--tlsAllowConnectionsWithoutCertificates");
        }
        let key = self.files.text("key");
        if self.settings.is_member {
            arguments.extend(["--replSet", GROUP]);
        }
        if self.settings.has_users {
            arguments.extend(["--auth", "--keyFile", &key]);
        }
        let log = self.files.path("mongod.log");
        let process = supervise(&program("YOROZU_TEST_MONGOD"), &arguments, "TERM", &log);
        *self.process.lock().unwrap() = Some(process);
        let address = ("127.0.0.1", self.port);
        wait_until(|| std::net::TcpStream::connect(address).is_ok());
    }

    /// Ends the program, and keeps its data.
    pub fn stop(&self) {
        let process = self
            .process
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .take();
        if let Some(mut process) = process {
            drop(process.stdin.take());
            let _ = process.wait();
        }
    }

    /// Waits until the server of a group accepts changes.
    pub fn wait_for_primary(&self) {
        wait_until(|| {
            let hello = self.admin(doc! { "hello": 1 });
            hello.get_bool("isWritablePrimary").unwrap()
        });
    }

    /// Returns a client that does not belong to Yorozu.
    pub fn client(&self) -> Client {
        let has_users = self.settings.has_users;
        self.client_as(has_users.then_some((USER, PASSWORD)))
    }

    fn client_as(&self, user: Option<(&str, &str)>) -> Client {
        self.runtime.block_on(async {
            let url = format!("mongodb://localhost:{}/?directConnection=true", self.port);
            let mut options = ClientOptions::parse(url).await.unwrap();
            options.server_selection_timeout = Some(SELECTION);
            options.credential = user.map(|(user, password)| {
                let credential = Credential::builder().username(user.to_owned());
                credential.password(password.to_owned()).build()
            });
            if self.settings.has_tls {
                let tls = TlsOptions::builder().ca_file_path(self.files.path("ca.pem"));
                options.tls = Some(DriverTls::Enabled(tls.build()));
            }
            Client::with_options(options).unwrap()
        })
    }

    /// Runs a command as another client.
    pub fn run(&self, database: &str, command: Document) -> Document {
        self.try_run(database, command).unwrap()
    }

    pub fn try_run(
        &self,
        database: &str,
        command: Document,
    ) -> Result<Document, mongodb::error::Error> {
        let client = self.client();
        self.runtime
            .block_on(async { client.database(database).run_command(command).await })
    }

    /// Runs a command as another client after a change of the password.
    pub fn run_with(&self, password: &str, database: &str, command: Document) -> Document {
        let client = self.client_as(Some((USER, password)));
        let answer = async { client.database(database).run_command(command).await };
        self.runtime.block_on(answer).unwrap()
    }

    pub fn admin(&self, command: Document) -> Document {
        self.run("admin", command)
    }

    /// Runs a command in a transaction that another client starts.
    pub fn begin(&self, database: &str, command: Document) -> ClientSession {
        let database = self.client().database(database);
        self.runtime.block_on(async {
            let mut session = database.client().start_session().await.unwrap();
            session.start_transaction().await.unwrap();
            let command = database.run_command(command);
            command.session(&mut session).await.unwrap();
            session
        })
    }

    /// Discards the changes of a transaction.
    pub fn abort(&self, mut session: ClientSession) {
        let end = async { session.abort_transaction().await };
        self.runtime.block_on(end).unwrap();
    }

    /// Returns a profile without encryption for the server.
    pub fn profile(&self) -> Profile {
        self.with(|_| {})
    }

    pub fn with(&self, change: impl FnOnce(&mut Cluster)) -> Profile {
        let user = match self.settings.has_users {
            true => USER.to_owned(),
            false => String::new(),
        };
        let mut cluster = Cluster {
            server: Server {
                host: "localhost".to_owned(),
                port: self.port,
                user,
                database: None,
                tls: match self.settings.has_tls {
                    true => Tls::Unverified,
                    false => Tls::Off,
                },
                tunnel: None,
            },
            is_seed_list: false,
            options: String::new(),
        };
        change(&mut cluster);
        Profile::new(Target::MongoDb(cluster))
    }

    /// Connects with the password of the tests.
    pub fn open(&self) -> DataStore {
        try_open(self.profile()).unwrap()
    }
}

/// Connects with the password of the tests.
pub fn try_open(profile: Profile) -> Result<DataStore, Error> {
    DataStore::open(profile, Password::text(PASSWORD), &Control::default())
}

/// Returns a server without a password. The tests share it, so each test needs a database
/// with a name of its own.
pub fn single() -> Arc<Mongo> {
    static SLOT: Mutex<Weak<Mongo>> = Mutex::new(Weak::new());
    shared(&SLOT, Settings::default())
}

/// Returns a group with one server. The server supports transactions.
pub fn group() -> Arc<Mongo> {
    static SLOT: Mutex<Weak<Mongo>> = Mutex::new(Weak::new());
    let is_member = true;
    shared(
        &SLOT,
        Settings {
            is_member,
            ..Settings::default()
        },
    )
}

fn shared(slot: &Mutex<Weak<Mongo>>, settings: Settings) -> Arc<Mongo> {
    let mut slot = slot.lock().unwrap_or_else(|error| error.into_inner());
    if let Some(server) = slot.upgrade() {
        return server;
    }
    let server = Arc::new(Mongo::start(settings));
    *slot = Arc::downgrade(&server);
    server
}

pub fn collection(database: &str, name: &str) -> Place {
    Place::new(PlaceKind::Collection, [database, name])
}

/// Reads documents as another client, in the order of the identifiers.
pub fn find(server: &Mongo, place: &Place, filter: Document) -> Vec<Document> {
    let command = doc! { "find": place.name(), "filter": filter, "sort": { "_id": 1 } };
    let answer = server.run(place.root(), command);
    let documents = answer
        .get_document("cursor")
        .unwrap()
        .get_array("firstBatch");
    let documents = documents
        .unwrap()
        .iter()
        .map(|document| document.as_document());
    documents
        .map(|document| document.unwrap().clone())
        .collect()
}

/// Returns the number of operations that use the collections of a database now.
pub fn open_operations(server: &Mongo, database: &str) -> usize {
    let filter = doc! { "$regex": format!("^{database}\\.") };
    let answer = server.admin(doc! { "currentOp": 1, "active": true, "ns": filter });
    answer.get_array("inprog").unwrap().len()
}

/// Returns the number of cursors that the server keeps open for all clients.
pub fn open_cursors(server: &Mongo) -> i64 {
    let status = server.admin(doc! { "serverStatus": 1 });
    let metrics = status.get_document("metrics").unwrap();
    let cursors = metrics.get_document("cursor").unwrap().get_document("open");
    cursors.unwrap().get_i64("total").unwrap()
}
