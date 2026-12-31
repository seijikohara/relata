//! One connection to a server.

use std::{
    io,
    pin::Pin,
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    },
    task::{Context, Poll},
};

use redis::{
    AsyncConnectionConfig, Cmd, ProtocolVersion, RedisConnectionInfo, RedisError, Value,
    aio::MultiplexedConnection,
};
use rustls::pki_types::ServerName;
use secrecy::{ExposeSecret, SecretString};
use tokio::{
    io::{AsyncRead, AsyncWrite, ReadBuf},
    task::JoinHandle,
};
use tokio_rustls::TlsConnector;
use tokio_util::sync::CancellationToken;

use super::{
    info::Info,
    reply::{integer, text},
    secrets::hide_values,
};
use crate::{Error, Server, ServerError, connection::Connector, tls};

/// The largest answer in bytes. The values of an answer need several times more memory.
const MAX_ANSWER: usize = 32 * 1024 * 1024;
const MEGABYTE: usize = 1024 * 1024;
/// The name of the connections in the output of `CLIENT LIST`.
const CLIENT_NAME: &str = "yorozu";
/// The user for a password without a name.
const DEFAULT_USER: &str = "default";
/// The codes for a rejected sign-in.
const REJECTED: [&str; 2] = ["WRONGPASS", "NOAUTH"];
/// The code of a server that accepts only connections of its own computer.
const DENIED: &str = "DENIED";
/// A part of the text of a server with too many connections.
const FULL: &str = "max number of clients";
/// The explanation for a connection without a password.
const NO_PASSWORD: &str = "The server needs a password. Add it to the settings.";

/// A connection to one database of a server. The connection ends when it is dropped.
#[derive(Debug)]
pub(super) struct Wire {
    connection: MultiplexedConnection,
    driver: JoinHandle<()>,
    budget: Arc<Budget>,
    /// The number of the connection on the server.
    pub id: Option<i64>,
    /// The name that the server chose at its start.
    pub server: Option<String>,
    /// The answer of `HELLO`, with the name and the version of the server.
    pub greeting: Option<Value>,
}

impl Drop for Wire {
    fn drop(&mut self) {
        // The driver owns the stream, so the end of the driver closes the connection.
        self.driver.abort();
    }
}

impl Wire {
    /// Connects to a server, and signs in. The caller limits the time.
    pub async fn open(
        connector: &Connector,
        server: &Server,
        database: u32,
        password: Option<&SecretString>,
        token: &CancellationToken,
    ) -> Result<Self, Error> {
        let stream = connector.open_stream(server, token).await?;
        let mut wire = match tls::client_config(&server.tls)? {
            None => Self::start(stream).await?,
            Some(config) => {
                let name = ServerName::try_from(server.host.clone())
                    .map_err(|error| Error::Tls(error.to_string()))?;
                let stream = TlsConnector::from(Arc::new(config))
                    .connect(name, stream)
                    .await
                    .map_err(|error| Error::Tls(error.to_string()))?;
                Self::start(stream).await?
            }
        };
        wire.sign_in(connector, &server.user, password).await?;
        wire.prepare(database).await?;
        Ok(wire)
    }

    /// Starts the protocol on an open stream.
    pub(super) async fn start<S>(stream: S) -> Result<Self, Error>
    where
        S: AsyncRead + AsyncWrite + Unpin + Send + 'static,
    {
        let budget = Arc::new(Budget::default());
        let stream = Bounded {
            stream,
            budget: budget.clone(),
        };
        // The crate sends nothing with these settings. Yorozu signs in by itself, because
        // the crate gives no reason if a server does not know `HELLO`.
        let settings = RedisConnectionInfo::default()
            .set_protocol(ProtocolVersion::RESP2)
            .set_skip_set_lib_name();
        // The user cancels an operation that needs too long.
        let config = AsyncConnectionConfig::new().set_response_timeout(None);
        let (connection, driver) =
            MultiplexedConnection::new_with_config(&settings, stream, config)
                .await
                .map_err(|error| lost(&error))?;
        Ok(Self {
            connection,
            driver: tokio::spawn(driver),
            budget,
            id: None,
            server: None,
            greeting: None,
        })
    }

    async fn sign_in(
        &mut self,
        connector: &Connector,
        user: &str,
        password: Option<&SecretString>,
    ) -> Result<(), Error> {
        let secret = password.map(ExposeSecret::expose_secret);
        let needs_sign_in = secret.is_some() || !user.is_empty();
        let mut hello = redis::cmd("HELLO");
        hello.arg(3);
        if needs_sign_in {
            let user = if user.is_empty() { DEFAULT_USER } else { user };
            hello.arg("AUTH").arg(user).arg(secret.unwrap_or_default());
        }
        let is_closed =
            |error: &redis::ServerError| error.code() == DENIED || message(error).contains(FULL);
        let explain = |error: &redis::ServerError| {
            let text = hide_values(&message(error), secret.map(str::as_bytes));
            if is_closed(error) {
                connector.unreachable(text)
            } else if needs_sign_in {
                Error::Authentication(text)
            } else {
                Error::Authentication(NO_PASSWORD.to_owned())
            }
        };
        match self.request(&hello).await? {
            Value::ServerError(error) if REJECTED.contains(&error.code()) || is_closed(&error) => {
                return Err(explain(&error));
            }
            // The server does not know the command or the version of the protocol.
            Value::ServerError(_) => {}
            greeting => {
                self.id = field(&greeting, "id").and_then(integer);
                self.greeting = Some(greeting);
                return Ok(());
            }
        }
        if needs_sign_in {
            let mut auth = redis::cmd("AUTH");
            if !user.is_empty() {
                auth.arg(user);
            }
            auth.arg(secret.unwrap_or_default());
            if let Value::ServerError(error) = self.request(&auth).await? {
                return Err(explain(&error));
            }
        }
        Ok(())
    }

