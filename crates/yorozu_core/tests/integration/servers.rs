//! Starts the servers for the tests.

use std::{
    env,
    fs::{self, File, Permissions},
    io,
    net::{Shutdown, TcpListener, TcpStream},
    os::unix::fs::PermissionsExt as _,
    path::{Path, PathBuf},
    process::{Child, ChildStdin, Command, Stdio},
    sync::{Arc, Mutex, Weak},
    thread,
    time::{Duration, Instant},
};

use tempfile::TempDir;
use yorozu_core::{
    Access, Change, Connection, Control, Error, Event, Outcome, Password, Profile, Row, Server,
    Session, Statement, Target, Tls, Value,
};

/// The password of the user in the tests. No output can contain it.
pub const PASSWORD: &str = "correct-horse-'\"\\-battery";
pub const USER: &str = "yorozu";
/// The database of the tests.
pub const DATABASE: &str = "yorozu_test";
/// The number of rows in the table `numbers`.
pub const ROW_COUNT: i128 = 1 << 17;
/// The time that a server can take to start.
const START_LIMIT: Duration = Duration::from_secs(20);
const POLL_INTERVAL: Duration = Duration::from_millis(50);

/// Ends the server as soon as the test ends or crashes.
const SUPERVISOR: &str = r#"
"$@" </dev/null &
server=$!
read -r _
kill "-$0" "$server"
wait "$server"
"#;

/// The statements that differ between the servers.
#[derive(Clone, Copy)]
pub struct Sql {
    /// Reads for 30 seconds.
    pub sleep: &'static str,
    /// Changes the table `{table}` for 30 seconds.
    pub slow_change: &'static str,
    /// Returns the number of the session.
    pub session_id: &'static str,
    /// Returns one row if the session `{id}` exists.
    pub session: &'static str,
    /// Returns one row if the session `{id}` runs a statement.
    pub active_session: &'static str,
    /// Ends the session `{id}`.
    pub kill: &'static str,
}

/// A running server with a database for the tests.
pub struct TestServer {
    pub profile: Profile,
    pub sql: Sql,
    /// The certificate authority of the server, and the other files.
    pub folder: Files,
    input: Option<ChildStdin>,
    process: Child,
}

impl Drop for TestServer {
    fn drop(&mut self) {
        self.input = None;
        let _ = self.process.wait();
    }
}

impl TestServer {
    pub fn port(&self) -> u16 {
        self.profile.server().unwrap().port
    }

    pub fn connect(&self) -> Connection {
        open(self.profile.clone())
    }

    /// Returns a profile with other settings of the server.
    pub fn with(&self, change: impl FnOnce(&mut Server)) -> Profile {
        let mut profile = self.profile.clone();
        let (Target::MySql(server) | Target::PostgreSql(server) | Target::SqlServer(server)) =
            &mut profile.target
        else {
            panic!("a file has no server");
        };
        change(server);
        profile
    }

    /// Returns whether the session with this number exists.
    pub fn has_session(&self, observer: &Session, id: &Value) -> bool {
        let text = self.sql.session.replace("{id}", &id.to_string());
        !rows(observer, &text).is_empty()
    }

    pub fn is_active(&self, observer: &Session, id: &Value) -> bool {
        let text = self.sql.active_session.replace("{id}", &id.to_string());
        !rows(observer, &text).is_empty()
    }

    pub fn kill(&self, observer: &Session, id: &Value) {
        write(observer, &self.sql.kill.replace("{id}", &id.to_string()));
        wait_until(|| !self.has_session(observer, id));
    }

    pub fn session_id(&self, session: &Session) -> Value {
        rows(session, self.sql.session_id)[0][0].clone()
    }
}

/// The folder of a server with its certificates.
pub struct Files {
    folder: TempDir,
}

