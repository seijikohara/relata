//! A database that the user connected to.

use std::{
    sync::{
        Arc, Mutex, MutexGuard, PoisonError,
        atomic::{AtomicBool, Ordering},
        mpsc::{self, Receiver, RecvTimeoutError},
    },
    time::Duration,
};

use secrecy::SecretString;
use socket2::{SockRef, TcpKeepalive};
use tokio::{net::TcpStream, select, time::timeout};
use tokio_util::sync::CancellationToken;

use crate::{
    Control, DatabaseKind, Engine, Error, Password, Profile, Server, Session, Target,
    link::Link,
    password::{Credentials, Supplied},
    tunnel::{Forward, RunningTunnel},
};

/// The idle time before the system checks whether the server still exists.
pub(crate) const KEEPALIVE_TIME: Duration = Duration::from_secs(30);
const KEEPALIVE_INTERVAL: Duration = Duration::from_secs(10);
const KEEPALIVE_RETRIES: u32 = 3;
/// The time that [`Connection::close`] waits for the sessions. It covers the
/// cancellation of a running statement.
const CLOSE_LIMIT: Duration = Duration::from_secs(15);
/// The time that `ssh` can take to explain why it closed a connection.
const TUNNEL_MESSAGE_TIME: Duration = Duration::from_millis(100);

/// A description of the server.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ServerInfo {
    /// The name of the product, such as `MariaDB`.
    pub product: String,
    /// The version as the server writes it.
    pub version: String,
    /// The database that the session uses.
    pub database: Option<String>,
}

/// A database with SQL that the user connected to.
///
/// The connection owns a main [`Session`] for the structure and the tables.
/// [`Self::open_session`] opens more sessions, for example one for each SQL
/// editor. Every session has its own transaction and its own thread.
///
/// The connection ends all sessions and the SSH tunnel when it is dropped.
#[derive(Debug)]
pub struct Connection {
    connector: Arc<Connector>,
    engine: Engine,
    main: Session,
    /// Closes after all sessions ended. No session sends a message.
    ended: Mutex<Receiver<()>>,
}

impl Connection {
    /// Connects to a database. The function blocks until the sign-in ends.
    ///
    /// # Errors
    ///
    /// Returns an error if the password command, the SSH tunnel, the sign-in,
    /// or the startup SQL fails, or if the profile describes a database without
    /// SQL.
    pub fn open(profile: Profile, password: Password, control: &Control) -> Result<Self, Error> {
        crate::tls::prepare();
        let engine = match profile.kind() {
            DatabaseKind::Sql(engine) => engine,
            DatabaseKind::Store(kind) => {
                let text = format!("{} has no connection with SQL.", kind.name());
                return Err(Error::NotPossible(text));
            }
        };
        let (connector, ended) = Connector::new(profile, password);
        let main = Session::open(&connector, control)?;
        Ok(Self {
            connector,
            engine,
            main,
            ended: Mutex::new(ended),
        })
    }

    /// Returns the settings.
    pub fn profile(&self) -> &Profile {
        &self.connector.profile
    }

    /// Returns the kind of the database.
    pub fn engine(&self) -> Engine {
        self.engine
    }

    /// Describes the server.
    pub fn info(&self) -> &ServerInfo {
        self.main.info()
    }

    /// Returns the session for the structure and the tables.
    pub fn main(&self) -> &Session {
        &self.main
    }

    /// Opens another session. The function blocks until the sign-in ends.
    ///
    /// # Errors
    ///
    /// Returns the same errors as [`Self::open`].
    pub fn open_session(&self, control: &Control) -> Result<Session, Error> {
        Session::open(&self.connector, control)
    }

    /// Returns whether the sessions accept changes.
    pub fn allows_changes(&self) -> bool {
        self.connector.allows_changes()
    }

    /// Allows changes in a protected connection, or protects it again. The
    /// setting applies to the next statement of every session.
    pub fn set_allows_changes(&self, allows_changes: bool) {
        self.connector.set_allows_changes(allows_changes);
    }

