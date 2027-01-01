//! Runs the work of the user with the connections to the server.

use std::sync::{Arc, Mutex};

use super::{
    console::Names,
    link::{Link, Recent},
    work::Work,
};
use crate::{Control, Error, connection::lock, store::Context};

/// The access to one server.
#[derive(Debug)]
pub(super) struct Api {
    pub context: Context,
    /// The connections of each keyspace. The list is empty before the first sign-in, and after
    /// the end.
    pub links: Mutex<Recent<Arc<Link>>>,
    /// Lets only one operation sign in again.
    pub sign_in: tokio::sync::Mutex<()>,
    /// The names for the suggestions of the console.
    pub names: Names,
}

impl Api {
    pub fn new(context: Context) -> Self {
        Self {
            context,
            links: Mutex::default(),
            sign_in: tokio::sync::Mutex::default(),
            names: Names::default(),
        }
    }

    /// Runs work in the thread of the caller. After a cancellation, nobody waits for the
    /// server. Cassandra has no function that ends a request, so the server ends it alone.
    pub fn run<T>(
        &self,
        control: &Control,
        work: impl AsyncFnOnce(&Work<'_>) -> Result<T, Error>,
    ) -> Result<T, Error> {
        self.run_in(None, control, work)
    }

    /// Does the same as [`Self::run`]. The keyspace is for tables without a keyspace.
    pub fn run_in<T>(
        &self,
        keyspace: Option<&str>,
        control: &Control,
        work: impl AsyncFnOnce(&Work<'_>) -> Result<T, Error>,
    ) -> Result<T, Error> {
        let token = self.context.connector.shutdown.child_token();
        self.context.executor.run(control, async {
            // The password command and the start of the SSH tunnel block the thread.
            let watch = tokio::spawn({
                let (control, token) = (control.clone(), token.clone());
                async move {
                    control.canceled().await;
                    token.cancel();
                }
            });
            let work_of_user = Work {
                api: self,
                token,
                keyspace: keyspace.map(str::to_owned),
            };
            let result = work(&work_of_user).await;
            watch.abort();
            result
        })
    }

    /// Ends the connections.
    pub fn close(&self) {
        *lock(&self.links) = Recent::default();
    }
}