impl Files {
    /// Creates a folder with a certificate for `localhost`.
    pub fn new() -> Self {
        // The path of a socket can have only 104 characters.
        let folder = tempfile::Builder::new()
            .prefix("yorozu-test")
            .tempdir_in("/tmp")
            .unwrap();
        let files = Self { folder };
        let openssl = |arguments: &[&str]| {
            let output = Command::new("/usr/bin/openssl")
                .args(arguments)
                .current_dir(files.folder.path())
                .output()
                .unwrap();
            assert!(output.status.success(), "{output:?}");
        };
        openssl(&[
            "req",
            "-x509",
            "-newkey",
            "rsa:2048",
            "-nodes",
            "-days",
            "2",
            "-subj",
            "/CN=Yorozu Test CA",
            "-keyout",
            "ca.key",
            "-out",
            "ca.pem",
        ]);
        openssl(&[
            "req",
            "-newkey",
            "rsa:2048",
            "-nodes",
            "-subj",
            "/CN=localhost",
            "-keyout",
            "server.key",
            "-out",
            "server.csr",
        ]);
        // PostgreSQL rejects a key that other users can read.
        fs::set_permissions(files.path("server.key"), Permissions::from_mode(0o600)).unwrap();
        fs::write(files.path("server.ext"), "subjectAltName=DNS:localhost\n").unwrap();
        openssl(&[
            "x509",
            "-req",
            "-days",
            "2",
            "-in",
            "server.csr",
            "-CA",
            "ca.pem",
            "-CAkey",
            "ca.key",
            "-CAcreateserial",
            "-extfile",
            "server.ext",
            "-out",
            "server.pem",
        ]);
        files
    }

    pub fn path(&self, name: &str) -> PathBuf {
        self.folder.path().join(name)
    }

    fn text(&self, name: &str) -> String {
        self.path(name).to_str().unwrap().to_owned()
    }
}

/// Returns the value of a variable with the path of a program.
fn program(variable: &str) -> PathBuf {
    match env::var_os(variable) {
        Some(program) => program.into(),
        None => panic!("Set {variable}. See docs/development.md."),
    }
}

/// Returns the running server, or starts a new one. The server ends together
/// with its last test.
fn shared(slot: &Mutex<Weak<TestServer>>, start: impl FnOnce() -> TestServer) -> Arc<TestServer> {
    let mut slot = slot.lock().unwrap_or_else(|error| error.into_inner());
    if let Some(server) = slot.upgrade() {
        return server;
    }
    let server = Arc::new(start());
    *slot = Arc::downgrade(&server);
    server
}

fn run(program: &Path, arguments: &[&str]) {
    let output = Command::new(program).args(arguments).output().unwrap();
    assert!(output.status.success(), "{output:?}");
}

/// Starts a program that ends together with the test.
pub fn supervise(program: &Path, arguments: &[&str], signal: &str, log: &Path) -> Child {
    let log = File::create(log).unwrap();
    Command::new("/bin/sh")
        .args(["-c", SUPERVISOR, signal])
        .arg(program)
        .args(arguments)
        .stdin(Stdio::piped())
        .stdout(log.try_clone().unwrap())
        .stderr(log)
        .spawn()
        .unwrap()
}

pub fn free_port() -> u16 {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    listener.local_addr().unwrap().port()
}

/// Forwards each new connection to the next address, and later ones to the last
/// address. A name with several servers behind it, such as a reader endpoint,
/// behaves in this way. Returns the port.
pub fn forward(addresses: Vec<u16>) -> u16 {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let last = *addresses.last().unwrap();
    let mut targets = addresses.into_iter().chain(std::iter::repeat(last));
    thread::spawn(move || {
        for client in listener.incoming() {
            let client = client.unwrap();
            let server = TcpStream::connect(("127.0.0.1", targets.next().unwrap())).unwrap();
            for (mut from, mut to) in [
                (client.try_clone().unwrap(), server.try_clone().unwrap()),
                (server, client),
            ] {
                thread::spawn(move || {
                    let _ = io::copy(&mut from, &mut to);
                    let _ = to.shutdown(Shutdown::Write);
                });
            }
        }
    });
    port
}

/// Waits until the server accepts the user.
fn wait_for(profile: &Profile, password: &Password, log: &Path) -> Connection {
    let start = Instant::now();
    loop {
        match Connection::open(profile.clone(), password.clone(), &Control::default()) {
            Ok(connection) => return connection,
            Err(error) if start.elapsed() > START_LIMIT => {
                let log = fs::read_to_string(log).unwrap_or_default();
                panic!("{error}\n{log}");
            }
            Err(_) => thread::sleep(POLL_INTERVAL),
        }
    }
}

fn server(port: u16, user: &str, database: Option<&str>) -> Server {
    Server {
        host: "localhost".to_owned(),
        port,
        user: user.to_owned(),
        database: database.map(str::to_owned),
        tls: Tls::Unverified,
        tunnel: None,
    }
}

