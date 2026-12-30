//! Sends and receives the messages of the PostgreSQL protocol.

use std::{fmt, io, sync::Arc, time::Duration};

use bytes::BytesMut;
use fallible_iterator::FallibleIterator as _;
use postgres_protocol::{
    authentication::{
        md5_hash,
        sasl::{ChannelBinding, SCRAM_SHA_256, ScramSha256},
    },
    message::{
        backend::{AuthenticationSaslBody, ErrorFields, Message},
        frontend,
    },
};
use rustls::pki_types::ServerName;
use secrecy::{ExposeSecret as _, SecretString};
use tokio::{
    io::{AsyncRead, AsyncReadExt as _, AsyncWrite, AsyncWriteExt as _},
    select,
    time::{Instant, timeout},
};
use tokio_rustls::TlsConnector;
use tokio_util::sync::CancellationToken;

use crate::{Error, Notice, Server, ServerError, connection::Connector, link::CANCEL_TIMEOUT, tls};

/// The size of the buffer for new messages in bytes.
const BUFFER_SIZE: usize = 64 * 1024;
/// The time until the link asks the server again to end a statement.
const CANCEL_INTERVAL: Duration = Duration::from_secs(1);
/// The start of the codes for a rejected sign-in.
const INVALID_AUTHORIZATION: &str = "28";
/// The answer of a server that supports encryption.
const SUPPORTS_TLS: u8 = b'S';
/// The state of a session without a transaction.
const IDLE: u8 = b'I';

/// A connection with or without encryption.
trait Stream: AsyncRead + AsyncWrite + Unpin {}

impl<T: AsyncRead + AsyncWrite + Unpin> Stream for T {}

/// The connection, and the state that the server reports.
pub(super) struct Wire {
    connector: Arc<Connector>,
    stream: Box<dyn Stream>,
    input: BytesMut,
    /// The messages that [`Self::send`] sends.
    pub output: BytesMut,
    pub notices: Vec<Notice>,
    pub version: String,
    status: u8,
    process_id: i32,
    secret_key: i32,
}

impl fmt::Debug for Wire {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        // The buffers can contain the data of the user.
        formatter
            .debug_struct("Wire")
            .field("process_id", &self.process_id)
            .finish_non_exhaustive()
    }
}

/// The request of the user to end a statement.
pub(super) struct Cancellation<'a> {
    token: &'a CancellationToken,
    /// The time of the first request to the server.
    sent: Option<Instant>,
}

impl<'a> Cancellation<'a> {
    pub fn new(token: &'a CancellationToken) -> Self {
        Self { token, sent: None }
    }

    /// Returns whether the server received the request.
    pub fn is_sent(&self) -> bool {
        self.sent.is_some()
    }
}

impl Wire {
    /// Opens a connection, and signs in.
    pub async fn connect(
        connector: &Arc<Connector>,
        server: &Server,
        password: Option<&SecretString>,
        token: &CancellationToken,
    ) -> Result<Self, Error> {
        let mut wire = Self {
            connector: connector.clone(),
            stream: open(connector, server, token).await?,
            input: BytesMut::with_capacity(BUFFER_SIZE),
            output: BytesMut::new(),
            notices: Vec::new(),
            version: String::new(),
            status: IDLE,
            process_id: 0,
            secret_key: 0,
        };
        let mut parameters = vec![
            ("user", server.user.as_str()),
            ("application_name", "Relata"),
            ("client_encoding", "UTF8"),
            // Other styles are ambiguous.
            ("DateStyle", "ISO"),
        ];
        if let Some(database) = &server.database {
            parameters.push(("database", database));
        }
        encoded(frontend::startup_message(parameters, &mut wire.output))?;
        wire.send().await?;
        wire.sign_in(server, password, token)
            .await
            .map_err(|error| match error {
                Error::Server(error) if error.code.starts_with(INVALID_AUTHORIZATION) => {
                    Error::Authentication(error.message)
                }
                error => error,
            })?;
        Ok(wire)
    }

