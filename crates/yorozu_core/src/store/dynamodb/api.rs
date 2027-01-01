//! Runs the work of the user, and ends it after a cancellation.

use std::{
    cell::Cell,
    collections::BTreeMap,
    sync::{Arc, Mutex, PoisonError, RwLock},
};

use super::{access, sign::Credentials, table::Table, work::Work};
use crate::{
    Access, Control, Error, connection::lock, http::Client, link::CANCEL_TIMEOUT, store::Context,
};

/// The access to one region of the service.
#[derive(Debug)]
pub(super) struct Api {
    pub context: Context,
    pub client: Client,
    pub region: String,
    /// Missing until the first sign-in.
    pub credentials: Mutex<Option<Arc<Credentials>>>,
    /// Only one request at a time signs in again, because a password command can ask the user.
    pub sign_in: tokio::sync::Mutex<()>,
    /// The descriptions of the tables that the user saw.
    tables: Mutex<BTreeMap<String, Arc<Table>>>,
    /// Every operation holds a lock for reading. The end of the store waits for the end of the
    /// operations.
    running: RwLock<()>,
}

impl Api {
    /// Signs in.
    pub fn open(context: Context, control: &Control) -> Result<Self, Error> {
        let client = Client::new(context.connector.clone())?;
        let server = context.connector.profile.server().ok_or(Error::Closed)?;
        let api = Self {
            region: access::region(server)?,
            client,
            context,
            credentials: Mutex::default(),
            sign_in: tokio::sync::Mutex::default(),
            tables: Mutex::default(),
            running: RwLock::default(),
        };
        api.run(control, Access::Read, async |work| work.sign_in(None).await)?;
        Ok(api)
    }

    /// Returns the description of a table that an earlier operation read.
    pub fn known(&self, table: &str) -> Option<Arc<Table>> {
        lock(&self.tables).get(table).cloned()
    }

    /// Keeps the description of a table.
    pub fn learn(&self, table: Table) -> Arc<Table> {
        let table = Arc::new(table);
        lock(&self.tables).insert(table.name.clone(), table.clone());
        table
    }

    /// Forgets the tables that do not exist any more.
    pub fn keep(&self, names: &[String]) {
        lock(&self.tables).retain(|name, _| names.contains(name));
    }

    /// Runs work in the thread of the caller.
    ///
    /// The service cannot end a request. Each one that reads ends after 1 MB, so work that only
    /// reads stops at once and closes its connection. Work that changes something continues
    /// until the end of its last request, so its result tells what the server changed. The work
    /// cannot start another request.
    pub fn run<T>(
        &self,
        control: &Control,
        access: Access,
        work: impl AsyncFnOnce(&Work<'_>) -> Result<T, Error>,
    ) -> Result<T, Error> {
        let _running = self.running.read().unwrap_or_else(PoisonError::into_inner);
        let token = self.context.connector.shutdown.child_token();
        let handle = Work {
            api: self,
            token: token.clone(),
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
        // The store can be closed before the work starts, and the work can end with the same
        // reason by itself.
        if access == Access::Read || !is_running.get() {
            return Err(reason);
        }
        let mut end = None;
        self.context.executor.finish(CANCEL_TIMEOUT, async {
            end = Some(running.await);
        });
        end.unwrap_or_else(|| {
            let text = "The server did not answer in time after the cancellation.";
            Err(Error::Incomplete(text.to_owned()))
        })
    }

    /// Explains the failure of a request that only reads before the changes. After the loss of
    /// the connection, the server certainly does not have them.
    pub fn unsent(&self, error: Error) -> Error {
        match error {
            Error::ConnectionLost(reason) => self.context.connector.unreachable(reason),
            error => error,
        }
    }

    /// Waits for the end of the operations, and closes the connections.
    pub fn close(&self) {
        drop(self.running.write().unwrap_or_else(PoisonError::into_inner));
        self.client.close();
    }
}