    /// Ends all sessions and the SSH tunnel, and waits until they ended.
    /// Running statements end on the server too.
    ///
    /// Returns whether everything ended in time. The rest ends in the
    /// background otherwise. Call this function before the app ends.
    pub fn close(&self) -> bool {
        self.connector.shut_down();
        let result = lock(&self.ended).recv_timeout(CLOSE_LIMIT);
        // A cancellation needs the tunnel, so the tunnel ends last.
        self.connector.end_tunnel();
        result == Err(RecvTimeoutError::Disconnected)
    }
}

impl Drop for Connection {
    fn drop(&mut self) {
        self.connector.shut_down();
    }
}

/// Everything that a session needs to sign in.
#[derive(Debug)]
pub(crate) struct Connector {
    pub profile: Profile,
    credentials: Mutex<Credentials>,
    tunnel: Mutex<Option<RunningTunnel>>,
    /// Ends all sessions, and cancels all statements.
    pub shutdown: CancellationToken,
    allows_changes: AtomicBool,
    info: Mutex<Option<ServerInfo>>,
    /// Every session owns a clone. See [`Connection::close`].
    alive: Mutex<Option<mpsc::Sender<()>>>,
}

impl Connector {
    /// Prepares the sign-ins. The receiver closes after all sessions ended.
    pub fn new(profile: Profile, password: Password) -> (Arc<Self>, Receiver<()>) {
        let (alive, ended) = mpsc::channel();
        let connector = Arc::new(Self {
            allows_changes: AtomicBool::new(!profile.is_protected),
            credentials: Mutex::new(Credentials::new(password)),
            tunnel: Mutex::default(),
            shutdown: CancellationToken::new(),
            info: Mutex::default(),
            alive: Mutex::new(Some(alive)),
            profile,
        });
        (connector, ended)
    }

    pub fn allows_changes(&self) -> bool {
        self.allows_changes.load(Ordering::Acquire)
    }

    pub fn set_allows_changes(&self, allows_changes: bool) {
        self.allows_changes.store(allows_changes, Ordering::Release);
    }

    pub fn end_tunnel(&self) {
        drop(lock(&self.tunnel).take());
    }

    /// Describes the server of the last sign-in.
    pub fn info(&self) -> Option<ServerInfo> {
        lock(&self.info).clone()
    }

    /// Returns the value that a session keeps until its end.
    pub fn alive(&self) -> Result<mpsc::Sender<()>, Error> {
        lock(&self.alive).clone().ok_or(Error::Closed)
    }

    fn shut_down(&self) {
        self.shutdown.cancel();
        *lock(&self.alive) = None;
    }

    /// Signs in, and runs the startup SQL.
    pub async fn link<L: Link>(self: &Arc<Self>, token: &CancellationToken) -> Result<L, Error> {
        let mut link: L = self.sign_in(token).await?;
        *lock(&self.info) = Some(link.info());
        for text in &self.profile.startup {
            let work = crate::link::Work {
                is_read_only: !self.allows_changes(),
                ..crate::link::Work::read(text)
            };
            let mut answer = crate::link::Answer::default();
            let sink = &mut crate::link::Sink::Collect(&mut answer);
            match link.run(&work, sink, token).await {
                Ok(()) => {}
                Err(Error::Canceled) => return Err(Error::Canceled),
                Err(error) => {
                    let error = error.without_secrets(L::ENGINE.dialect(), text);
                    return Err(Error::Startup(Box::new(error)));
                }
            }
        }
        Ok(link)
    }

    /// Signs in to a database with SQL.
    pub async fn sign_in<L: Link>(self: &Arc<Self>, token: &CancellationToken) -> Result<L, Error> {
        self.sign_in_with(token, async |password| {
            L::connect(self, password, token).await
        })
        .await
    }

