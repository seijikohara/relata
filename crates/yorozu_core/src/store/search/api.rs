//! Runs the work of the user, and ends it after a cancellation.

use std::{
    cell::Cell,
    future::pending,
    process,
    sync::{
        Mutex, OnceLock, PoisonError, RwLock,
        atomic::{AtomicU64, Ordering},
    },
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use tokio::{select, time::sleep};
use tokio_util::sync::CancellationToken;

use super::{product::Release, work::Work};
use crate::{
    Access, Control, Error, ServerInfo,
    http::{Authorization, Client},
    link::CANCEL_TIMEOUT,
    store::Context,
};

/// The time between two attempts to end an operation. The server can start its work shortly
/// after the first attempt.
const STOP_INTERVAL: Duration = Duration::from_millis(100);

/// The explanation for a statement whose connection ended first.
const NO_ANSWER: &str = "The connection ended before the answer of the server.";

/// The access to one server.
#[derive(Debug)]
pub(super) struct Api {
    pub context: Context,
    pub client: Client,
    pub authorization: Mutex<Option<Authorization>>,
    /// Missing until the first sign-in.
    pub release: OnceLock<Release>,
    /// The start of the names for the operations. No other app uses it.
    tag: String,
    count: AtomicU64,
    /// Every operation holds a lock for reading. The end of the store waits for the
    /// cancellation of the operations.
    running: RwLock<()>,
}

impl Api {
    /// Signs in, and describes the server.
    pub fn open(context: Context, control: &Control) -> Result<(Self, ServerInfo), Error> {
        let time = SystemTime::now().duration_since(UNIX_EPOCH);
        let time = time.unwrap_or_default().as_nanos();
        let api = Self {
            client: Client::new(context.connector.clone())?,
            context,
            authorization: Mutex::default(),
            release: OnceLock::new(),
            tag: format!("yorozu-{:x}-{time:x}", process::id()),
            count: AtomicU64::default(),
            running: RwLock::default(),
        };
        let info = api.run(control, Access::Read, async |work| work.sign_in().await)?;
        Ok((api, info))
    }

    /// Returns the product. Before the sign-in, the version is unknown.
    pub fn release(&self) -> Result<Release, Error> {
        self.release.get().copied().ok_or(Error::Closed)
    }

    /// Runs work in the thread of the caller. After a cancellation, the server ends the
    /// requests of the work.
    ///
    /// Work that only reads stops at once, except for a statement with SQL or PPL, which
    /// ends with its answer. Work that changes something continues until the
    /// end of its last request, so its result tells what the server changed. The work
    /// cannot start another request.
    pub fn run<T>(
        &self,
        control: &Control,
        access: Access,
        work: impl AsyncFnOnce(&Work<'_>) -> Result<T, Error>,
    ) -> Result<T, Error> {
        let _running = self.running.read().unwrap_or_else(PoisonError::into_inner);
        let token = self.context.connector.shutdown.child_token();
        let count = self.count.fetch_add(1, Ordering::Relaxed);
        let handle = Work {
            api: self,
            // The sign at the end separates the numbers 1 and 12.
            tag: format!("{}-{count}.", self.tag),
            token: token.clone(),
            is_waiting: Cell::default(),
            is_statement: Cell::default(),
        };
        let is_running = Cell::new(false);
        let mut running = Box::pin(async {
            is_running.set(true);
            let result = work(&handle).await;
            is_running.set(false);
            result
        });
        let result = self.context.executor.run(control, async {
            // The token also stops the password command and the start of the SSH tunnel,
            // because they block the thread.
            let watch = tokio::spawn({
                let (control, token) = (control.clone(), token.clone());
                async move {
                    control.canceled().await;
                    token.cancel();
                }
            });
            let result = (&mut running).await;
            watch.abort();
            result
        });
        let Err(reason @ (Error::Canceled | Error::Closed)) = result else {
            return result;
        };
        token.cancel();
        // The store can be closed before the work starts, and the work can end with this
        // reason by itself.
        if !is_running.get() {
            return Err(reason);
        }
        if access == Access::Write {
            return self.finish_change(&handle.tag, running);
        }
        if handle.is_waiting.get() && handle.is_statement.get() {
            self.finish_statement(&handle, running)?;
            return Err(reason);
        }
        // The server ends a search as soon as its connection closes.
        drop(running);
        // Before the sign-in, only the short question for the version runs.
        if handle.is_waiting.get() && self.release.get().is_some() {
            self.confirm_end(&handle.tag)?;
        }
        Err(reason)
    }

    /// Runs the last part of a change in the thread of the caller. A cancellation does not stop
    /// the work, but gives it a limit. The end of the store stops the work at once.
    pub fn conclude(&self, control: &Control, limit: Duration, work: impl AsyncFnOnce(&Work<'_>)) {
        let _running = self.running.read().unwrap_or_else(PoisonError::into_inner);
        let token = self.context.connector.shutdown.child_token();
        let handle = Work {
            token: token.clone(),
            ..self.background()
        };
        let result = self.context.executor.run(&Control::default(), async {
            // The token also stops the password command, because the command blocks the thread.
            let watch = tokio::spawn({
                let (control, token) = (control.clone(), token.clone());
                async move {
                    control.canceled().await;
                    sleep(limit).await;
                    token.cancel();
                }
            });
            let result = select! {
                biased;
                () = token.cancelled() => Err(Error::Canceled),
                () = work(&handle) => Ok(()),
            };
            watch.abort();
            result
        });
        if let Err(error) = result {
            log::debug!("The last part of a change did not end: {error}");
        }
    }

    /// Waits for the last request of a change. The server ends a long one, such as
    /// `_update_by_query`.
    fn finish_change<T>(
        &self,
        tag: &str,
        running: impl Future<Output = Result<T, Error>>,
    ) -> Result<T, Error> {
        let work = self.background();
        let mut failure = None;
        let mut end = None;
        self.context.executor.finish(CANCEL_TIMEOUT, async {
            let stop = async {
                while failure.is_none() {
                    sleep(STOP_INTERVAL).await;
                    failure = work.terminate(tag).await.err();
                }
                // The request can still end by itself.
                pending::<()>().await;
            };
            select! {
                biased;
                result = running => end = Some(result),
                () = stop => {}
            }
        });
        end.unwrap_or_else(|| Err(cancel_failed(failure)))
    }

    /// Waits for the answer to a statement with SQL or PPL. The server continues a statement
    /// after the end of its connection, and the list of the server shows nothing before the
    /// first search of the statement. Only the answer proves the end of the statement. The last
    /// search of the statement can continue after the answer.
    fn finish_statement<T>(
        &self,
        statement: &Work<'_>,
        running: impl Future<Output = Result<T, Error>>,
    ) -> Result<(), Error> {
        let work = self.background();
        let mut result = Err(None);
        self.context.executor.finish(CANCEL_TIMEOUT, async {
            let stop = async {
                loop {
                    sleep(STOP_INTERVAL).await;
                    if let Err(error) = work.terminate(&statement.tag).await {
                        break error;
                    }
                }
            };
            result = select! {
                biased;
                _ = running => match statement.is_waiting.get() {
                    true => Err(Some(Error::ConnectionLost(NO_ANSWER.to_owned()))),
                    false => Ok(()),
                },
                error = stop => Err(Some(error)),
            };
        });
        result.map_err(cancel_failed)?;
        self.confirm_end(&statement.tag)
    }

    /// Waits until the server has no request of an operation.
    fn confirm_end(&self, tag: &str) -> Result<(), Error> {
        let work = self.background();
        let mut result = Err(None);
        self.context.executor.finish(CANCEL_TIMEOUT, async {
            result = loop {
                sleep(STOP_INTERVAL).await;
                match work.terminate(tag).await {
                    Ok(0) => break Ok(()),
                    Ok(_) => {}
                    Err(error) => break Err(Some(error)),
                }
            };
        });
        result.map_err(cancel_failed)
    }

    /// Creates a handle that a cancellation does not stop.
    fn background(&self) -> Work<'_> {
        Work {
            api: self,
            tag: format!("{}-end.", self.tag),
            token: CancellationToken::new(),
            is_waiting: Cell::default(),
            is_statement: Cell::default(),
        }
    }

    /// Waits for the end of the operations, and closes the connections.
    pub fn close(&self) {
        drop(self.running.write().unwrap_or_else(PoisonError::into_inner));
        self.client.close();
    }
}

/// Creates the error for a request that can still run. Without a cause, the time is over.
fn cancel_failed(cause: Option<Error>) -> Error {
    Error::CancelFailed(cause.map_or_else(
        || "The server did not end the request in time.".to_owned(),
        |error| error.to_string(),
    ))
}
