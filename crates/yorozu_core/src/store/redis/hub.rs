//! The connections to a server.

use std::{
    collections::HashMap,
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

use tokio_util::sync::CancellationToken;

use super::wire::Wire;
use crate::{Control, Error, Target, connection::lock, store::Context};

/// The time that a connection stays open without a request. The next request closes the
/// older connections.
const IDLE_TIME: Duration = Duration::from_secs(60);

/// Opens the connections, and keeps them for the next request.
///
/// All requests for reading share one connection for each database. A command of the user
/// and a transaction use a connection alone, because they can block it.
#[derive(Debug)]
pub(super) struct Hub {
    context: Context,
    shared: Mutex<HashMap<u32, Kept<Arc<Wire>>>>,
    /// At most one free connection for the commands of the user for each database.
    free: Mutex<HashMap<u32, Kept<Wire>>>,
}

/// A connection, and the time of its last request.
#[derive(Debug)]
struct Kept<W> {
    wire: W,
    used: Instant,
}

impl<W> Kept<W> {
    fn new(wire: W) -> Self {
        Self {
            wire,
            used: Instant::now(),
        }
    }

    fn is_recent(&self) -> bool {
        self.used.elapsed() < IDLE_TIME
    }
}

impl Hub {
    pub fn new(context: Context) -> Self {
        Self {
            context,
            shared: Mutex::default(),
            free: Mutex::default(),
        }
    }

    /// Runs work in the thread of the caller. The token also stops the password command
    /// and the start of the SSH tunnel, because they block the thread.
    pub fn run<T>(
        &self,
        control: &Control,
        work: impl AsyncFnOnce(&CancellationToken) -> Result<T, Error>,
    ) -> Result<T, Error> {
        let token = self.context.connector.shutdown.child_token();
        self.context.executor.run(control, async {
            let watch = tokio::spawn({
                let (control, token) = (control.clone(), token.clone());
                async move {
                    control.canceled().await;
                    token.cancel();
                }
            });
            let result = work(&token).await;
            watch.abort();
            result
        })
    }

    /// Runs work after a cancellation. Returns whether the work ended in time.
    pub fn finish(&self, limit: Duration, work: impl Future<Output = ()>) -> bool {
        self.context.executor.finish(limit, work)
    }

    /// Opens a connection that nobody shares.
    pub async fn open(&self, database: u32, token: &CancellationToken) -> Result<Wire, Error> {
        let connector = &self.context.connector;
        let Target::Redis(server) = &connector.profile.target else {
            return Err(Error::Closed);
        };
        connector
            .sign_in_with(token, async |password| {
                Wire::open(connector, server, database, password, token).await
            })
            .await
    }

    /// Returns the shared connection for reading.
    pub async fn shared(
        &self,
        database: u32,
        token: &CancellationToken,
    ) -> Result<Arc<Wire>, Error> {
        lock(&self.free).retain(|_, item| item.is_recent());
        {
            let mut shared = lock(&self.shared);
            shared.retain(|number, item| {
                (*number == database || item.is_recent()) && item.wire.is_open()
            });
            if let Some(item) = shared.get_mut(&database) {
                item.used = Instant::now();
                return Ok(item.wire.clone());
            }
        }
        let wire = Arc::new(self.open(database, token).await?);
        lock(&self.shared).insert(database, Kept::new(wire.clone()));
        Ok(wire)
    }

    /// Reads with the shared connection. If the server closed the connection, the work
    /// starts one more time with a new connection.
    pub async fn read<T>(
        &self,
        database: u32,
        token: &CancellationToken,
        work: impl AsyncFn(&Wire) -> Result<T, Error>,
    ) -> Result<T, Error> {
        let wire = self.shared(database, token).await?;
        match work(&wire).await {
            Err(Error::ConnectionLost(_)) => {
                self.forget(database, &wire);
                let wire = self.shared(database, token).await?;
                work(&wire).await
            }
            result => result,
        }
    }

    fn forget(&self, database: u32, wire: &Arc<Wire>) {
        let mut shared = lock(&self.shared);
        if shared
            .get(&database)
            .is_some_and(|item| Arc::ptr_eq(&item.wire, wire))
        {
            shared.remove(&database);
        }
    }

    /// Returns a connection for a command of the user.
    pub async fn lease(&self, database: u32, token: &CancellationToken) -> Result<Wire, Error> {
        let free = lock(&self.free).remove(&database);
        match free {
            Some(item) if item.wire.is_open() => Ok(item.wire),
            _ => self.open(database, token).await,
        }
    }

    /// Keeps a connection for the next command of the user. No answer can be on its way.
    pub fn give_back(&self, database: u32, wire: Wire) {
        lock(&self.free).insert(database, Kept::new(wire));
    }

    /// Closes all connections.
    pub fn close(&self) {
        lock(&self.shared).clear();
        lock(&self.free).clear();
    }
}
