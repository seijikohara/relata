//! The ends of requests that Moto does not produce. The answers follow the documentation of
//! DynamoDB.

mod changes;
mod console;
mod reading;
mod work;

use std::{
    io::{Read as _, Write as _},
    net::{TcpListener, TcpStream},
    sync::{Arc, Mutex},
    thread,
    time::Duration,
};

use serde_json::{Value, json};

use super::Context;
use crate::{
    Control, Data, DataStore, Document, DocumentQuery, Error, Password, Place, PlaceKind, Profile,
    Server, Target, Tls, connection::lock,
};

/// The time between two looks at a condition.
const PAUSE: Duration = Duration::from_millis(5);

/// What the server sends for a request.
enum Answer {
    Json(u16, Value),
    /// The end of the connection.
    Close,
}

fn ok(body: Value) -> Answer {
    Answer::Json(200, body)
}

fn failed(code: &str) -> Answer {
    let kind = format!("com.amazonaws.dynamodb.v20120810#{code}");
    Answer::Json(400, json!({"__type": kind, "message": "The reason"}))
}

/// A request that the server received.
#[derive(Clone, Debug)]
struct Received {
    operation: String,
    head: String,
    body: Value,
}

/// A server that answers as DynamoDB.
struct Host {
    store: Arc<DataStore>,
    context: Context,
    log: Arc<Mutex<Vec<Received>>>,
}

impl Host {
    /// Starts a server with the table `orders`. The function answers the other operations.
    fn start(answer: impl Fn(&Received) -> Answer + Send + Sync + 'static) -> Self {
        Self::start_with(Password::text("s3cret"), move |request| {
            match request.operation.as_str() {
                "ListTables" => ok(json!({"TableNames": ["orders"]})),
                "DescribeTable" => ok(json!({"Table": table("orders")})),
                _ => answer(request),
            }
        })
        .unwrap()
    }

    /// Starts a server that also decides about the sign-in.
    fn start_with(
        password: Password,
        answer: impl Fn(&Received) -> Answer + Send + Sync + 'static,
    ) -> Result<Self, Error> {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let log = Arc::new(Mutex::new(Vec::new()));
        let answer = Arc::new(answer);
        thread::spawn({
            let log = log.clone();
            move || {
                for stream in listener.incoming() {
                    let (log, answer) = (log.clone(), answer.clone());
                    thread::spawn(move || serve(stream.unwrap(), &log, &*answer));
                }
            }
        });
        let profile = Profile::new(Target::DynamoDb(Server {
            host: "127.0.0.1".to_owned(),
            port,
            user: "AKIA1".to_owned(),
            database: Some("us-east-1".to_owned()),
            tls: Tls::Off,
            tunnel: None,
        }));
        let mut kept = None;
        let store = DataStore::with(profile, password, |context, _| {
            kept = Some(context.clone());
            super::open(context, &Control::default())
        })?;
        Ok(Self {
            context: kept.unwrap(),
            store: Arc::new(store),
            log,
        })
    }

    /// Returns the requests for an operation.
    fn requests(&self, operation: &str) -> Vec<Received> {
        let log = lock(&self.log);
        let requests = log.iter().filter(|request| request.operation == operation);
        requests.cloned().collect()
    }

    fn wait_for(&self, operation: &str) {
        while self.requests(operation).is_empty() {
            thread::sleep(PAUSE);
        }
    }
}

fn serve(
    mut stream: TcpStream,
    log: &Mutex<Vec<Received>>,
    answer: &dyn Fn(&Received) -> Answer,
) -> Option<()> {
    loop {
        let mut head = Vec::new();
        let mut byte = [0];
        while !head.ends_with(b"\r\n\r\n") {
            stream.read_exact(&mut byte).ok()?;
            head.push(byte[0]);
        }
        let head = String::from_utf8(head).unwrap();
        assert!(head.starts_with("POST / HTTP/1.1\r\n"), "{head}");
        let header = |name: &str| {
            head.lines().find_map(|line| {
                let (known, value) = line.split_once(": ")?;
                known.eq_ignore_ascii_case(name).then(|| value.to_owned())
            })
        };
        let length = header("content-length").map_or(0, |length| length.parse().unwrap());
        let mut body = vec![0; length];
        stream.read_exact(&mut body).ok()?;
        let target = header("x-amz-target").unwrap();
        let request = Received {
            operation: target.split('.').nth(1)?.to_owned(),
            body: serde_json::from_slice(&body).unwrap(),
            head,
        };
        lock(log).push(request.clone());
        match answer(&request) {
            Answer::Close => return None,
            Answer::Json(status, body) => {
                let body = body.to_string();
                let length = body.len();
                let head = format!("HTTP/1.1 {status} X\r\nContent-Length: {length}\r\n\r\n");
                stream.write_all((head + &body).as_bytes()).ok()?;
            }
        }
    }
}

/// Describes a table with the partition key `id` and two indexes.
fn table(name: &str) -> Value {
    json!({
        "TableName": name, "TableStatus": "ACTIVE", "ItemCount": 3,
        "AttributeDefinitions": [{"AttributeName": "id", "AttributeType": "S"},
            {"AttributeName": "status", "AttributeType": "N"}],
        "KeySchema": [{"AttributeName": "id", "KeyType": "HASH"}],
        "GlobalSecondaryIndexes": [{"IndexName": "by-status", "ItemCount": 2,
            "KeySchema": [{"AttributeName": "status", "KeyType": "HASH"}]}],
        "LocalSecondaryIndexes": [{"IndexName": "local", "ItemCount": 1,
            "KeySchema": [{"AttributeName": "id", "KeyType": "HASH"}]}]
    })
}

fn orders() -> Place {
    Place::new(PlaceKind::Table, ["orders"])
}

fn query(filter: &str, page_size: usize) -> DocumentQuery {
    DocumentQuery {
        filter: filter.to_owned(),
        sort: Vec::new(),
        page_size,
    }
}

fn items(ids: &[&str]) -> Value {
    ids.iter().map(|id| json!({"id": {"S": id}})).collect()
}

fn document(text: &str) -> Document {
    super::changes::document(Data::parse(text).unwrap(), &["id".to_owned()])
}
