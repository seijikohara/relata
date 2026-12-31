//! A server for HTTP on this computer.

use std::{
    io::{BufRead as _, BufReader, Read as _, Write as _},
    net::{Ipv4Addr, TcpListener, TcpStream},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    thread,
};

use yorozu_core::Data;

use super::{super::lock, answers::Answer, cluster::Cluster};

pub const ADDRESS: &str = "127.0.0.1";
/// The methods that change something in each test.
const CHANGING: [&str; 2] = ["PUT", "DELETE"];
/// The end of the paths that release the memory of the server after a list.
const POINT_IN_TIME: &str = "/_search/point_in_time";

/// The running server. It ends together with the value.
pub struct Host {
    state: Arc<State>,
    port: u16,
}

struct State {
    cluster: Mutex<Cluster>,
    is_ended: AtomicBool,
    changes: Mutex<Vec<String>>,
}

impl Host {
    pub fn start(cluster: Cluster) -> Self {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).expect("a port is free");
        let port = listener.local_addr().expect("the port has a number").port();
        let state = Arc::new(State {
            cluster: Mutex::new(cluster),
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
    pub fn send(&self, method: &str, path: &str, body: &str) -> (u16, Data) {
        let answer = lock(&self.state.cluster).answer(method, path, body);
        (answer.status, answer.body)
    }

    /// Returns the method and the path of each request that changed something.
    pub fn changes(&self) -> Vec<String> {
        lock(&self.state.changes).clone()
    }
}

impl Drop for Host {
    fn drop(&mut self) {
        self.state.is_ended.store(true, Ordering::SeqCst);
        // The connection wakes the thread that waits for the next one.
        let _ = TcpStream::connect((Ipv4Addr::LOCALHOST, self.port));
    }
}

impl State {
    /// Answers the requests of a connection until its end.
    fn serve(&self, stream: &TcpStream) -> std::io::Result<()> {
        let mut reader = BufReader::new(stream);
        loop {
            let mut line = String::new();
            if reader.read_line(&mut line)? == 0 {
                return Ok(());
            }
            let mut length = 0;
            loop {
                let mut header = String::new();
                if reader.read_line(&mut header)? <= "\r\n".len() {
                    break;
                }
                let (name, value) = header.split_once(':').unwrap_or_default();
                if name.eq_ignore_ascii_case("content-length") {
                    length = value.trim().parse().unwrap_or_default();
                }
            }
            let mut body = vec![0; length];
            reader.read_exact(&mut body)?;
            let body = String::from_utf8_lossy(&body);
            let mut parts = line.split(' ');
            let method = parts.next().unwrap_or_default();
            let path = parts.next().unwrap_or_default();
            if CHANGING.contains(&method) && path != POINT_IN_TIME {
                lock(&self.changes).push(format!("{method} {path}"));
            }
            let answer = lock(&self.cluster).answer(method, path, &body);
            write(stream, method, &answer)?;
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
