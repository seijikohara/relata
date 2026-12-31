//! Neo4j.

mod console;
mod documents;
mod sign_in;

use std::{
    fs,
    io::{self, Read as _, Write as _},
    net::{Shutdown, TcpListener, TcpStream},
    process::{Child, ChildStdin, Command},
    sync::{Arc, Mutex, Weak},
    thread,
    time::{Duration, Instant},
};

use base64::{Engine as _, engine::general_purpose::STANDARD as BASE64};
use yorozu_core::{
    Control, Data, DataStore, Error, Password, Place, PlaceKind, Profile, Reply, Server, Target,
    Tls,
};

use crate::servers::{Files, PASSWORD, free_port, program, supervise};

/// The time that a server can take to start.
const START_LIMIT: Duration = Duration::from_secs(90);
/// The user of a new installation.
const USER: &str = "neo4j";
/// The only database of the free edition.
const DATABASE: &str = "neo4j";
/// The time that an open transaction can wait for its next request.
const IDLE_LIMIT: Duration = Duration::from_secs(10);

/// A running server. The user [`USER`] has the password [`PASSWORD`].
struct TestServer {
    port: u16,
    tls_port: u16,
    bolt_port: u16,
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
    /// Returns the running server, or starts a new one. The tests use different labels.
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
            tls_port: free_port(),
            bolt_port: free_port(),
            files: Files::new(),
            input: None,
            process: None,
        };
        let folder = |name: &str| {
            fs::create_dir_all(server.files.path(name)).unwrap();
            server.files.text(name)
        };
        for name in ["https/trusted", "https/revoked"] {
            folder(name);
        }
        let settings = [
            ("server.directories.data", folder("data")),
            ("server.directories.logs", folder("logs")),
            ("server.directories.run", folder("run")),
            (
                "server.directories.transaction.logs.root",
                folder("transactions"),
            ),
            ("server.default_listen_address", "127.0.0.1".to_owned()),
            ("server.http.listen_address", format!(":{}", server.port)),
            (
                "server.https.listen_address",
                format!(":{}", server.tls_port),
            ),
            (
                "server.bolt.listen_address",
                format!(":{}", server.bolt_port),
            ),
            ("server.https.enabled", "true".to_owned()),
            ("dbms.ssl.policy.https.enabled", "true".to_owned()),
            ("dbms.ssl.policy.https.base_directory", folder("https")),
            (
                "dbms.ssl.policy.https.private_key",
                server.files.text("server.key"),
            ),
            (
                "dbms.ssl.policy.https.public_certificate",
                server.files.text("server.pem"),
            ),
            ("dbms.ssl.policy.https.client_auth", "NONE".to_owned()),
            ("server.memory.heap.initial_size", "512m".to_owned()),
            ("server.memory.heap.max_size", "512m".to_owned()),
            ("server.memory.pagecache.size", "64m".to_owned()),
            ("dbms.usage_report.enabled", "false".to_owned()),
            // The tests of the other databases run at the same time and need the processor.
            (
                "server.jvm.additional",
                "-XX:ActiveProcessorCount=1".to_owned(),
            ),
            // Neo4j 5.25 does not know the next setting.
            (
                "server.config.strict_validation.enabled",
                "false".to_owned(),
            ),
            (
                "server.queryapi.transaction_idle_timeout",
                format!("{}s", IDLE_LIMIT.as_secs()),
            ),
        ];
        let settings = settings.map(|(name, value)| format!("{name}={value}\n"));
        let configuration = folder("conf");
        fs::write(server.files.path("conf/neo4j.conf"), settings.concat()).unwrap();
        let admin = Command::new(program("YOROZU_TEST_NEO4J").join("bin/neo4j-admin"))
            .args(["dbms", "set-initial-password", PASSWORD])
            .env("NEO4J_CONF", configuration)
            .output()
            .unwrap();
        assert!(admin.status.success(), "{admin:?}");
        server.run();
        server
    }

    /// Starts the program with the existing data.
    fn run(&mut self) {
        // The script starts a second program, and does not end it after a signal.
        let command = Command::new(program("YOROZU_TEST_NEO4J").join("bin/neo4j"))
            .args(["console", "--dry-run"])
            .env("NEO4J_CONF", self.files.path("conf"))
            .output()
            .unwrap();
        assert!(command.status.success(), "{command:?}");
        let command = String::from_utf8(command.stdout).unwrap();
        let command = format!("exec {}", command.trim());
        let log = self.files.path("log");
        let mut process = supervise("/bin/sh".as_ref(), &["-c", &command], "TERM", &log);
        self.input = process.stdin.take();
        self.process = Some(process);
        let start = Instant::now();
        while let Err(error) = try_open(self.profile(|_| {}), PASSWORD) {
            if start.elapsed() > START_LIMIT {
                let log = fs::read_to_string(&log).unwrap_or_default();
                panic!("{error}\n{command}\n{log}");
            }
            thread::sleep(Duration::from_millis(200));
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
        Profile::new(Target::Neo4j(server))
    }

    fn open(&self) -> DataStore {
        try_open(self.profile(|_| {}), PASSWORD).unwrap()
    }

    /// Sends a request without Yorozu, and returns the status and the content.
    fn send(&self, method: &str, path: &str, body: &str) -> (u16, String) {
        let mut stream = TcpStream::connect(("127.0.0.1", self.port)).unwrap();
        let authorization = BASE64.encode(format!("{USER}:{PASSWORD}"));
        let request = format!(
            "{method} /db/{DATABASE}/query/v2{path} HTTP/1.1\r\nHost: localhost\r\n\
             Authorization: Basic {authorization}\r\nContent-Type: application/json\r\n\
             Accept: application/json\r\nConnection: close\r\nContent-Length: {}\r\n\r\n{body}",
            body.len()
        );
        stream.write_all(request.as_bytes()).unwrap();
        let mut answer = String::new();
        stream.read_to_string(&mut answer).unwrap();
        let status = answer.split(' ').nth(1).unwrap().parse().unwrap();
        (status, answer)
    }
}

