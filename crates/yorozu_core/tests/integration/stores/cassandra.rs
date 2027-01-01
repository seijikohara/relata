//! Apache Cassandra.

mod changes;
mod console;
mod documents;
mod places;
mod sign_in;
mod values;

use std::{
    fs,
    io::{self, Read as _, Write as _},
    net::{Shutdown, TcpListener, TcpStream},
    process::{Child, ChildStdin},
    sync::{Arc, Mutex, Weak},
    thread,
    time::{Duration, Instant},
};

use scylla::client::{session::Session, session_builder::SessionBuilder};
use tokio::runtime::Runtime;
use yorozu_core::{
    ChangeReport, Control, Data, DataStore, Document, DocumentChange, DocumentPage, DocumentQuery,
    Error, Password, Place, PlaceKind, Profile, Server, Target, Tls,
};

use crate::servers::{Files, PASSWORD, USER, free_port, program, supervise};

/// The time that a server can take to start. The tests of the other databases run at the same
/// time.
const START_LIMIT: Duration = Duration::from_secs(240);
/// The first user of a new installation, which is also its password.
const FIRST_USER: &str = "cassandra";
/// A user who can only read the descriptions of the tables.
const LIMITED_USER: &str = "limited";

/// A running server. The user [`USER`] has the password [`PASSWORD`] and all rights.
struct TestServer {
    port: u16,
    files: Files,
    input: Option<ChildStdin>,
    process: Option<Child>,
}

impl Drop for TestServer {
    fn drop(&mut self) {
        self.stop();
    }
}

impl TestServer {
    /// Returns the running server, or starts a new one. Each test uses a keyspace of its own.
    fn shared() -> Arc<Self> {
        static SERVER: Mutex<Weak<TestServer>> = Mutex::new(Weak::new());
        let mut slot = SERVER.lock().unwrap_or_else(|error| error.into_inner());
        slot.upgrade().unwrap_or_else(|| {
            let server = Arc::new(Self::start());
            *slot = Arc::downgrade(&server);
            server
        })
    }

    fn start() -> Self {
        let mut server = Self {
            port: free_port(),
            files: Files::new(),
            input: None,
            process: None,
        };
        let folder = |name: &str| {
            fs::create_dir_all(server.files.path(name)).unwrap();
            server.files.text(name)
        };
        let configuration = program("YOROZU_TEST_CASSANDRA").join("conf");
        folder("conf");
        for entry in fs::read_dir(configuration).unwrap() {
            let entry = entry.unwrap();
            if entry.path().is_file() {
                let copy = server.files.path("conf").join(entry.file_name());
                fs::copy(entry.path(), copy).unwrap();
            }
        }
        // The port has no setting.
        let script = server.files.path("conf/cassandra-env.sh");
        let content = fs::read_to_string(&script).unwrap();
        let line = "JMX_PORT=\"7199\"";
        assert!(content.contains(line), "{content}");
        let content = content.replace(line, &format!("JMX_PORT=\"{}\"", free_port()));
        fs::write(script, content).unwrap();
        // The server reads the key and the certificate from one file.
        let parts = ["server.key", "server.pem"];
        let parts = parts.map(|name| fs::read_to_string(server.files.path(name)).unwrap());
        fs::write(server.files.path("identity.pem"), parts.concat()).unwrap();
        let settings = format!(
            "cluster_name: Yorozu
num_tokens: 1
partitioner: org.apache.cassandra.dht.Murmur3Partitioner
endpoint_snitch: SimpleSnitch
commitlog_sync: periodic
commitlog_sync_period: 1000ms
seed_provider:
  - class_name: org.apache.cassandra.locator.SimpleSeedProvider
    parameters:
      - seeds: \"127.0.0.1:{storage}\"
listen_address: 127.0.0.1
rpc_address: 127.0.0.1
storage_port: {storage}
native_transport_port: {port}
data_file_directories: [{data}]
commitlog_directory: {log}
saved_caches_directory: {caches}
hints_directory: {hints}
cdc_raw_directory: {captures}
authenticator: PasswordAuthenticator
authorizer: CassandraAuthorizer
role_manager: CassandraRoleManager
materialized_views_enabled: true
client_encryption_options:
  enabled: true
  optional: true
  ssl_context_factory:
    class_name: org.apache.cassandra.security.PEMBasedSslContextFactory
  keystore: {identity}
  keystore_password: \"\"
  truststore: {authority}
  require_client_auth: false
",
            storage = free_port(),
            port = server.port,
            data = folder("data"),
            log = folder("commitlog"),
            caches = folder("caches"),
            hints = folder("hints"),
            captures = folder("captures"),
            identity = server.files.text("identity.pem"),
            authority = server.files.text("ca.pem"),
        );
        folder("logs");
        fs::write(server.files.path("conf/cassandra.yaml"), settings).unwrap();
        server.run();
        let first = server.connect(FIRST_USER, FIRST_USER);
        let password = PASSWORD.replace('\'', "''");
        for statement in [
            format!(
                "CREATE ROLE {USER} WITH PASSWORD = '{password}' AND LOGIN = true \
                 AND SUPERUSER = true"
            ),
            format!("CREATE ROLE {LIMITED_USER} WITH PASSWORD = '{password}' AND LOGIN = true"),
        ] {
            first.run(&statement);
        }
        server
    }