    async fn sign_in(
        &mut self,
        server: &Server,
        password: Option<&SecretString>,
        token: &CancellationToken,
    ) -> Result<(), Error> {
        let password = || {
            password
                .map(|password| password.expose_secret().as_bytes())
                .ok_or_else(|| Error::Authentication("The server needs a password.".to_owned()))
        };
        let mut cancellation = Cancellation::new(token);
        loop {
            match self.next(&mut cancellation).await? {
                Message::AuthenticationOk => {}
                Message::AuthenticationCleartextPassword if !server.tls.identifies_server() => {
                    return Err(Error::PlainPassword);
                }
                Message::AuthenticationCleartextPassword => {
                    encoded(frontend::password_message(password()?, &mut self.output))?;
                    self.send().await?;
                }
                Message::AuthenticationMd5Password(body) => {
                    let hash = md5_hash(server.user.as_bytes(), password()?, body.salt());
                    encoded(frontend::password_message(
                        hash.as_bytes(),
                        &mut self.output,
                    ))?;
                    self.send().await?;
                }
                Message::AuthenticationSasl(body) => {
                    self.scram(&body, password()?, &mut cancellation).await?;
                }
                Message::BackendKeyData(body) => {
                    self.process_id = body.process_id();
                    self.secret_key = body.secret_key();
                }
                Message::ReadyForQuery(_) => return Ok(()),
                _ => {
                    return Err(Error::Authentication(
                        "Relata does not support the sign-in method of the server.".to_owned(),
                    ));
                }
            }
        }
    }

    /// Proves the knowledge of the password without sending it.
    async fn scram(
        &mut self,
        body: &AuthenticationSaslBody,
        password: &[u8],
        cancellation: &mut Cancellation<'_>,
    ) -> Result<(), Error> {
        let failed = |error: io::Error| Error::Authentication(error.to_string());
        let is_supported = body
            .mechanisms()
            .any(|name| Ok(name == SCRAM_SHA_256))
            .map_err(failed)?;
        if !is_supported {
            return Err(unexpected());
        }
        let mut scram = ScramSha256::new(password, ChannelBinding::unsupported());
        encoded(frontend::sasl_initial_response(
            SCRAM_SHA_256,
            scram.message(),
            &mut self.output,
        ))?;
        self.send().await?;
        let Message::AuthenticationSaslContinue(body) = self.next(cancellation).await? else {
            return Err(unexpected());
        };
        scram.update(body.data()).map_err(failed)?;
        encoded(frontend::sasl_response(scram.message(), &mut self.output))?;
        self.send().await?;
        let Message::AuthenticationSaslFinal(body) = self.next(cancellation).await? else {
            return Err(unexpected());
        };
        scram.finish(body.data()).map_err(failed)
    }

    /// Sends the messages in [`Self::output`].
    pub async fn send(&mut self) -> Result<(), Error> {
        let result = async {
            self.stream.write_all(&self.output).await?;
            self.stream.flush().await
        };
        let result = result.await;
        self.output.clear();
        result.map_err(|error| lost(&error))
    }

    /// Returns the next message for a statement. An error message becomes an
    /// error. The server then waits for the message Sync.
    pub async fn next(&mut self, cancellation: &mut Cancellation<'_>) -> Result<Message, Error> {
        loop {
            match Message::parse(&mut self.input).map_err(|error| lost(&error))? {
                Some(Message::NoticeResponse(body)) => {
                    let (notice, is_warning) = explain(body.fields())?;
                    self.notices.push(Notice {
                        is_warning,
                        text: notice.to_string(),
                    });
                }
                Some(Message::ParameterStatus(body)) => {
                    if body.name().is_ok_and(|name| name == "server_version") {
                        self.version = body.value().unwrap_or_default().to_owned();
                    }
                }
                Some(Message::NotificationResponse(_)) => {}
                Some(Message::ErrorResponse(body)) => {
                    let (error, is_fatal) = explain(body.fields())?;
                    return Err(if is_fatal && self.process_id != 0 {
                        Error::ConnectionLost(error.message)
                    } else {
                        Error::Server(error)
                    });
                }
                Some(message) => {
                    if let Message::ReadyForQuery(body) = &message {
                        self.status = body.status();
                    }
                    return Ok(message);
                }
                None => self.receive(cancellation).await?,
            }
        }
    }

    /// Reads bytes from the server, or passes the cancellation on.
    async fn receive(&mut self, cancellation: &mut Cancellation<'_>) -> Result<(), Error> {
        self.input.reserve(BUFFER_SIZE / 4);
        let read = self.stream.read_buf(&mut self.input);
        let count = if let Some(sent) = cancellation.sent {
            match timeout(CANCEL_INTERVAL, read).await {
                Ok(count) => count,
                // The request has no effect if it arrives before the statement.
                Err(_) if sent.elapsed() < CANCEL_TIMEOUT => return self.cancel().await,
                Err(_) => {
                    return Err(Error::CancelFailed(
                        "The server did not end the statement in time.".to_owned(),
                    ));
                }
            }
        } else {
            select! {
                biased;
                () = cancellation.token.cancelled() => {
                    cancellation.sent = Some(Instant::now());
                    return self.cancel().await;
                }
                count = read => count,
            }
        };
        match count {
            Ok(0) => Err(Error::ConnectionLost(
                "The server closed the connection.".to_owned(),
            )),
            Ok(_) => Ok(()),
            Err(error) => Err(lost(&error)),
        }
    }

