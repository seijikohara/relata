//! A server for HTTP on this computer, and the JSON of its answers.

use std::{
    io::{BufRead as _, BufReader, Read as _, Write as _},
    net::{Ipv4Addr, TcpListener, TcpStream},
    sync::{
        Arc, Mutex, MutexGuard,
        atomic::{AtomicBool, Ordering},
    },
    thread,
};

use yorozu_core::Data;

use super::lock;

pub const ADDRESS: &str = "127.0.0.1";
/// The header with the name of the operation in a request for DynamoDB.
const OPERATION: &str = "x-amz-target";

/// A request of the connection.
#[derive(Clone, Copy, Debug)]
pub struct Message<'a> {
    pub method: &'a str,
    pub path: &'a str,
    /// The operation in a header. Only DynamoDB has one.
    pub operation: &'a str,
    pub body: &'a str,
}

/// A status of HTTP with JSON.
pub struct Answer {
    pub status: u16,
    pub body: Data,
}

impl Answer {
    pub fn ok(body: Data) -> Self {
        Self { status: 200, body }
    }
}

/// The content of a server, which answers the requests.
pub trait Service: Send + 'static {
    fn answer(&mut self, message: Message<'_>) -> Answer;

    /// Returns a name for a request that changes something.
    fn change(message: Message<'_>) -> Option<String>;
}

/// The running server. It ends together with the value.
pub struct Host<S: Service> {
    state: Arc<State<S>>,
    port: u16,
}

struct State<S> {
    service: Mutex<S>,
    is_ended: AtomicBool,
    changes: Mutex<Vec<String>>,
}

impl<S: Service> Host<S> {
    pub fn start(service: S) -> Self {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).expect("a port is free");
        let port = listener.local_addr().expect("the port has a number").port();
        let state = Arc::new(State {
            service: Mutex::new(service),
            is_ended: AtomicBool::new(false),
            changes: Mutex::default(),
        });
        thread::spawn({
            let state = state.clone();
            move || {
                for stream in listener.incoming() {
                    if state.is_ended.load(Ordering::SeqCst) {
                        break;
                    }
                    let state = state.clone();
                    // A client can close its connection at any time.
                    thread::spawn(move || stream.map(|stream| state.serve(&stream)));
                }
            }
        });
        Self { state, port }
    }

    pub fn port(&self) -> u16 {
        self.port
    }

    /// Answers a request without the network.
    pub fn send(&self, message: Message<'_>) -> (u16, Data) {
        let answer = self.service().answer(message);
        (answer.status, answer.body)
    }

    /// Returns the content, for example to change it like another user.
    pub fn service(&self) -> MutexGuard<'_, S> {
        lock(&self.state.service)
    }

    /// Returns the names of the requests that changed something.
    pub fn changes(&self) -> Vec<String> {
        lock(&self.state.changes).clone()
    }
}

impl<S: Service> Drop for Host<S> {
    fn drop(&mut self) {
        self.state.is_ended.store(true, Ordering::SeqCst);
        // The connection wakes the thread that waits for the next one.
        let _ = TcpStream::connect((Ipv4Addr::LOCALHOST, self.port));
    }
}

impl<S: Service> State<S> {
    /// Answers the requests of a connection until its end.
    fn serve(&self, stream: &TcpStream) -> std::io::Result<()> {
        let mut reader = BufReader::new(stream);
        loop {
            let mut line = String::new();
            if reader.read_line(&mut line)? == 0 {
                return Ok(());
            }
            let (mut length, mut operation) = (0, String::new());
            loop {
                let mut header = String::new();
                if reader.read_line(&mut header)? <= "\r\n".len() {
                    break;
                }
                let (name, value) = header.split_once(':').unwrap_or_default();
                if name.eq_ignore_ascii_case("content-length") {
                    length = value.trim().parse().unwrap_or_default();
                } else if name.eq_ignore_ascii_case(OPERATION) {
                    operation = value.trim().to_owned();
                }
            }
            let mut body = vec![0; length];
            reader.read_exact(&mut body)?;
            let body = String::from_utf8_lossy(&body);
            let mut parts = line.split(' ');
            let message = Message {
                method: parts.next().unwrap_or_default(),
                path: parts.next().unwrap_or_default(),
                operation: &operation,
                body: &body,
            };
            if let Some(change) = S::change(message) {
                lock(&self.changes).push(change);
            }
            let answer = lock(&self.service).answer(message);
            write(stream, message.method, &answer)?;
        }
    }
}

fn write(mut stream: &TcpStream, method: &str, answer: &Answer) -> std::io::Result<()> {
    let body = answer.body.to_text();
    let head = format!(
        "HTTP/1.1 {} X\r\nContent-Type: application/json; charset=UTF-8\r\n\
         Content-Length: {}\r\n\r\n",
        answer.status,
        body.len()
    );
    // The answer to `HEAD` has the length of a body, but no body.
    let body = if method == "HEAD" { "" } else { &body };
    stream.write_all((head + body).as_bytes())
}

/// Creates an object from names and values.
pub fn object<const N: usize>(fields: [(&str, Data); N]) -> Data {
    Data::Object(fields.map(|(name, value)| (name.to_owned(), value)).into())
}

pub fn number(value: usize) -> Data {
    Data::Number(value.to_string())
}

/// Reads JSON of the example itself.
pub fn json(text: &str) -> Data {
    Data::parse(text).expect("the example contains valid JSON")
}