    /// Signs in with a function that receives the password. A password command runs
    /// again if the server rejects its last output, because a token is valid only for a
    /// short time.
    pub async fn sign_in_with<T>(
        &self,
        token: &CancellationToken,
        connect: impl AsyncFn(Option<&SecretString>) -> Result<T, Error>,
    ) -> Result<T, Error> {
        loop {
            let Supplied { password, is_old } = lock(&self.credentials).get(token)?;
            // The tunnel has its own time limit.
            if let Some(server) = self.profile.server() {
                self.address(server, token)?;
            }
            let limit = self.profile.connect_timeout;
            let sign_in = connect(password.as_ref());
            let result = select! {
                biased;
                () = token.cancelled() => Err(Error::Canceled),
                result = timeout(limit, sign_in) => result.unwrap_or_else(|_| {
                    Err(self.unreachable(format!(
                        "The server did not answer within {} seconds.",
                        limit.as_secs()
                    )))
                }),
            };
            match result {
                Err(Error::Authentication(_)) if is_old => lock(&self.credentials).renew(),
                Err(error) => return Err(self.explain(error).await),
                Ok(link) => return Ok(link),
            }
        }
    }

    /// Returns the host and the port for TCP. Starts the SSH tunnel if it does
    /// not run. The address of a tunnel for MongoDB is a SOCKS5 proxy.
    pub fn address(
        &self,
        server: &Server,
        token: &CancellationToken,
    ) -> Result<(String, u16), Error> {
        let Some(tunnel) = &server.tunnel else {
            return Ok((server.host.clone(), server.port));
        };
        let mut running = lock(&self.tunnel);
        if !running.as_mut().is_some_and(RunningTunnel::is_alive) {
            *running = None;
            if self.shutdown.is_cancelled() {
                return Err(Error::Closed);
            }
            let forward = match self.profile.target {
                Target::MongoDb(_) => Forward::Any,
                _ => Forward::Server(server),
            };
            *running = Some(RunningTunnel::start(
                tunnel,
                forward,
                self.profile.connect_timeout,
                token,
            )?);
        }
        let port = running.as_ref().map_or(server.port, RunningTunnel::port);
        Ok(("127.0.0.1".to_owned(), port))
    }

    /// Opens a TCP connection to the server.
    pub async fn open_stream(
        &self,
        server: &Server,
        token: &CancellationToken,
    ) -> Result<TcpStream, Error> {
        let (host, port) = self.address(server, token)?;
        let failed = |error: std::io::Error| self.unreachable(error.to_string());
        let stream = TcpStream::connect((host.as_str(), port))
            .await
            .map_err(failed)?;
        stream.set_nodelay(true).map_err(failed)?;
        let keepalive = TcpKeepalive::new()
            .with_time(KEEPALIVE_TIME)
            .with_interval(KEEPALIVE_INTERVAL)
            .with_retries(KEEPALIVE_RETRIES);
        SockRef::from(&stream)
            .set_tcp_keepalive(&keepalive)
            .map_err(failed)?;
        Ok(stream)
    }

    /// Creates the error for a server that does not answer.
    pub fn unreachable(&self, reason: String) -> Error {
        let address = match (&self.profile.target, self.profile.server()) {
            (Target::Sqlite(file), _) => file.display().to_string(),
            // The DNS supplies the ports.
            (Target::MongoDb(cluster), Some(server)) if cluster.is_seed_list => server.host.clone(),
            (_, Some(server)) => format!("{}:{}", server.host, server.port),
            (_, None) => String::new(),
        };
        Error::Connect { address, reason }
    }

    /// Adds the reason of `ssh` if the tunnel closed the connection.
    async fn explain(&self, error: Error) -> Error {
        let (Error::ConnectionLost(reason) | Error::Connect { reason, .. }) = error else {
            return error;
        };
        let has_tunnel = lock(&self.tunnel).is_some();
        if !has_tunnel {
            return self.unreachable(reason);
        }
        tokio::time::sleep(TUNNEL_MESSAGE_TIME).await;
        let tunnel = lock(&self.tunnel);
        let messages = tunnel
            .as_ref()
            .map_or_else(String::new, |tunnel| tunnel.explain(""));
        self.unreachable(match messages.as_str() {
            "" => reason,
            messages => format!("{reason}\n{messages}"),
        })
    }
}

/// Locks a value. A panic of another thread does not make the value invalid.
pub(crate) fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}
