//! The ends of requests that a real server does not produce on demand.

use std::{
    io::{Read as _, Write as _},
    net::{TcpListener, TcpStream},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering::SeqCst},
        mpsc,
    },
    thread,
    time::Duration,
};

use serde_json::{Value as Json, json};

use crate::{
    Control, Data, DataStore, Document, DocumentChange, Error, Node, Password, Place, PlaceKind,
    Profile, Reply, Server, Target, Tls, connection::lock,
};

/// The time between two looks at a condition.
const PAUSE: Duration = Duration::from_millis(5);
const TERMINATED: &str = "Neo.ClientError.Transaction.Terminated";
const SYNTAX: &str = "Neo.ClientError.Statement.SyntaxError";
/// A statement that saves its changes in several transactions.
const PARTS: &str = "MATCH (n) CALL (n) { DELETE n } IN TRANSACTIONS";

/// What the server sends for a request.
enum Answer {
    /// Named columns, and one row or none.
    Row(&'static str, Option<Json>),
    Problem(&'static str),
    Status(u16, &'static str),
    /// Bytes instead of a response.
    Bytes(&'static str),
    /// The end of the connection.
    Close,
}

/// A server that speaks the Query API. It signs everybody in.
struct Host {
    store: Arc<DataStore>,
    /// The path and the statement of each request after the sign-in.
    log: Arc<Mutex<Vec<String>>>,
}

impl Host {
    /// Starts the server. The function answers the requests after the sign-in. It receives
    /// the end of the path and the statement.
    fn start(answer: impl Fn(&str, &str) -> Answer + Send + Sync + 'static) -> Self {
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
        let server = Server {
            host: "127.0.0.1".to_owned(),
            port,
            user: "neo4j".to_owned(),
            database: Some("neo4j".to_owned()),
            tls: Tls::Off,
            tunnel: None,
        };
        let profile = Profile::new(Target::Neo4j(server));
        let store = DataStore::open(profile, Password::text("pw"), &Control::default()).unwrap();
        Self {
            store: Arc::new(store),
            log,
        }
    }

    fn run(&self, text: &str, control: &Control) -> Result<Vec<Reply>, Error> {
        let console = self.store.console();
        let command = &console.plan(text, 0..text.len())[0];
        let mut replies = Vec::new();
        let permit = self.store.permit().ok();
        console.run(command, None, 10, permit, control, &mut |reply| {
            replies.push(reply);
        })?;
        Ok(replies)
    }

    /// Changes the value `a` of a node from 1 to 2.
    fn change(&self) -> Result<usize, Error> {
        let change = DocumentChange::Replace {
            before: Document {
                id: Data::text("4:a:1"),
                value: node(1),
                version: None,
            },
            after: node(2),
        };
        let place = Place::new(PlaceKind::Label, ["neo4j", "Shop"]);
        let documents = self.store.documents().unwrap();
        let permit = self.store.permit().unwrap();
        let report = documents.apply(&place, &[change], permit, &Control::default());
        report.map(|report| report.applied)
    }

    /// Returns the number of requests with a text.
    fn count(&self, part: &str) -> usize {
        let log = lock(&self.log);
        log.iter().filter(|line| line.contains(part)).count()
    }
}

fn node(a: i64) -> Data {
    Data::Node(Box::new(Node {
        id: "4:a:1".to_owned(),
        labels: vec!["Shop".to_owned()],
        properties: vec![("a".to_owned(), Data::integer(a))],
    }))
}

fn serve(
    mut stream: TcpStream,
    log: &Mutex<Vec<String>>,
    answer: &dyn Fn(&str, &str) -> Answer,
) -> Option<()> {
    loop {
        let (path, body) = read(&mut stream)?;
        let body: Json = serde_json::from_str(&body).unwrap_or_default();
        let statement = body["statement"].as_str().unwrap_or_default();
        let answer = if statement.contains("dbms.components") {
            let versions = json!({ "$type": "List", "_value": [text("2026.11.0")] });
            Answer::Row(
                r#""name", "versions""#,
                Some(json!([text("Neo4j Kernel"), versions])),
            )
        } else {
            lock(log).push(format!("{path} {statement}"));
            answer(&path, statement)
        };
        let (status, body) = match answer {
            Answer::Row(fields, row) => {
                let row = row.map(|row| row.to_string()).unwrap_or_default();
                let data = format!(r#"{{"fields": [{fields}], "values": [{row}]}}"#);
                (202, format!(r#"{{"data": {data}}}"#))
            }
            Answer::Problem(code) => {
                let problem = json!({ "code": code, "message": "It ended" });
                (202, json!({ "errors": [problem] }).to_string())
            }
            Answer::Status(status, body) => (status, body.to_owned()),
            Answer::Bytes(bytes) => {
                stream.write_all(bytes.as_bytes()).ok()?;
                return None;
            }
            Answer::Close => return None,
        };
        let length = body.len();
        let head = format!("HTTP/1.1 {status} X\r\nContent-Length: {length}\r\n\r\n");
        stream.write_all((head + &body).as_bytes()).ok()?;
    }
}

/// Reads a request. Returns its path after the name of the API, and its body.
fn read(stream: &mut TcpStream) -> Option<(String, String)> {
    let mut head = Vec::new();
    let mut byte = [0];
    while !head.ends_with(b"\r\n\r\n") {
        stream.read_exact(&mut byte).ok()?;
        head.push(byte[0]);
    }
    let head = String::from_utf8(head).unwrap().to_ascii_lowercase();
    let length = head
        .lines()
        .find_map(|line| line.strip_prefix("content-length:")?.trim().parse().ok());
    let mut body = vec![0; length.unwrap_or(0)];
    stream.read_exact(&mut body).ok()?;
    let mut words = head.split(' ');
    let (method, path) = (words.next()?, words.next()?);
    let path = path.split_once("/query/v2").map_or("", |(_, path)| path);
    Some((format!("{method} {path}"), String::from_utf8(body).unwrap()))
}

fn text(text: &str) -> Json {
    json!({ "$type": "String", "_value": text })
}

/// Answers the requests of a change of a node.
fn open_transaction(path: &str) -> Answer {
    match path {
        "post /tx" => Answer::Status(202, r#"{"transaction": {"id": "t1"}}"#),
        _ => {
            let value = json!({ "_element_id": "4:a:1", "_labels": ["Shop"], "_properties": {} });
            Answer::Row(
                r#""n""#,
                Some(json!([{ "$type": "Node", "_value": value }])),
            )
        }
    }
}

/// The ends of a request without an explanation of the server, and whether Yorozu lost the
/// connection.
fn unclear() -> [(fn() -> Answer, bool); 6] {
    [
        (
            || Answer::Status(504, "<html>Gateway Timeout</html>"),
            false,
        ),
        (|| Answer::Status(502, ""), false),
        (|| Answer::Status(202, r#"{"data": {"fields": ["#), false),
        (|| Answer::Close, true),
        (
            || Answer::Bytes("HTTP/1.1 202 X\r\nContent-Length: 90\r\n\r\n{"),
            true,
        ),
        (|| Answer::Bytes("not HTTP\r\n\r\n"), true),
    ]
}

#[test]
fn a_commit_without_an_answer_is_unknown() {
    for (answer, _) in unclear() {
        let host = Host::start(move |path, _| match path {
            "post /tx/t1/commit" => answer(),
            path => open_transaction(path),
        });
        assert_eq!(host.change(), Err(Error::CommitUnknown));
        assert_eq!(host.count("/commit"), 1);
    }
    // The server explains that it did not save the changes.
    let code = "Neo.ClientError.Transaction.TransactionNotFound";
    let host = Host::start(move |path, _| match path {
        "post /tx/t1/commit" => Answer::Problem(code),
        path => open_transaction(path),
    });
    let error = host.change().unwrap_err();
    assert!(matches!(&error, Error::Server(error) if error.code == code));
}

#[test]
fn a_change_without_an_answer_runs_once() {
    for (answer, is_lost) in unclear() {
        let host = Host::start(move |_, _| answer());
        let error = host.run("CREATE (:Shop)", &Control::default()).unwrap_err();
        match &error {
            Error::ConnectionLost(_) => assert!(is_lost, "{error:?}"),
            Error::Incomplete(_) => assert!(!is_lost, "{error:?}"),
            _ => panic!("{error:?} does not tell that the change can be there"),
        }
        assert_eq!(host.count("CREATE"), 1);
    }
    let host = Host::start(|_, _| Answer::Status(504, ""));
    let error = host.run("CREATE (:Shop)", &Control::default()).unwrap_err();
    let reason = "The server answered with the status 504.";
    assert_eq!(error, Error::Incomplete(reason.to_owned()));
}

#[test]
fn a_problem_in_an_open_transaction_discards_the_changes() {
    // The second statement is the comparison outside of the transaction.
    for part in ["SET n.`a`", "AS found"] {
        let host = Host::start(move |path, statement| match statement.contains(part) {
            true => Answer::Status(504, ""),
            false => open_transaction(path),
        });
        let error = host.change().unwrap_err();
        assert!(matches!(error, Error::NotPossible(_)), "{error:?}");
        assert_eq!((host.count("delete /tx/t1"), host.count("/commit")), (1, 0));
    }
}

#[test]
fn only_a_read_starts_again() {
    let is_first = AtomicBool::new(true);
    let host = Host::start(move |_, _| match is_first.swap(false, SeqCst) {
        true => Answer::Close,
        false => Answer::Row(r#""x""#, Some(json!([text("a")]))),
    });
    let replies = host.run("RETURN 'a' AS x", &Control::default()).unwrap();
    assert_eq!((replies.len(), host.count("RETURN 'a'")), (1, 2));

    let host = Host::start(|_, _| Answer::Status(504, ""));
    let error = host.run("RETURN 1", &Control::default()).unwrap_err();
    assert!(matches!(error, Error::NotPossible(_)), "{error:?}");
}

/// Cancels a statement as soon as the server received it. The server ends it after the
/// request to terminate its transaction, and sends `answer`. `list` answers the later
/// questions about the running transactions.
fn cancel(
    statement: &'static str,
    answer: fn() -> Answer,
    list: fn() -> Answer,
) -> (Result<Vec<Reply>, Error>, Host) {
    let (sender, started) = mpsc::channel();
    let is_terminated = AtomicBool::new(false);
    let host = Host::start(move |_, text| {
        if text.contains("SHOW TRANSACTIONS") {
            return match is_terminated.load(SeqCst) {
                true => list(),
                false => Answer::Row(r#""transactionId""#, Some(json!([self::text("neo4j-1")]))),
            };
        }
        if text.contains("TERMINATE") {
            is_terminated.store(true, SeqCst);
            return Answer::Row(r#""transactionId""#, None);
        }
        sender.send(()).unwrap();
        while !is_terminated.load(SeqCst) {
            thread::sleep(PAUSE);
        }
        answer()
    });
    let control = Control::default();
    let result = thread::scope(|scope| {
        let work = scope.spawn(|| host.run(statement, &control));
        started.recv().unwrap();
        control.cancel();
        work.join().unwrap()
    });
    (result, host)
}

fn no_transactions() -> Answer {
    Answer::Row(r#""transactionId""#, None)
}

#[test]
fn a_canceled_change_keeps_another_error() {
    let end = |answer| cancel("CREATE (:Shop)", answer, no_transactions).0;
    assert_eq!(end(|| Answer::Problem(TERMINATED)), Err(Error::Canceled));
    let reason = "The server answered with the status 504.".to_owned();
    assert_eq!(
        end(|| Answer::Status(504, "")),
        Err(Error::Incomplete(reason))
    );
    let error = end(|| Answer::Status(202, "{")).unwrap_err();
    assert!(matches!(error, Error::Incomplete(_)), "{error:?}");
    let error = end(|| Answer::Close).unwrap_err();
    assert!(matches!(error, Error::ConnectionLost(_)), "{error:?}");
    let error = end(|| Answer::Problem("Neo.ClientError.Statement.ArithmeticError"));
    assert!(matches!(error, Err(Error::Server(_))), "{error:?}");
    // The change was complete before the server received the cancellation.
    let result = end(|| Answer::Row(r#""x""#, None));
    assert!(result.is_ok(), "{result:?}");
}

#[test]
fn a_statement_with_several_transactions_can_leave_a_part() {
    let incomplete = |text: &str| Err(Error::Incomplete(text.to_owned()));
    let (result, _) = cancel(PARTS, || Answer::Problem(TERMINATED), no_transactions);
    assert_eq!(result, incomplete("The operation was canceled."));

    // Another user ended the statement, or a part of it failed.
    let host = Host::start(|_, _| Answer::Problem(TERMINATED));
    let text = format!("It ended ({TERMINATED}).");
    assert_eq!(host.run(PARTS, &Control::default()), incomplete(&text));

    // The server reads the complete statement before it starts.
    let host = Host::start(|_, _| Answer::Problem(SYNTAX));
    let error = host.run(PARTS, &Control::default()).unwrap_err();
    assert!(matches!(error, Error::Server(_)), "{error:?}");

    let host = Host::start(|_, _| Answer::Close);
    let error = host.run(PARTS, &Control::default()).unwrap_err();
    let Error::Incomplete(reason) = &error else {
        panic!("{error:?} does not tell that a part can be there");
    };
    assert!(reason.starts_with("The connection to the server was lost: "));
    assert_eq!(host.count(PARTS), 1);
}

#[test]
fn a_canceled_read_without_an_answer_needs_a_check() {
    const READ: &str = "MATCH (n) RETURN count(n)";
    let (result, _) = cancel(READ, || Answer::Problem(TERMINATED), no_transactions);
    assert_eq!(result, Err(Error::Canceled));
    for (answer, _) in unclear() {
        let (result, host) = cancel(READ, answer, no_transactions);
        assert_eq!(result, Err(Error::Canceled));
        assert_eq!((host.count(READ), host.count("TERMINATE")), (1, 1));
        assert!(host.count("SHOW TRANSACTIONS") > 1);

        let (result, _) = cancel(READ, answer, || Answer::Problem("Neo.ClientError.a.b"));
        let error = result.unwrap_err();
        assert!(matches!(error, Error::CancelFailed(_)), "{error:?}");
    }
}

#[test]
fn a_statement_that_does_not_end_is_a_failure() {
    let (sender, started) = mpsc::channel();
    let host = Host::start(move |_, text| {
        if text.contains("TRANSACTIONS") {
            return Answer::Problem("Neo.ClientError.Security.Forbidden");
        }
        sender.send(()).unwrap();
        loop {
            thread::park();
        }
    });
    let control = Control::default();
    let result = thread::scope(|scope| {
        let work = scope.spawn(|| host.run("CREATE (:Shop)", &control));
        started.recv().unwrap();
        control.cancel();
        work.join().unwrap()
    });
    let error = result.unwrap_err();
    let is_explained = matches!(&error, Error::CancelFailed(text) if text.contains("Forbidden"));
    assert!(is_explained, "{error:?}");
}

#[test]
fn a_protected_store_does_not_send_a_command_after_use() {
    let host = Host::start(|_, _| no_transactions());
    host.store.set_allows_changes(false);
    let result = host.run("USE system STOP DATABASE neo4j", &Control::default());
    assert_eq!(result, Err(Error::Protected));
    assert_eq!(host.count("STOP"), 0);
}

#[test]
fn a_statement_with_a_hidden_mode_has_no_plan() {
    let host = Host::start(|_, _| no_transactions());
    let text = "\\u0050ROFILE CREATE (n)";
    let console = host.store.console();
    let command = &console.plan(text, 0..text.len())[0];
    let error = console.explain(command, None, &Control::default());
    assert!(matches!(error, Err(Error::NotPossible(_))), "{error:?}");
    assert_eq!(host.count("CREATE"), 0);
}

#[test]
fn an_address_reaches_only_the_server_with_its_password() {
    const ERROR: &str = r#"{"errors": [{"code": "Neo.ClientError.Statement.ExternalResourceFailed",
        "message": "Cannot load from URL 'https://app:s3cret@host/a.csv': no answer"}]}"#;
    const WARNING: &str = r#"{"data": {"fields": ["a"], "values": []}, "notifications": [
        {"title": "Slow", "description": "https://app:s3cret@host/a.csv", "severity": "WARNING"}]}"#;
    let text = "LOAD CSV FROM 'https://app:s3cret@host/a.csv' AS a RETURN a";
    for answer in [ERROR, WARNING] {
        let host = Host::start(move |_, _| Answer::Status(202, answer));
        let shown = match host.run(text, &Control::default()) {
            Ok(replies) => format!("{replies:?}"),
            Err(error) => error.to_string(),
        };
        assert!(shown.contains("https://app:<hidden>@host/a.csv"), "{shown}");
        assert!(!shown.contains("s3cret"), "{shown}");
        assert_eq!(host.count(text), 1);
        let masked = host.store.console().mask_secrets(text);
        assert_eq!(masked, text.replace("s3cret", "<hidden>"));
    }
}