/// Passes the bytes between Yorozu and a server, and returns the port. A request with a text
/// waits before it continues.
fn relay(port: u16, part: &'static str, pause: Duration) -> u16 {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let entrance = listener.local_addr().unwrap().port();
    thread::spawn(move || {
        for client in listener.incoming() {
            let mut client = client.unwrap();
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
                    if String::from_utf8_lossy(&buffer[..length]).contains(part) {
                        thread::sleep(pause);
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

fn label(name: &str) -> Place {
    Place::new(PlaceKind::Label, [DATABASE, name])
}

/// Runs the only statement of a text with a limit.
fn run_with(
    store: &DataStore,
    text: &str,
    limit: usize,
    control: &Control,
) -> Result<Vec<Reply>, Error> {
    let commands = store.console().plan(text, 0..text.len());
    assert_eq!(commands.len(), 1, "{text}");
    let mut replies = Vec::new();
    store.console().run(
        &commands[0],
        None,
        limit,
        store.permit().ok(),
        control,
        &mut |reply| replies.push(reply),
    )?;
    Ok(replies)
}

fn try_run(store: &DataStore, text: &str) -> Result<Vec<Reply>, Error> {
    run_with(store, text, 1_000_000, &Control::default())
}

fn run(store: &DataStore, text: &str) -> Vec<Reply> {
    try_run(store, text).unwrap_or_else(|error| panic!("{error}\n{text}"))
}

/// Returns all rows of a statement.
fn rows(store: &DataStore, text: &str) -> Vec<Vec<Data>> {
    rows_of(run(store, text))
}

fn rows_of(replies: Vec<Reply>) -> Vec<Vec<Data>> {
    let rows = replies.into_iter().filter_map(|reply| match reply {
        Reply::Rows { rows, .. } => Some(rows),
        _ => None,
    });
    rows.flatten().collect()
}

/// Returns the only value of a statement.
fn value(store: &DataStore, text: &str) -> Data {
    match rows(store, text).as_mut_slice() {
        [row] if row.len() == 1 => row.remove(0),
        other => panic!("{other:?} is not one value\n{text}"),
    }
}

/// Returns the number of running statements with a text.
fn running(store: &DataStore, part: &str) -> usize {
    let text = "SHOW TRANSACTIONS YIELD currentQuery RETURN currentQuery";
    let rows = rows(store, text);
    let texts = rows.iter().filter_map(|row| row[0].as_text());
    texts.filter(|text| text.contains(part)).count()
}
