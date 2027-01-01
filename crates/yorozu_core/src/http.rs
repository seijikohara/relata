//! Sends requests with HTTP/1.1 to the server of a profile.
//!
//! 1. Create one [`Client`] for a store.
//! 2. [`Client::send`] sends a [`Request`] and returns the [`Response`] as soon as the
//!    headers arrive. Every status except a redirection is a response.
//! 3. [`Body::chunk`] reads the content in parts, and [`Body::bytes`] reads all of it.
//!
//! The client uses the SSH tunnel and the encryption of the profile. It keeps the open
//! connections for the next requests. A dropped [`Body`] closes its connection, so the
//! server learns that nobody reads the rest.

use std::{
    error::Error as _,
    fmt, io,
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

use base64::{Engine as _, engine::general_purpose::STANDARD as BASE64};
use bytes::Bytes;
use http_body_util::{BodyExt as _, Full};
use hyper::{
    HeaderMap, Method, StatusCode,
    body::Incoming,
    client::conn::http1::{SendRequest, handshake},
    header::{self, HeaderName, HeaderValue},
    rt::{Read, Write},
};
use hyper_util::rt::TokioIo;
use rustls::pki_types::ServerName;
use secrecy::{ExposeSecret as _, SecretString};
use tokio::{select, time::timeout};
use tokio_rustls::TlsConnector;
use tokio_util::sync::CancellationToken;

use crate::{
    Error, Server, Tls,
    connection::{Connector, lock},
    tls,
};

/// The largest body of a response. A larger one could exhaust the memory.
const MAX_BODY: usize = 256 * MEGABYTE;
const MEGABYTE: usize = 1 << 20;
/// The port of HTTP without encryption.
const HTTP_PORT: u16 = 80;
/// The port of HTTP with encryption.
const HTTPS_PORT: u16 = 443;
/// The largest number of connections without a request.
const MAX_IDLE: usize = 4;
/// The time that a connection stays usable without a request. Servers close idle
/// connections, often after 30 seconds, and a request at the same moment gets lost.
const IDLE_TIME: Duration = Duration::from_secs(10);
/// The name of the app for the log of the server.
const USER_AGENT: &str = "Yorozu";
/// The explanation for an answer of another protocol.
const NOT_HTTP: &str = "The answer of the server is not HTTP. Check the port and the encryption.";

/// Sends requests to one server.
#[derive(Debug)]
pub(crate) struct Client {
    connector: Arc<Connector>,
    server: Server,
    /// The value of the header `Host`.
    host: HeaderValue,
    pool: Arc<Pool>,
    max_body: usize,
}

/// A message for the server.
#[derive(Clone, Debug)]
pub(crate) struct Request {
    pub method: Method,
    /// The path and the query, with percent-encoding.
    pub path: String,
    pub headers: Vec<(HeaderName, HeaderValue)>,
    pub authorization: Option<Authorization>,
    pub body: Bytes,
}

/// The value of the header `Authorization`. The debug text does not contain it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Authorization(HeaderValue);

/// The answer of the server.
#[derive(Debug)]
pub(crate) struct Response {
    pub status: StatusCode,
    pub headers: HeaderMap,
    pub body: Body,
}

/// The content of a response.
pub(crate) struct Body {
    incoming: Incoming,
    /// Returns to the pool after the end of the content.
    sender: Option<Sender>,
    pool: Arc<Pool>,
    received: usize,
    limit: usize,
}

type Sender = SendRequest<Full<Bytes>>;

/// The connections without a request, and the time of their last one.
#[derive(Debug, Default)]
struct Pool(Mutex<Vec<(Sender, Instant)>>);

impl Client {
    /// Prepares the requests for the server of the profile.
    pub fn new(connector: Arc<Connector>) -> Result<Self, Error> {
        let server = connector.profile.server().cloned().ok_or(Error::Closed)?;
        let host = HeaderValue::from_str(&host(&server))
            .map_err(|_| connector.unreachable("The name of the host is not valid.".to_owned()))?;
        Ok(Self {
            connector,
            server,
            host,
            pool: Arc::default(),
            max_body: MAX_BODY,
        })
    }

    /// Returns the value of the header `Host`. A signature contains the value.
    pub fn host(&self) -> &HeaderValue {
        &self.host
    }

    /// Sends a request, and waits for the headers of the response.
    ///
    /// [`Error::ConnectionLost`] means that the server can have received the request, so
    /// only the caller can decide whether to send it again. The token stops the start of
    /// a connection, but not a request that the server received.
    pub async fn send(
        &self,
        request: &Request,
        token: &CancellationToken,
    ) -> Result<Response, Error> {
        let mut message = self.message(request)?;
        if let Some(mut sender) = self.pool.take().await {
            match sender.try_send_request(message).await {
                Ok(response) => return self.response(response, sender),
                Err(mut failure) => match failure.take_message() {
                    // The server closed the connection before the request started.
                    Some(unsent) => message = unsent,
                    None => return Err(lost(failure.error())),
                },
            }
        }
        let mut sender = self.connect(token).await?;
        let response = sender.send_request(message).await;
        let response = response.map_err(|error| lost(&error))?;
        self.response(response, sender)
    }

    /// Closes the connections without a request.
    pub fn close(&self) {
        lock(&self.pool.0).clear();
    }

    fn message(&self, request: &Request) -> Result<hyper::Request<Full<Bytes>>, Error> {
        let mut builder = hyper::Request::builder()
            .method(request.method.clone())
            .uri(&request.path)
            .header(header::HOST, self.host.clone())
            .header(header::USER_AGENT, USER_AGENT);
        for (name, value) in &request.headers {
            builder = builder.header(name, value);
        }
        if let Some(Authorization(value)) = &request.authorization {
            builder = builder.header(header::AUTHORIZATION, value);
        }
        builder
            .body(Full::new(request.body.clone()))
            .map_err(|error| Error::NotPossible(format!("The request is not valid: {error}.")))
    }

    fn response(
        &self,
        response: hyper::Response<Incoming>,
        sender: Sender,
    ) -> Result<Response, Error> {
        let (parts, incoming) = response.into_parts();
        if parts.status.is_redirection() {
            let target = parts.headers.get(header::LOCATION);
            let target = target.and_then(|value| value.to_str().ok());
            return Err(Error::NotPossible(format!(
                "The server sent Yorozu to another address: {}. Yorozu does not follow it, \
                 because the other server would receive the password. Check the host, the port, \
                 and the encryption.",
                target.unwrap_or("unknown")
            )));
        }
        Ok(Response {
            status: parts.status,
            headers: parts.headers,
            body: Body {
                incoming,
                sender: Some(sender),
                pool: self.pool.clone(),
                received: 0,
                limit: self.max_body,
            },
        })
    }

    /// Opens a connection within the time limit of the profile.
    async fn connect(&self, token: &CancellationToken) -> Result<Sender, Error> {
        let limit = self.connector.profile.connect_timeout;
        select! {
            biased;
            () = token.cancelled() => Err(Error::Canceled),
            result = timeout(limit, self.open(token)) => result.unwrap_or_else(|_| {
                Err(self.connector.unreachable(format!(
                    "The server did not answer within {} seconds.",
                    limit.as_secs()
                )))
            }),
        }
    }

    async fn open(&self, token: &CancellationToken) -> Result<Sender, Error> {
        let stream = self.connector.open_stream(&self.server, token).await?;
        let Some(config) = tls::client_config(&self.server.tls)? else {
            return self.start(TokioIo::new(stream)).await;
        };
        let name = ServerName::try_from(self.server.host.clone())
            .map_err(|error| Error::Tls(format!("{}: {error}", self.server.host)))?;
        let stream = TlsConnector::from(Arc::new(config))
            .connect(name, stream)
            .await
            .map_err(|error| match tls::is_cause(&error) {
                true => Error::Tls(error.to_string()),
                false => self.connector.unreachable(error.to_string()),
            })?;
        self.start(TokioIo::new(stream)).await
    }

    async fn start(
        &self,
        stream: impl Read + Write + Send + Unpin + 'static,
    ) -> Result<Sender, Error> {
        let (sender, connection) = handshake(stream).await.map_err(|error| lost(&error))?;
        // The task ends after the sender and the body are dropped.
        tokio::spawn(async move {
            if let Err(error) = connection.await {
                log::debug!("A connection with HTTP ended: {error}");
            }
        });
        Ok(sender)
    }
}

/// Writes the host and the port for the header `Host`. The usual port of the protocol has no
/// number, because some services compare the header with the name of the host.
fn host(server: &Server) -> String {
    let name = match server.host.contains(':') {
        true => format!("[{}]", server.host),
        false => server.host.clone(),
    };
    let usual = match server.tls {
        Tls::Off => HTTP_PORT,
        Tls::Unverified | Tls::Verified { .. } => HTTPS_PORT,
    };
    match server.port == usual {
        true => name,
        false => format!("{name}:{}", server.port),
    }
}

impl Authorization {
    /// Creates the value for a user name and a password. The name cannot contain a colon.
    pub fn basic(user: &str, password: &SecretString) -> Self {
        let text = format!("{user}:{}", password.expose_secret());
        let mut value = HeaderValue::from_str(&format!("Basic {}", BASE64.encode(text)))
            .expect("Base64 contains only characters of ASCII");
        value.set_sensitive(true);
        Self(value)
    }

    /// Creates the value for an API key of Elasticsearch. Returns `None` if the key contains
    /// a character that a header cannot contain.
    pub fn api_key(key: &SecretString) -> Option<Self> {
        let text = format!("ApiKey {}", key.expose_secret().trim());
        let mut value = HeaderValue::from_str(&text).ok()?;
        value.set_sensitive(true);
        Some(Self(value))
    }
}

impl Body {
    /// Returns the next part, or `None` at the end.
    pub async fn chunk(&mut self) -> Result<Option<Bytes>, Error> {
        loop {
            let Some(frame) = self.incoming.frame().await else {
                if let Some(sender) = self.sender.take() {
                    self.pool.give_back(sender);
                }
                return Ok(None);
            };
            // Another kind of frame contains headers after the content.
            let Ok(data) = frame.map_err(|error| lost(&error))?.into_data() else {
                continue;
            };
            self.received += data.len();
            if self.received > self.limit {
                return Err(Error::NotPossible(format!(
                    "The answer of the server is larger than {} MB, so Yorozu closed the \
                     connection. Read fewer or smaller values at once. If the command changes \
                     data, check the data before you run it again.",
                    self.limit / MEGABYTE
                )));
            }
            return Ok(Some(data));
        }
    }

    /// Reads everything that follows.
    pub async fn bytes(mut self) -> Result<Vec<u8>, Error> {
        let mut bytes = Vec::new();
        while let Some(chunk) = self.chunk().await? {
            bytes.extend_from_slice(&chunk);
        }
        Ok(bytes)
    }
}

impl fmt::Debug for Body {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("Body")
            .field("received", &self.received)
            .finish_non_exhaustive()
    }
}