    /// Asks the server to end the current statement, and waits until the server
    /// passed the request on. The next statement is then safe.
    async fn cancel(&mut self) -> Result<(), Error> {
        let work = async {
            let Some(server) = self.connector.profile.server() else {
                return Ok(());
            };
            let token = CancellationToken::new();
            let mut stream = open(&self.connector, server, &token).await?;
            let mut request = BytesMut::new();
            frontend::cancel_request(self.process_id, self.secret_key, &mut request);
            stream
                .write_all(&request)
                .await
                .map_err(|error| lost(&error))?;
            stream.flush().await.map_err(|error| lost(&error))?;
            // The server closes the connection without an answer. TLS reports
            // this end as an error.
            let _ = stream.read_to_end(&mut Vec::new()).await;
            Ok(())
        };
        match timeout(CANCEL_TIMEOUT, work).await {
            Ok(result) => result.map_err(|error: Error| Error::CancelFailed(error.to_string())),
            Err(_) => Err(Error::CancelFailed(
                "The server did not answer in time.".to_owned(),
            )),
        }
    }

    /// Skips messages until the server is ready `count` times. Returns the
    /// first error.
    pub async fn until_ready(
        &mut self,
        mut count: usize,
        cancellation: &mut Cancellation<'_>,
    ) -> Result<(), Error> {
        let mut result = Ok(());
        while count > 0 {
            match self.next(cancellation).await {
                Ok(Message::ReadyForQuery(_)) => count -= 1,
                Ok(_) => {}
                Err(error) if error.is_connection_lost() => return Err(error),
                Err(error) => result = result.and(Err(error)),
            }
        }
        result
    }

    /// Returns whether a transaction is open. A failed transaction is open too.
    pub fn is_in_transaction(&self) -> bool {
        self.status != IDLE
    }
}

/// Opens a connection without a sign-in.
async fn open(
    connector: &Connector,
    server: &Server,
    token: &CancellationToken,
) -> Result<Box<dyn Stream>, Error> {
    let mut stream = connector.open_stream(server, token).await?;
    let Some(config) = tls::client_config(&server.tls)? else {
        return Ok(Box::new(stream));
    };
    let mut request = BytesMut::new();
    frontend::ssl_request(&mut request);
    stream
        .write_all(&request)
        .await
        .map_err(|error| lost(&error))?;
    if stream.read_u8().await.map_err(|error| lost(&error))? != SUPPORTS_TLS {
        return Err(Error::Tls("The server does not support TLS.".to_owned()));
    }
    let name =
        ServerName::try_from(server.host.clone()).map_err(|error| Error::Tls(error.to_string()))?;
    let stream = TlsConnector::from(Arc::new(config))
        .connect(name, stream)
        .await
        .map_err(|error| Error::Tls(error.to_string()))?;
    Ok(Box::new(stream))
}

/// Reads the fields of an error or of a notice. Returns whether the server
/// closes the connection, or whether the notice is a warning.
fn explain(mut fields: ErrorFields<'_>) -> Result<(ServerError, bool), Error> {
    let mut error = ServerError::default();
    let mut detail = Vec::new();
    let mut is_serious = false;
    while let Some(field) = fields.next().map_err(|error| lost(&error))? {
        let text = String::from_utf8_lossy(field.value_bytes()).into_owned();
        match field.type_() {
            // The severity in English.
            b'V' => is_serious = matches!(text.as_str(), "FATAL" | "PANIC" | "WARNING"),
            b'C' => error.code = text,
            b'M' => error.message = text,
            b'D' | b'H' => detail.push(text),
            // The first character has the number 1.
            b'P' => error.position = text.parse().ok().and_then(|n: usize| n.checked_sub(1)),
            _ => {}
        }
    }
    error.detail = (!detail.is_empty()).then(|| detail.join("\n"));
    Ok((error, is_serious))
}

pub(super) fn lost(error: &io::Error) -> Error {
    Error::ConnectionLost(error.to_string())
}

pub(super) fn unexpected() -> Error {
    Error::ConnectionLost("The server sent an unexpected message.".to_owned())
}

/// Converts the error for a message that cannot contain a text.
pub(super) fn encoded(result: io::Result<()>) -> Result<(), Error> {
    result.map_err(|_| {
        Error::NotPossible(
            "The statement contains the character NUL, or it is too long.".to_owned(),
        )
    })
}
