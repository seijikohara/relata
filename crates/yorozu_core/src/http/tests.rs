use std::{
    io::{Read as _, Write as _},
    net::{TcpListener, TcpStream},
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
    thread,
    time::Duration,
};

use super::*;
use crate::{Control, Password, Profile, Target, Tls, store::Executor};

/// An answer without a body.
const EMPTY: &str = "HTTP/1.1 200 OK\r\nContent-Length: 0\r\n\r\n";

/// A server with an answer for each request. An empty answer closes the connection.
struct Host {
    port: u16,
    connections: Arc<AtomicUsize>,
    requests: std::sync::mpsc::Receiver<String>,
}

impl Host {
    fn start(answers: Vec<Vec<u8>>) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let connections = Arc::new(AtomicUsize::new(0));
        let (sender, requests) = std::sync::mpsc::channel();
        let count = connections.clone();
        thread::spawn(move || {
            let mut answers = answers.into_iter();
            for stream in listener.incoming() {
                count.fetch_add(1, Ordering::SeqCst);
                let mut stream = stream.unwrap();
                while let Some(request) = read(&mut stream) {
                    let _ = sender.send(request);
                    match answers.next() {
                        Some(answer) if !answer.is_empty() => {
                            if stream.write_all(&answer).is_err() {
                                break;
                            }
                        }
                        Some(_) => break,
                        None => return,
                    }
                }
            }
        });
        Self {
            port,
            connections,
            requests,
        }
    }

    fn client(&self, tls: Tls) -> Client {
        let server = Server {
            host: "127.0.0.1".to_owned(),
            port: self.port,
            user: String::new(),
            database: None,
            tls,
            tunnel: None,
        };
        let mut profile = Profile::new(Target::Neo4j(server));
        profile.connect_timeout = Duration::from_secs(2);
        let (connector, _) = Connector::new(profile, Password::none());
        Client::new(connector).unwrap()
    }

    fn connections(&self) -> usize {
        self.connections.load(Ordering::SeqCst)
    }
}

/// Reads a request with its body.
fn read(stream: &mut TcpStream) -> Option<String> {
    let mut bytes = Vec::new();
    let mut byte = [0];
    while !bytes.ends_with(b"\r\n\r\n") {
        if stream.read(&mut byte).ok()? == 0 {
            return None;
        }
        bytes.push(byte[0]);
    }
    let head = String::from_utf8(bytes).unwrap();
    let length = head.lines().find_map(|line| {
        let (name, value) = line.split_once(':')?;
        let is_length = name.eq_ignore_ascii_case("content-length");
        is_length.then(|| value.trim().parse::<usize>().unwrap())
    });
    let mut body = vec![0; length.unwrap_or(0)];
    stream.read_exact(&mut body).ok()?;
    Some(head + &String::from_utf8(body).unwrap())
}

fn run<T>(work: impl Future<Output = Result<T, Error>>) -> Result<T, Error> {
    let executor = Executor::start(CancellationToken::new()).unwrap();
    executor.run(&Control::default(), work)
}

fn post(body: &str) -> Request {
    Request {
        method: Method::POST,
        path: "/query".to_owned(),
        headers: vec![(header::ACCEPT, HeaderValue::from_static("application/json"))],
        authorization: Some(Authorization::basic("neo4j", &"s3cret".into())),
        body: Bytes::from(body.to_owned()),
    }
}

async fn text(client: &Client, body: &str) -> Result<String, Error> {
    let response = client.send(&post(body), &CancellationToken::new()).await?;
    let bytes = response.body.bytes().await?;
    Ok(String::from_utf8(bytes).unwrap())
}

#[test]
fn a_connection_serves_several_requests() {
    let host = Host::start(vec![
        b"HTTP/1.1 200 OK\r\nContent-Length: 3\r\n\r\none".to_vec(),
        b"HTTP/1.1 202 Accepted\r\nTransfer-Encoding: chunked\r\n\r\n2\r\ntw\r\n1\r\no\r\n0\r\n\r\n"
            .to_vec(),
    ]);
    let client = host.client(Tls::Off);
    let answers = run(async { Ok((text(&client, "1").await?, text(&client, "22").await?)) });
    assert_eq!(answers, Ok(("one".to_owned(), "two".to_owned())));
    assert_eq!(host.connections(), 1);
    let request = host.requests.recv().unwrap().to_ascii_lowercase();
    assert!(request.starts_with("post /query http/1.1\r\n"), "{request}");
    let address = format!("host: 127.0.0.1:{}\r\n", host.port);
    assert!(request.contains(&address), "{request}");
    // The text `neo4j:s3cret` in Base64.
    assert!(
        request.contains("authorization: basic bmvvngo6cznjcmv0\r\n"),
        "{request}"
    );
}