/// Creates the table `numbers` with the columns `n` and `label`.
/// Creates the table `numbers` with many rows.
pub fn create_numbers(session: &Session) {
    write(
        session,
        "CREATE TABLE numbers (n int NOT NULL PRIMARY KEY, label varchar(40) NOT NULL)",
    );
    write(session, "INSERT INTO numbers VALUES (1, 'row 1')");
    let mut count = 1;
    while count < ROW_COUNT {
        write(
            session,
            &format!(
                "INSERT INTO numbers SELECT n + {count}, CONCAT('row ', n + {count}) FROM numbers"
            ),
        );
        count *= 2;
    }
}

/// Returns a server of the MySQL family.
pub fn mysql() -> Arc<TestServer> {
    static SERVER: Mutex<Weak<TestServer>> = Mutex::new(Weak::new());
    shared(&SERVER, start_mysql)
}

/// Starts another server of the MySQL family.
pub fn start_mysql() -> TestServer {
    let program = program("YOROZU_TEST_MYSQLD");
    let folder = Files::new();
    let base = program.parent().and_then(Path::parent).unwrap();
    let base_argument = format!("--basedir={}", base.display());
    let data_argument = format!("--datadir={}", folder.text("data"));
    // MariaDB removes the temporary tables of all servers from this folder at its
    // start. Another server then stops with a failure.
    let temporary = folder.path("tmp");
    fs::create_dir(&temporary).unwrap();
    let temporary_argument = format!("--tmpdir={}", temporary.display());
    let install = base.join("scripts/mariadb-install-db");
    if install.exists() {
        run(
            &install,
            &[
                "--no-defaults",
                &base_argument,
                &data_argument,
                &temporary_argument,
                "--auth-root-authentication-method=normal",
            ],
        );
    } else {
        run(
            &program,
            &[
                "--no-defaults",
                "--initialize-insecure",
                &base_argument,
                &data_argument,
                &temporary_argument,
            ],
        );
    }
    let port = free_port();
    let log = folder.path("log");
    let mut process = supervise(
        &program,
        &[
            "--no-defaults",
            &base_argument,
            &data_argument,
            &temporary_argument,
            &format!("--port={port}"),
            &format!("--socket={}", folder.text("s")),
            &format!("--pid-file={}", folder.text("pid")),
            &format!("--ssl-ca={}", folder.text("ca.pem")),
            &format!("--ssl-cert={}", folder.text("server.pem")),
            &format!("--ssl-key={}", folder.text("server.key")),
            "--bind-address=127.0.0.1",
            "--loose-mysqlx=OFF",
            "--loose-local-infile=ON",
            "--skip-log-bin",
        ],
        "KILL",
        &log,
    );
    let root = Profile::new(Target::MySql(server(port, "root", None)));
    let connection = wait_for(&root, &Password::none(), &log);
    let session = connection.main();
    let password = PASSWORD.replace('\\', "\\\\").replace('\'', "''");
    for host in ["localhost", "%"] {
        write(
            session,
            &format!("CREATE USER '{USER}'@'{host}' IDENTIFIED BY '{password}'"),
        );
        write(
            session,
            &format!("GRANT ALL ON *.* TO '{USER}'@'{host}' WITH GRANT OPTION"),
        );
    }
    write(
        session,
        &format!("CREATE DATABASE {DATABASE} CHARACTER SET utf8mb4"),
    );
    let test_server = TestServer {
        profile: Profile::new(Target::MySql(server(port, USER, Some(DATABASE)))),
        sql: Sql {
            sleep: "SELECT SLEEP(30)",
            slow_change: "UPDATE {table} SET a = a + 1 WHERE SLEEP(30) = 0",
            session_id: "SELECT CONNECTION_ID()",
            session: "SELECT 1 FROM information_schema.PROCESSLIST WHERE ID = {id}",
            active_session: "SELECT 1 FROM information_schema.PROCESSLIST \
                             WHERE ID = {id} AND COMMAND <> 'Sleep'",
            kill: "KILL {id}",
        },
        folder,
        input: process.stdin.take(),
        process,
    };
    create_numbers(test_server.connect().main());
    test_server
}

/// Returns a PostgreSQL server.
pub fn postgres() -> Arc<TestServer> {
    static SERVER: Mutex<Weak<TestServer>> = Mutex::new(Weak::new());
    shared(&SERVER, start_postgres)
}