    /// Starts the program with the existing data.
    fn run(&mut self) {
        let folder = program("YOROZU_TEST_CASSANDRA");
        let log = self.files.path("log");
        let arguments = [
            format!("CASSANDRA_CONF={}", self.files.text("conf")),
            format!("CASSANDRA_LOG_DIR={}", self.files.text("logs")),
            format!("JAVA_HOME={}", folder.join("jdk").display()),
            "MAX_HEAP_SIZE=512M".to_owned(),
            "HEAP_NEWSIZE=100M".to_owned(),
            // One server has nothing to wait for.
            "JVM_EXTRA_OPTS=-Dcassandra.superuser_setup_delay_ms=0 \
             -Dcassandra.skip_wait_for_gossip_to_settle=0 -Dcassandra.ring_delay_ms=1"
                .to_owned(),
            folder.join("bin/cassandra").display().to_string(),
            "-f".to_owned(),
        ];
        let arguments = arguments.each_ref().map(String::as_str);
        let mut process = supervise("/usr/bin/env".as_ref(), &arguments, "TERM", &log);
        self.input = process.stdin.take();
        self.process = Some(process);
        let start = Instant::now();
        // The server creates the first user some time after it accepts connections.
        while let Err(error) = Cql::connect(self.port, FIRST_USER, FIRST_USER) {
            if start.elapsed() > START_LIMIT {
                panic!("{error}\n{}", fs::read_to_string(&log).unwrap_or_default());
            }
            thread::sleep(Duration::from_millis(500));
        }
    }

    fn stop(&mut self) {
        self.input = None;
        if let Some(mut process) = self.process.take() {
            let _ = process.wait();
        }
    }

    /// Returns the settings without encryption, with a change.
    fn profile(&self, change: impl FnOnce(&mut Server)) -> Profile {
        let mut server = Server {
            host: "localhost".to_owned(),
            port: self.port,
            user: USER.to_owned(),
            database: None,
            tls: Tls::Off,
            tunnel: None,
        };
        change(&mut server);
        Profile::new(Target::Cassandra(server))
    }

    fn open(&self) -> DataStore {
        try_open(self.profile(|_| {}), PASSWORD).unwrap()
    }

    /// Connects without Yorozu.
    fn connect(&self, user: &str, password: &str) -> Cql {
        Cql::connect(self.port, user, password).unwrap()
    }

    /// Connects without Yorozu, and creates a keyspace with a table `t` for a test.
    fn prepare(&self, keyspace: &str, columns: &str) -> Cql {
        let cql = self.connect(USER, PASSWORD);
        cql.run(&format!(
            "CREATE KEYSPACE {keyspace} WITH replication = \
             {{'class': 'SimpleStrategy', 'replication_factor': 1}}"
        ));
        cql.run(&format!("CREATE TABLE {keyspace}.t ({columns})"));
        cql
    }
}

/// A connection without Yorozu, for the preparation of the tests.
struct Cql {
    runtime: Runtime,
    session: Session,
}

