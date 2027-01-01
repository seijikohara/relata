//! DynamoDB. The tests use Moto, which imitates the service, because the program of Amazon
//! has license terms that a person has to accept.

mod changes;
mod console;
mod places;
mod reading;
mod sign_in;

use std::{
    fs,
    io::{Read as _, Write as _},
    net::TcpStream,
    process::{Child, ChildStdin},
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
const START_LIMIT: Duration = Duration::from_secs(60);
const REGION: &str = "ap-northeast-1";
/// The version of the API in the names of the operations.
const API: &str = "DynamoDB_20120810";

/// A running server. It keeps the tables in its memory.
struct TestServer {
    port: u16,
    is_encrypted: bool,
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
    /// Returns the running server, or starts a new one. The tests use different tables.
    fn shared() -> Arc<Self> {
        static SERVER: Mutex<Weak<TestServer>> = Mutex::new(Weak::new());
        let mut slot = SERVER.lock().unwrap_or_else(|error| error.into_inner());
        slot.upgrade().unwrap_or_else(|| {
            let server = Arc::new(Self::start(false));
            *slot = Arc::downgrade(&server);
            server
        })
    }

    /// Starts a server that accepts every access key.
    fn start(is_encrypted: bool) -> Self {
        let mut server = Self {
            port: free_port(),
            is_encrypted,
            files: Files::new(),
            input: None,
            process: None,
        };
        server.run();
        server
    }

    /// Starts the program without tables.
    fn run(&mut self) {
        let log = self.files.path("log");
        let port = self.port.to_string();
        let mut arguments = vec!["-H", "127.0.0.1", "-p", &port];
        let (certificate, key) = (self.files.text("server.pem"), self.files.text("server.key"));
        if self.is_encrypted {
            arguments.extend(["-c", &certificate, "-k", &key]);
        }
        let mut process = supervise(&program("YOROZU_TEST_MOTO"), &arguments, "TERM", &log);
        self.input = process.stdin.take();
        self.process = Some(process);
        let start = Instant::now();
        while let Err(error) = try_open(self.profile(|_| {}), PASSWORD) {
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

    /// Returns the settings of a connection, with a change.
    fn profile(&self, change: impl FnOnce(&mut Server)) -> Profile {
        let mut server = Server {
            host: "localhost".to_owned(),
            port: self.port,
            user: USER.to_owned(),
            database: Some(REGION.to_owned()),
            tls: match self.is_encrypted {
                true => Tls::Verified {
                    ca_file: Some(self.files.path("ca.pem")),
                },
                false => Tls::Off,
            },
            tunnel: None,
        };
        change(&mut server);
        Profile::new(Target::DynamoDb(server))
    }

    fn open(&self) -> DataStore {
        try_open(self.profile(|_| {}), PASSWORD).unwrap()
    }

    /// Sends a request without Yorozu and without a signature. The header selects the service.
    fn send(&self, service: &str, headers: &str, path: &str, body: &str) -> String {
        assert!(
            !self.is_encrypted,
            "the function does not encrypt a request"
        );
        let mut stream = TcpStream::connect(("127.0.0.1", self.port)).unwrap();
        let request = format!(
            "POST {path} HTTP/1.1\r\nHost: localhost\r\n{headers}\r\nConnection: close\r\n\
             Authorization: AWS4-HMAC-SHA256 Credential=test/20270101/{REGION}/{service}/\
             aws4_request, SignedHeaders=host, Signature=0\r\nContent-Length: {}\r\n\r\n{body}",
            body.len()
        );
        stream.write_all(request.as_bytes()).unwrap();
        let mut answer = String::new();
        stream.read_to_string(&mut answer).unwrap();
        let (head, text) = answer.split_once("\r\n\r\n").unwrap();
        let status = head.split(' ').nth(1).unwrap();
        assert_eq!(status, "200", "{path} {body}: {answer}");
        text.to_owned()
    }

    /// Performs an operation of DynamoDB.
    fn call(&self, operation: &str, body: &str) -> Data {
        let headers =
            format!("Content-Type: application/x-amz-json-1.0\r\nX-Amz-Target: {API}.{operation}");
        let answer = self.send("dynamodb", &headers, "/", body);
        Data::parse(&answer).unwrap_or_else(|error| panic!("{error}: {answer}"))
    }

    /// Creates a table with the text `id` as the partition key.
    fn create(&self, name: &str) -> Place {
        self.call(
            "CreateTable",
            &format!(
                r#"{{"TableName": "{name}", "BillingMode": "PAY_PER_REQUEST",
                "KeySchema": [{{"AttributeName": "id", "KeyType": "HASH"}}],
                "AttributeDefinitions": [{{"AttributeName": "id", "AttributeType": "S"}}]}}"#
            ),
        );
        table(name)
    }

    /// Adds an item in the form of the API.
    fn put(&self, table: &str, item: &str) {
        let body = format!(r#"{{"TableName": "{table}", "Item": {item}}}"#);
        self.call("PutItem", &body);
    }
}

fn try_open(profile: Profile, password: &str) -> Result<DataStore, Error> {
    let password = match password {
        "" => Password::none(),
        text => Password::text(text),
    };
    DataStore::open(profile, password, &Control::default())
}

fn table(name: &str) -> Place {
    Place::new(PlaceKind::Table, [name])
}

fn index(table: &str, name: &str) -> Place {
    Place::new(PlaceKind::SecondaryIndex, [table, name])
}

fn parse(text: &str) -> Data {
    Data::parse(text).unwrap()
}

fn all() -> DocumentQuery {
    DocumentQuery {
        filter: String::new(),
        sort: Vec::new(),
        page_size: 1000,
    }
}

/// Reads the first page of a query.
fn read(store: &DataStore, place: &Place, query: &DocumentQuery) -> Vec<Document> {
    let documents = store.documents().unwrap();
    let page = documents.page(place, query, None, &Control::default());
    page.unwrap_or_else(|error| panic!("{error}")).documents
}

/// Reads the item with a text as its key.
fn find(store: &DataStore, place: &Place, id: &str) -> Option<Document> {
    let mut items = read(store, place, &all()).into_iter();
    items.find(|item| item.id.get("id").and_then(Data::as_text) == Some(id))
}

/// Returns all items as texts in their order.
fn contents(store: &DataStore, place: &Place) -> Vec<String> {
    let items = read(store, place, &all()).into_iter();
    let mut texts: Vec<String> = items.map(|item| item.value.to_text()).collect();
    texts.sort_unstable();
    texts
}