    /// Selects the database, and names the connection.
    async fn prepare(&mut self, database: u32) -> Result<(), Error> {
        let mut commands = vec![
            command(["CLIENT", "SETNAME", CLIENT_NAME]),
            command(["CLIENT", "ID"]),
            command(["INFO", "server"]),
            command(["INFO", "cluster"]),
            command(["INFO", "replication"]),
        ];
        let first = commands.len();
        if database > 0 {
            commands.push(command(["SELECT", &database.to_string()]));
        }
        let answers = self.requests(&commands).await?;
        let is_rejected = |answer: &Value| matches!(answer, Value::ServerError(error) if REJECTED.contains(&error.code()));
        if answers.iter().any(is_rejected) {
            return Err(Error::Authentication(NO_PASSWORD.to_owned()));
        }
        // A server can forbid the first commands. The work does not need them.
        self.id = self.id.or_else(|| answers.get(1).and_then(integer));
        let info = Info::read(answers.iter().take(first).skip(2));
        self.server = info.get("run_id").map(str::to_owned);
        if let Some(Value::ServerError(error)) = answers.get(first) {
            return Err(convert(error));
        }
        if info.is_cluster_replica(self.greeting.as_ref()) {
            // Without the permission, the server explains the problem at the first key.
            self.request(&command(["READONLY"])).await?;
        }
        Ok(())
    }

    /// Returns whether the server did not close the connection yet.
    pub fn is_open(&self) -> bool {
        !self.driver.is_finished()
    }

    /// Sends a command. An error of the server is an error.
    pub async fn send(&self, command: &Cmd) -> Result<Value, Error> {
        match self.request(command).await? {
            Value::ServerError(error) => Err(convert(&error)),
            value => Ok(value),
        }
    }

    /// Sends a command. An error of the server is a value.
    pub async fn request(&self, command: &Cmd) -> Result<Value, Error> {
        self.budget.reset();
        let mut connection = self.connection.clone();
        let result = connection.send_packed_command(command).await;
        result.map_err(|error| self.explain(&error))
    }

    /// Starts a transaction, so the server collects the next commands. If the server rejects
    /// the command, it would perform the next ones immediately.
    pub async fn start_transaction(&self) -> Result<(), Error> {
        match self.send(&command(["MULTI"])).await? {
            Value::Okay => Ok(()),
            _ => Err(Error::NotPossible(
                "The server did not start a transaction, so Yorozu changed nothing.".to_owned(),
            )),
        }
    }

    /// Sends several commands at once, and returns one answer for each of them. An error
    /// of the server is a value.
    pub async fn requests(&self, commands: &[Cmd]) -> Result<Vec<Value>, Error> {
        if commands.is_empty() {
            return Ok(Vec::new());
        }
        self.budget.reset();
        let mut pipeline = redis::pipe();
        for command in commands {
            pipeline.add_command(command.clone());
        }
        let mut connection = self.connection.clone();
        let result = connection
            .send_packed_commands(&pipeline, 0, commands.len())
            .await;
        result.map_err(|error| self.explain(&error))
    }

    fn explain(&self, error: &RedisError) -> Error {
        if !self.budget.is_exceeded() {
            return lost(error);
        }
        Error::NotPossible(format!(
            "The answer of the server is larger than {} MB, so Yorozu closed the connection. \
             Read a part of the value, for example with GETRANGE, LRANGE, or HSCAN. If the \
             command changes data, the server performed the change.",
            MAX_ANSWER / MEGABYTE
        ))
    }
}

/// Counts the bytes of an answer.
#[derive(Debug, Default)]
struct Budget {
    received: AtomicUsize,
    is_exceeded: AtomicBool,
}

impl Budget {
    /// Starts a new answer. The answers of parallel requests share the budget.
    fn reset(&self) {
        self.received.store(0, Ordering::Relaxed);
    }

    fn is_exceeded(&self) -> bool {
        self.is_exceeded.load(Ordering::Acquire)
    }

    /// Adds bytes, and returns whether the answer is still small enough.
    fn allows(&self, count: usize) -> bool {
        let is_small = self.received.fetch_add(count, Ordering::Relaxed) + count <= MAX_ANSWER;
        if !is_small {
            self.is_exceeded.store(true, Ordering::Release);
        }
        is_small
    }
}