fn start_postgres() -> TestServer {
    let program = program("YOROZU_TEST_POSTGRES");
    let folder = Files::new();
    fs::write(folder.path("password"), PASSWORD).unwrap();
    run(
        &program.with_file_name("initdb"),
        &[
            "--pgdata",
            &folder.text("data"),
            "--username",
            USER,
            "--pwfile",
            &folder.text("password"),
            "--auth=scram-sha-256",
            "--encoding=UTF8",
            "--locale=C",
        ],
    );
    let port = free_port();
    let log = folder.path("log");
    let mut process = supervise(
        &program,
        &[
            "-D",
            &folder.text("data"),
            "-p",
            &port.to_string(),
            "-k",
            folder.folder.path().to_str().unwrap(),
            "-h",
            "127.0.0.1",
            "-c",
            "ssl=on",
            "-c",
            &format!("ssl_cert_file={}", folder.text("server.pem")),
            "-c",
            &format!("ssl_key_file={}", folder.text("server.key")),
        ],
        "INT",
        &log,
    );
    let first = Profile::new(Target::PostgreSql(server(port, USER, Some("postgres"))));
    let password = Password::text(PASSWORD);
    let connection = wait_for(&first, &password, &log);
    write(connection.main(), &format!("CREATE DATABASE {DATABASE}"));
    let test_server = TestServer {
        profile: Profile::new(Target::PostgreSql(server(port, USER, Some(DATABASE)))),
        sql: Sql {
            sleep: "SELECT pg_sleep(30)",
            slow_change: "UPDATE {table} SET a = a + 1 WHERE pg_sleep(30) IS NOT NULL",
            session_id: "SELECT pg_backend_pid()",
            session: "SELECT 1 FROM pg_stat_activity WHERE pid = {id}",
            active_session: "SELECT 1 FROM pg_stat_activity WHERE pid = {id} AND state = 'active'",
            kill: "SELECT pg_terminate_backend({id})",
        },
        folder,
        input: process.stdin.take(),
        process,
    };
    create_numbers(test_server.connect().main());
    test_server
}

/// Connects with the password of the tests.
pub fn open(profile: Profile) -> Connection {
    try_open(profile).unwrap()
}

pub fn try_open(profile: Profile) -> Result<Connection, Error> {
    Connection::open(profile, Password::text(PASSWORD), &Control::default())
}

/// Runs a statement, and returns all events.
pub fn events(
    session: &Session,
    statement: &Statement,
    limit: usize,
) -> Result<(Vec<Event>, Outcome), Error> {
    let mut events = Vec::new();
    let outcome = session.run(statement, limit, &Control::default(), &mut |event| {
        events.push(event);
    })?;
    Ok((events, outcome))
}

/// Returns the rows of all events.
pub fn rows_of(events: Vec<Event>) -> Vec<Row> {
    events
        .into_iter()
        .filter_map(|event| match event {
            Event::Rows(rows) => Some(rows),
            _ => None,
        })
        .flatten()
        .collect()
}

/// Returns all rows of a statement that only reads.
pub fn rows(session: &Session, text: &str) -> Vec<Row> {
    let result = events(session, &Statement::read(text), usize::MAX);
    match result {
        Ok((events, _)) => rows_of(events),
        Err(error) => panic!("{error}\n{text}"),
    }
}

/// Returns the first value of a statement.
pub fn value(session: &Session, text: &str) -> Value {
    rows(session, text).remove(0).remove(0)
}

/// Runs a statement that changes something. Returns the number of rows.
pub fn write(session: &Session, text: &str) -> u64 {
    let result = events(session, &Statement::write(text), usize::MAX);
    match result {
        Ok((events, _)) => events
            .into_iter()
            .find_map(|event| match event {
                Event::Affected(count) => Some(count),
                _ => None,
            })
            .unwrap_or(0),
        Err(error) => panic!("{error}\n{text}"),
    }
}

pub fn try_run(session: &Session, access: Access, text: &str) -> Result<Vec<Row>, Error> {
    let statement = Statement {
        text: text.to_owned(),
        access,
    };
    events(session, &statement, usize::MAX).map(|(events, _)| rows_of(events))
}

pub fn change(text: impl Into<String>, expected_rows: Option<u64>) -> Change {
    Change {
        text: text.into(),
        expected_rows,
    }
}

pub fn wait_until(mut is_done: impl FnMut() -> bool) {
    let start = Instant::now();
    while !is_done() {
        assert!(
            start.elapsed() < Duration::from_secs(10),
            "the state did not change"
        );
        thread::sleep(Duration::from_millis(5));
    }
}