#[test]
fn only_an_unusual_port_is_a_part_of_the_host() {
    let verified = Tls::Verified { ca_file: None };
    for (name, port, tls, expected) in [
        ("db.example", 443, verified.clone(), "db.example"),
        ("db.example", 443, Tls::Unverified, "db.example"),
        ("db.example", 80, Tls::Off, "db.example"),
        ("db.example", 443, Tls::Off, "db.example:443"),
        ("db.example", 80, verified.clone(), "db.example:80"),
        ("db.example", 9200, verified, "db.example:9200"),
        ("db.example", 7474, Tls::Off, "db.example:7474"),
        ("::1", 9200, Tls::Off, "[::1]:9200"),
        ("::1", 443, Tls::Unverified, "[::1]"),
    ] {
        let server = Server {
            host: name.to_owned(),
            port,
            user: String::new(),
            database: None,
            tls,
            tunnel: None,
        };
        assert_eq!(host(&server), expected);
    }
}

#[test]
fn a_password_does_not_appear_in_the_debug_text() {
    let text = format!("{:?}", post(""));
    assert!(!text.contains("bmVvNGo6czNjcmV0"), "{text}");
    assert!(!text.contains("s3cret"), "{text}");
}

#[test]
fn the_end_of_the_connection_is_an_error() {
    let half = b"HTTP/1.1 200 OK\r\nContent-Length: 9\r\n\r\nhalf".to_vec();
    let cut = b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n4\r\nhalf\r\n".to_vec();
    // The server closes the connection instead of the next answer.
    for start in [Vec::new(), half, cut] {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let host = Host::start(Vec::new());
        let client = Host {
            port: listener.local_addr().unwrap().port(),
            ..host
        }
        .client(Tls::Off);
        thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            read(&mut stream);
            stream.write_all(&start).unwrap();
        });
        let error = run(text(&client, "")).unwrap_err();
        assert!(matches!(error, Error::ConnectionLost(_)), "{error:?}");
    }
}

#[test]
fn a_closed_connection_gets_a_replacement() {
    let host = Host::start(vec![
        EMPTY.as_bytes().to_vec(),
        Vec::new(),
        EMPTY.as_bytes().to_vec(),
    ]);
    let client = host.client(Tls::Off);
    let result = run(async {
        text(&client, "").await?;
        // The server received the request, so only the caller can repeat it.
        let error = text(&client, "").await.unwrap_err();
        assert!(matches!(error, Error::ConnectionLost(_)), "{error:?}");
        text(&client, "").await
    });
    assert_eq!(result, Ok(String::new()));
    assert_eq!(host.connections(), 2);
}

#[test]
fn a_redirection_is_an_error() {
    let answer =
        "HTTP/1.1 302 Found\r\nLocation: https://other.example/\r\nContent-Length: 0\r\n\r\n";
    let host = Host::start(vec![answer.as_bytes().to_vec()]);
    let error = run(text(&host.client(Tls::Off), "")).unwrap_err();
    assert!(
        error.to_string().contains("https://other.example/"),
        "{error}"
    );
}

#[test]
fn a_large_body_has_a_limit() {
    let size = 3000;
    let mut answer = format!("HTTP/1.1 200 OK\r\nContent-Length: {size}\r\n\r\n").into_bytes();
    answer.extend(vec![b'x'; size]);
    let host = Host::start(vec![answer.clone(), answer]);
    let mut client = host.client(Tls::Off);
    client.max_body = size;
    assert_eq!(run(text(&client, "")).unwrap().len(), size);
    client.max_body = size - 1;
    let error = run(text(&client, "")).unwrap_err();
    assert!(matches!(error, Error::NotPossible(_)), "{error:?}");
}

#[test]
fn an_answer_that_is_not_http_leaves_the_result_open() {
    // The server received the request, so it can have performed it.
    let host = Host::start(vec![b"SSH-2.0-OpenSSH_10.0\r\n".to_vec()]);
    let error = run(text(&host.client(Tls::Off), "")).unwrap_err();
    let Error::ConnectionLost(reason) = error else {
        panic!("{error:?} does not say that the result is open");
    };
    assert!(reason.contains("not HTTP"), "{reason}");
}

#[test]
fn a_connection_that_does_not_start_is_an_error_of_the_address() {
    // The first message of TLS has no answer, because it is not a request.
    let host = Host::start(vec![EMPTY.as_bytes().to_vec()]);
    let error = run(text(&host.client(Tls::Unverified), "")).unwrap_err();
    assert!(matches!(error, Error::Connect { .. }), "{error:?}");

    let port = TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port();
    let host = Host { port, ..host };
    let error = run(text(&host.client(Tls::Off), "")).unwrap_err();
    assert!(matches!(error, Error::Connect { .. }), "{error:?}");
}