impl Pool {
    /// Returns a connection that accepts a request.
    async fn take(&self) -> Option<Sender> {
        loop {
            let (mut sender, used) = lock(&self.0).pop()?;
            if used.elapsed() < IDLE_TIME && sender.ready().await.is_ok() {
                return Some(sender);
            }
        }
    }

    fn give_back(&self, sender: Sender) {
        let mut idle = lock(&self.0);
        idle.retain(|(sender, used)| used.elapsed() < IDLE_TIME && !sender.is_closed());
        if idle.len() < MAX_IDLE && !sender.is_closed() {
            idle.push((sender, Instant::now()));
        }
    }
}

/// Creates the error for a connection that ended too early, or for an answer that nobody
/// can read. The server can have received the request in both cases.
fn lost(error: &hyper::Error) -> Error {
    if error.is_parse() {
        return Error::ConnectionLost(NOT_HTTP.to_owned());
    }
    let mut text = error.to_string();
    // The first error names only the step, and the next one contains the reason.
    if let Some(source) = error.source() {
        let reason = source.downcast_ref::<io::Error>().map(io::Error::to_string);
        text = format!("{text}: {}", reason.unwrap_or_else(|| source.to_string()));
    }
    Error::ConnectionLost(format!("{text}."))
}

#[cfg(test)]
mod tests;
