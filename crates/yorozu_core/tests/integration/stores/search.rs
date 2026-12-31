//! Elasticsearch and OpenSearch. The tests use only OpenSearch, because the programs of
//! Elasticsearch have license terms that a person has to accept.

mod changes;
mod console;
mod documents;
mod places;
mod sign_in;

use std::{
    fs,
    io::{Read as _, Write as _},
    net::TcpStream,
    path::Path,
    process::{Child, ChildStdin, Command},
    sync::{Arc, Mutex, Weak},
    thread,
    time::{Duration, Instant},
};

use yorozu_core::{
    Control, Data, DataStore, Document, DocumentQuery, Error, Password, Place, PlaceKind, Profile,
    Server, Target, Tls,
};

use crate::servers::{Files, PASSWORD, USER, free_port, program, supervise};

/// The time that a server can take to start.
const START_LIMIT: Duration = Duration::from_secs(180);
/// A user who can only search the index [`LIMITED_INDEX`].
const LIMITED_USER: &str = "limited";
const LIMITED_INDEX: &str = "limited";

/// The settings of every server.
const SETTINGS: &str = "\
discovery.type: single-node
network.host: 127.0.0.1
bootstrap.memory_lock: false
cluster.routing.allocation.disk.threshold_enabled: false
action.auto_create_index: false
";
/// The settings for encrypted connections and a sign-in.
const SECURITY: &str = "\
plugins.security.allow_default_init_securityindex: true
plugins.security.authcz.admin_dn: [\"CN=nobody\"]
plugins.security.ssl.transport.pemcert_filepath: server.pem
plugins.security.ssl.transport.pemkey_filepath: server.key
plugins.security.ssl.transport.pemtrustedcas_filepath: ca.pem
plugins.security.ssl.transport.enforce_hostname_verification: false
plugins.security.ssl.http.enabled: true
plugins.security.ssl.http.pemcert_filepath: server.pem
plugins.security.ssl.http.pemkey_filepath: server.key
plugins.security.ssl.http.pemtrustedcas_filepath: ca.pem
";

/// A running server.
struct TestServer {
    port: u16,
    transport_port: u16,
    has_security: bool,
    files: Files,
    input: Option<ChildStdin>,
    process: Option<Child>,
}

impl Drop for TestServer {
    fn drop(&mut self) {
        self.stop();
    }
}

/// Copies a folder with its files.
fn copy(from: &Path, to: &Path) {
    fs::create_dir_all(to).unwrap();
    for entry in fs::read_dir(from).unwrap() {
        let entry = entry.unwrap();
        let target = to.join(entry.file_name());
        if entry.file_type().unwrap().is_dir() {
            copy(&entry.path(), &target);
        } else {
            fs::copy(entry.path(), target).unwrap();
        }
    }
}

impl TestServer {
    /// Returns the running server without a sign-in, or starts a new one. The tests use
    /// different indexes.
    fn shared() -> Arc<Self> {
        static SERVER: Mutex<Weak<TestServer>> = Mutex::new(Weak::new());
        Self::from_slot(&SERVER, false)
    }

    /// Returns the running server with encryption and a sign-in, or starts a new one.
    fn secured() -> Arc<Self> {
        static SERVER: Mutex<Weak<TestServer>> = Mutex::new(Weak::new());
        Self::from_slot(&SERVER, true)
    }

    fn from_slot(slot: &Mutex<Weak<Self>>, has_security: bool) -> Arc<Self> {
        let mut slot = slot.lock().unwrap_or_else(|error| error.into_inner());
        slot.upgrade().unwrap_or_else(|| {
            let server = Arc::new(Self::start(has_security));
            *slot = Arc::downgrade(&server);
            server
        })
    }

    fn start(has_security: bool) -> Self {
        let mut server = Self {
            port: free_port(),
            transport_port: free_port(),
            has_security,
            files: Files::new(),
            input: None,
            process: None,
        };
        let path = |name: &str| server.files.path(name);
        copy(
            &program("YOROZU_TEST_OPENSEARCH").join("config"),
            &path("conf"),
        );
        let mut settings = format!(
            "{SETTINGS}http.port: {}\ntransport.port: {}\npath.data: {}\npath.logs: {}\n",
            server.port,
            server.transport_port,
            server.files.text("data"),
            server.files.text("logs"),
        );
        if has_security {
            settings.push_str(SECURITY);
            for name in ["ca.pem", "server.pem", "server.key"] {
                fs::copy(path(name), path("conf").join(name)).unwrap();
            }
            write_users(&path("conf/opensearch-security"));
        } else {
            settings.push_str("plugins.security.disabled: true\n");
        }
        fs::write(path("conf/opensearch.yml"), settings).unwrap();
        server.run();
        server
    }

    /// Starts the program with the existing data.
    fn run(&mut self) {
        let home = program("YOROZU_TEST_OPENSEARCH");
        let log = self.files.path("log");
        let mut process = supervise(
            "/usr/bin/env".as_ref(),
            &[
                &format!("OPENSEARCH_JAVA_HOME={}", home.join("jdk").display()),
                &format!("OPENSEARCH_PATH_CONF={}", self.files.text("conf")),
                "OPENSEARCH_JAVA_OPTS=-Xms512m -Xmx512m",
                home.join("bin/opensearch").to_str().unwrap(),
            ],
            "TERM",
            &log,
        );
        self.input = process.stdin.take();
        self.process = Some(process);
        let start = Instant::now();
        while let Err(error) = try_open(self.profile(|_| {}), self.password()) {
            if start.elapsed() > START_LIMIT {
                let log = fs::read_to_string(&log).unwrap_or_default();
                panic!("{error}\n{log}");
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

    fn password(&self) -> &'static str {
        if self.has_security { PASSWORD } else { "" }
    }

    /// Returns the settings of the administrator, with a change.
    fn profile(&self, change: impl FnOnce(&mut Server)) -> Profile {
        let mut server = Server {
            host: "localhost".to_owned(),
            port: self.port,
            user: if self.has_security { USER } else { "" }.to_owned(),
            database: None,
            tls: match self.has_security {
                true => Tls::Verified {
                    ca_file: Some(self.files.path("ca.pem")),
                },
                false => Tls::Off,
            },
            tunnel: None,
        };
        change(&mut server);
        Profile::new(Target::Search(server))
    }

    fn open(&self) -> DataStore {
        try_open(self.profile(|_| {}), self.password()).unwrap()
    }

    /// Sends a request without Yorozu, and returns the status and the content.
    fn try_send(&self, method: &str, path: &str, body: &str) -> (u16, String) {
        assert!(
            !self.has_security,
            "the function does not encrypt a request"
        );
        let mut stream = TcpStream::connect(("127.0.0.1", self.port)).unwrap();
        let request = format!(
            "{method} {path} HTTP/1.1\r\nHost: localhost\r\nContent-Type: application/json\r\n\
             Connection: close\r\nContent-Length: {}\r\n\r\n{body}",
            body.len()
        );
        stream.write_all(request.as_bytes()).unwrap();
        let mut answer = String::new();
        stream.read_to_string(&mut answer).unwrap();
        let (head, body) = answer.split_once("\r\n\r\n").unwrap();
        (
            head.split(' ').nth(1).unwrap().parse().unwrap(),
            body.to_owned(),
        )
    }

    /// Sends a request that must succeed, and returns the JSON of the answer.
    fn send(&self, method: &str, path: &str, body: &str) -> Data {
        let (status, answer) = self.try_send(method, path, body);
        assert!(
            (200..300).contains(&status),
            "{method} {path}: {status} {answer}"
        );
        Data::parse(&answer).unwrap_or_else(|error| panic!("{error}: {answer}"))
    }

    /// Adds documents to an index. Each one has an identifier and a content.
    fn fill(&self, index: &str, documents: impl IntoIterator<Item = (String, String)>) {
        let lines = documents
            .into_iter()
            .map(|(id, content)| format!("{{\"index\": {{\"_id\": \"{id}\"}}}}\n{content}\n"));
        let path = format!("/{index}/_bulk?refresh=true");
        let answer = self.send("POST", &path, &lines.collect::<String>());
        assert_eq!(answer.get("errors"), Some(&Data::Bool(false)));
    }
}

/// Writes the users and their rights. The user [`USER`] can do everything.
fn write_users(folder: &Path) {
    let tool = "plugins/opensearch-security/tools/hash.sh";
    let home = program("YOROZU_TEST_OPENSEARCH");
    let output = Command::new("/bin/bash")
        .arg(home.join(tool))
        .args(["-p", PASSWORD])
        .env("OPENSEARCH_JAVA_HOME", home.join("jdk"))
        .output()
        .unwrap();
    let text = String::from_utf8_lossy(&output.stdout).into_owned();
    let hash = text
        .lines()
        .find(|line| line.starts_with("$2"))
        .unwrap_or_else(|| {
            panic!("the output has no hash: {output:?}");
        });
    let users = format!(
        "_meta: {{type: internalusers, config_version: 2}}\n\
         {USER}: {{hash: '{hash}', backend_roles: [admin]}}\n\
         {LIMITED_USER}: {{hash: '{hash}'}}\n"
    );
    let roles = format!(
        "_meta: {{type: roles, config_version: 2}}\n\
         limited: {{index_permissions: [{{index_patterns: ['{LIMITED_INDEX}*'], \
         allowed_actions: ['indices:data/read/search*']}}]}}\n"
    );
    let mapping = format!(
        "_meta: {{type: rolesmapping, config_version: 2}}\n\
         all_access: {{backend_roles: [admin]}}\n\
         limited: {{users: ['{LIMITED_USER}']}}\n"
    );
    for (name, text) in [
        ("internal_users.yml", users),
        ("roles.yml", roles),
        ("roles_mapping.yml", mapping),
    ] {
        fs::write(folder.join(name), text).unwrap();
    }
}

fn try_open(profile: Profile, password: &str) -> Result<DataStore, Error> {
    let password = match password {
        "" => Password::none(),
        text => Password::text(text),
    };
    DataStore::open(profile, password, &Control::default())
}

fn index(name: &str) -> Place {
    Place::new(PlaceKind::Index, [name])
}

fn all() -> DocumentQuery {
    DocumentQuery {
        filter: String::new(),
        sort: Vec::new(),
        page_size: 100,
    }
}

/// Reads the first page of a query.
fn read(store: &DataStore, place: &Place, query: &DocumentQuery) -> Vec<Document> {
    let documents = store.documents().unwrap();
    let page = documents.page(place, query, None, &Control::default());
    page.unwrap_or_else(|error| panic!("{error}")).documents
}

/// Reads a document by its identifier.
fn find(store: &DataStore, place: &Place, id: &str) -> Option<Document> {
    let id = Data::text(id).to_text();
    let query = DocumentQuery {
        filter: format!("{{ids: {{values: [{id}]}}}}"),
        ..all()
    };
    read(store, place, &query).pop()
}

/// Returns the identifiers of documents.
fn ids(documents: &[Document]) -> Vec<&str> {
    let ids = documents.iter().map(|document| document.value.get("_id"));
    ids.map(|id| id.and_then(Data::as_text).unwrap()).collect()
}
