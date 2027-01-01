//! Runs the work of the user with the connections to the server.

use std::sync::{Arc, Mutex};

use super::{link::Link, work::Work};
use crate::{Control, Error, connection::lock, store::Context};

/// The access to one server.
#[derive(Debug)]
pub(super) struct Api {
    pub context: Context,
    /// `None` before the first sign-in, and after the end.
    pub link: Mutex<Option<Arc<Link>>>,
    /// Lets only one operation sign in again.
    pub sign_in: tokio::sync::Mutex<()>,
}

impl Api {
    pub fn new(context: Context) -> Self {
        Self {
            context,
            link: Mutex::default(),
            sign_in: tokio::sync::Mutex::default(),
        }
    }

    /// Runs work in the thread of the caller. After a cancellation, nobody waits for the
    /// server. Cassandra has no function that ends a request, so the server ends it alone.
    pub fn run<T>(
        &self,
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
            let result = work(&Work { api: self, token }).await;
            watch.abort();
            result
        })
    }

    /// Ends the connections.
    pub fn close(&self) {
        *lock(&self.link) = None;
    }
}