impl Cql {
    fn connect(port: u16, user: &str, password: &str) -> Result<Self, String> {
        let runtime = Runtime::new().unwrap();
        let builder = SessionBuilder::new()
            .known_node(format!("127.0.0.1:{port}"))
            .user(user, password)
            .fetch_schema_metadata(false);
        let session = runtime
            .block_on(builder.build())
            .map_err(|error| error.to_string())?;
        Ok(Self { runtime, session })
    }

    fn run(&self, statement: &str) {
        let result = self.session.query_unpaged(statement, &());
        if let Err(error) = self.runtime.block_on(result) {
            panic!("{error}\n{statement}");
        }
    }
}

/// Passes the bytes between Yorozu and a server, and returns the port. `pause` gives the time
/// that a request waits before it continues. `None` ends the connection instead.
fn relay(port: u16, pause: impl Fn(&str) -> Option<Duration> + Clone + Send + 'static) -> u16 {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let entrance = listener.local_addr().unwrap().port();
    thread::spawn(move || {
        for client in listener.incoming() {
            let (mut client, pause) = (client.unwrap(), pause.clone());
            let mut server = TcpStream::connect(("127.0.0.1", port)).unwrap();
            let (mut answers, mut output) =
                (server.try_clone().unwrap(), client.try_clone().unwrap());
            thread::spawn(move || {
                let _ = io::copy(&mut answers, &mut output);
                let _ = output.shutdown(Shutdown::Both);
            });
            thread::spawn(move || {
                let mut buffer = vec![0; 1 << 16];
                while let Ok(length @ 1..) = client.read(&mut buffer) {
                    match pause(&String::from_utf8_lossy(&buffer[..length])) {
                        Some(pause) => thread::sleep(pause),
                        None => break,
                    }
                    if server.write_all(&buffer[..length]).is_err() {
                        break;
                    }
                }
                let _ = server.shutdown(Shutdown::Both);
            });
        }
    });
    entrance
}

fn try_open(profile: Profile, password: &str) -> Result<DataStore, Error> {
    let password = match password {
        "" => Password::none(),
        text => Password::text(text),
    };
    DataStore::open(profile, password, &Control::default())
}

/// Returns the table `t` of a keyspace.
fn table(keyspace: &str) -> Place {
    Place::new(PlaceKind::Table, [keyspace, "t"])
}

/// Selects everything.
fn all() -> DocumentQuery {
    matching("")
}

fn matching(filter: &str) -> DocumentQuery {
    DocumentQuery {
        filter: filter.to_owned(),
        sort: Vec::new(),
        page_size: 100,
    }
}

fn try_page(
    store: &DataStore,
    place: &Place,
    query: &DocumentQuery,
) -> Result<DocumentPage, Error> {
    let documents = store.documents().unwrap();
    documents.page(place, query, None, &Control::default())
}

/// Returns the documents of the first page.
fn documents(store: &DataStore, place: &Place, filter: &str) -> Vec<Document> {
    let page = try_page(store, place, &matching(filter));
    page.unwrap_or_else(|error| panic!("{error}\n{filter}"))
        .documents
}

/// Returns the texts of the rows of a place.
fn texts(store: &DataStore, place: &Place, filter: &str) -> Vec<String> {
    let documents = documents(store, place, filter).into_iter();
    documents.map(|document| document.value.to_text()).collect()
}

fn data(text: &str) -> Data {
    Data::parse(text).unwrap_or_else(|problem| panic!("{problem}\n{text}"))
}

fn try_apply(
    store: &DataStore,
    place: &Place,
    changes: &[DocumentChange],
) -> Result<ChangeReport<DocumentChange>, Error> {
    let documents = store.documents().unwrap();
    documents.apply(place, changes, store.permit()?, &Control::default())
}

/// Performs changes. The report can contain a failure after the first change.
fn apply(
    store: &DataStore,
    place: &Place,
    changes: &[DocumentChange],
) -> ChangeReport<DocumentChange> {
    try_apply(store, place, changes).unwrap_or_else(|error| panic!("{error}\n{changes:?}"))
}

/// Returns the change that gives a row another content.
fn replace(row: &Document, after: &str) -> DocumentChange {
    DocumentChange::Replace {
        before: row.clone(),
        after: data(after),
    }
}