/// A stream that ends after too many bytes, because the crate keeps a complete answer in
/// the memory.
struct Bounded<S> {
    stream: S,
    budget: Arc<Budget>,
}

impl<S: AsyncRead + Unpin> AsyncRead for Bounded<S> {
    fn poll_read(
        mut self: Pin<&mut Self>,
        context: &mut Context<'_>,
        buffer: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        if self.budget.is_exceeded() {
            return Poll::Ready(Ok(()));
        }
        let start = buffer.filled().len();
        let result = Pin::new(&mut self.stream).poll_read(context, buffer);
        if !self.budget.allows(buffer.filled().len() - start) {
            // An empty read is the end of the stream.
            buffer.set_filled(start);
        }
        result
    }
}

impl<S: AsyncWrite + Unpin> AsyncWrite for Bounded<S> {
    fn poll_write(
        mut self: Pin<&mut Self>,
        context: &mut Context<'_>,
        bytes: &[u8],
    ) -> Poll<io::Result<usize>> {
        Pin::new(&mut self.stream).poll_write(context, bytes)
    }

    fn poll_flush(mut self: Pin<&mut Self>, context: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.stream).poll_flush(context)
    }

    fn poll_shutdown(mut self: Pin<&mut Self>, context: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.stream).poll_shutdown(context)
    }
}

/// Creates a command from its words.
pub(super) fn command<W: AsRef<[u8]>>(words: impl IntoIterator<Item = W>) -> Cmd {
    let mut command = Cmd::new();
    for word in words {
        command.arg(word.as_ref());
    }
    command
}

/// Returns a named value of a map. RESP2 has a list with names and values in turn.
pub(super) fn field<'a>(value: &'a Value, name: &str) -> Option<&'a Value> {
    let is_name = |value: &Value| text(value).is_some_and(|text| text == name);
    match value {
        Value::Map(pairs) => pairs
            .iter()
            .find_map(|(field, value)| is_name(field).then_some(value)),
        Value::Array(items) => items
            .as_chunks::<2>()
            .0
            .iter()
            .find_map(|pair| is_name(&pair[0]).then_some(&pair[1])),
        _ => None,
    }
}

fn lost(error: &RedisError) -> Error {
    Error::ConnectionLost(format!("{error}."))
}

/// Converts an error of the server.
pub(super) fn convert(error: &redis::ServerError) -> Error {
    let detail = error.details().unwrap_or_default();
    let message = match (error.code(), detail.split_whitespace().nth(1)) {
        // The detail is the number of the slot and the address.
        ("MOVED" | "ASK", Some(address)) => format!(
            "The key belongs to another server of the cluster: {address}. Connect to {address} \
             to use the key."
        ),
        _ => message(error),
    };
    Error::Server(ServerError {
        code: error.code().to_owned(),
        message,
        ..ServerError::default()
    })
}

/// Returns the text of an error without its code. A script can return an error that has
/// only one word.
fn message(error: &redis::ServerError) -> String {
    match error.details() {
        Some(detail) if !detail.is_empty() => detail.to_owned(),
        _ => error.code().to_owned(),
    }
}

#[cfg(test)]
mod tests {
    use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _, duplex};

    use super::*;

    /// Reads an error as the crate does.
    fn error(line: &str) -> redis::ServerError {
        match redis::parse_redis_value(format!("-{line}\r\n").as_bytes()) {
            Ok(Value::ServerError(error)) => error,
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn an_error_has_a_code_and_a_text() {
        let Error::Server(wrong) = convert(&error("WRONGTYPE Operation against a key")) else {
            panic!("the error has another type");
        };
        assert_eq!(wrong.code, "WRONGTYPE");
        assert_eq!(wrong.message, "Operation against a key");
        let moved = convert(&error("MOVED 3999 10.0.0.2:7001")).to_string();
        assert!(moved.contains("Connect to 10.0.0.2:7001"), "{moved}");
        assert_eq!(convert(&error("CUSTOM")).to_string(), "CUSTOM (CUSTOM)");
    }

    #[tokio::test]
    async fn a_large_answer_closes_the_connection() {
        let (client, mut server) = duplex(64 * 1024);
        let wire = Wire::start(client).await.unwrap();
        tokio::spawn(async move {
            let mut request = [0; 64];
            let _ = server.read(&mut request).await;
            let _ = server.write_all(b"$1\r\na\r\n").await;
            let _ = server.read(&mut request).await;
            let size = 2 * MAX_ANSWER;
            let _ = server.write_all(format!("${size}\r\n").as_bytes()).await;
            while server.write_all(&[b'a'; 4096]).await.is_ok() {}
        });
        let get = command(["GET", "a"]);
        let answer = wire.send(&get).await.unwrap();
        assert_eq!(text(&answer).unwrap(), "a");
        let error = wire.send(&get).await.unwrap_err();
        assert!(error.to_string().contains("32 MB"), "{error}");
        // Another request does not wait.
        assert!(wire.send(&get).await.is_err());
        assert!(!wire.is_open());
    }
}
