//! Runs the asynchronous work of the stores.

use std::{
    future::Future,
    sync::{PoisonError, RwLock},
    time::Duration,
};

use tokio::{
    runtime::{Builder, Runtime},
    select,
    time::timeout,
};
use tokio_util::sync::CancellationToken;

use crate::{Control, Error};

/// The threads for the drivers. The work of a request runs in the thread of the caller.
const WORKERS: usize = 1;

/// Runs the asynchronous work of a store in the thread of the caller.
///
/// The drivers of the databases watch the servers in the background, so the runtime has a
/// thread of its own.
#[derive(Debug)]
pub(crate) struct Executor {
    /// `None` after the end. Every running operation has a lock for reading.
    runtime: RwLock<Option<Runtime>>,
    shutdown: CancellationToken,
}

#[allow(dead_code, reason = "The implementations follow in the next commits.")]
impl Executor {
    /// Starts the runtime. The token ends all operations.
    pub fn start(shutdown: CancellationToken) -> Result<Self, Error> {
        let runtime = Builder::new_multi_thread()
            .worker_threads(WORKERS)
            .thread_name("yorozu-store")
            .enable_all()
            .build()
            .map_err(|error| Error::NotPossible(error.to_string()))?;
        Ok(Self {
            runtime: RwLock::new(Some(runtime)),
            shutdown,
        })
    }

    /// Runs work, and drops it if the user cancels it or if the connection closes. The
    /// caller then has to end the work of the server, see [`Self::finish`].
    pub fn run<T>(
        &self,
        control: &Control,
        work: impl Future<Output = Result<T, Error>>,
    ) -> Result<T, Error> {
        self.block_on(async {
            select! {
                biased;
                () = self.shutdown.cancelled() => Err(Error::Closed),
                () = control.canceled() => Err(Error::Canceled),
                result = work => result,
            }
        })
        .unwrap_or(Err(Error::Closed))
    }

    /// Runs work that must happen after a cancellation or at the end of a connection.
    /// Returns whether the work ended in time.
    pub fn finish(&self, limit: Duration, work: impl Future<Output = ()>) -> bool {
        self.block_on(async { timeout(limit, work).await.is_ok() })
            .unwrap_or(false)
    }

    /// Waits until the running operations end, performs `goodbye`, and ends the runtime.
    pub fn stop(&self, goodbye: impl FnOnce()) {
        // A lock for writing waits for all operations, and new ones wait for the lock.
        drop(self.runtime.write().unwrap_or_else(PoisonError::into_inner));
        goodbye();
        let runtime = self
            .runtime
            .write()
            .unwrap_or_else(PoisonError::into_inner)
            .take();
        if let Some(runtime) = runtime {
            // A search for the address of a host can still run.
            runtime.shutdown_background();
        }
    }

    fn block_on<T>(&self, work: impl Future<Output = T>) -> Option<T> {
        let runtime = self.runtime.read().unwrap_or_else(PoisonError::into_inner);
        Some(runtime.as_ref()?.block_on(work))
    }
}

impl Drop for Executor {
    fn drop(&mut self) {
        let runtime = self
            .runtime
            .get_mut()
            .unwrap_or_else(PoisonError::into_inner);
        if let Some(runtime) = runtime.take() {
            runtime.shutdown_background();
        }
    }
}

#[cfg(test)]
mod tests {
    use std::{future::pending, sync::Arc, thread, time::Instant};

    use super::*;

    const SHORT: Duration = Duration::from_millis(50);
    const LONG: Duration = Duration::from_secs(20);

    fn executor() -> (Arc<Executor>, CancellationToken) {
        let shutdown = CancellationToken::new();
        let executor = Executor::start(shutdown.clone()).unwrap();
        (Arc::new(executor), shutdown)
    }

    #[test]
    fn the_user_and_the_end_of_the_connection_stop_the_work() {
        let (executor, shutdown) = executor();
        let control = Control::default();
        let work = thread::spawn({
            let (executor, control) = (executor.clone(), control.clone());
            move || executor.run(&control, pending::<Result<(), Error>>())
        });
        thread::sleep(SHORT);
        control.cancel();
        assert_eq!(work.join().unwrap(), Err(Error::Canceled));

        let work = thread::spawn({
            let executor = executor.clone();
            move || executor.run(&Control::default(), pending::<Result<(), Error>>())
        });
        thread::sleep(SHORT);
        shutdown.cancel();
        assert_eq!(work.join().unwrap(), Err(Error::Closed));
        // The connection can still say goodbye.
        executor.stop(|| assert!(executor.finish(LONG, async {})));
        assert!(!executor.finish(LONG, async {}));
        let result = executor.run(&Control::default(), async { Ok(()) });
        assert_eq!(result, Err(Error::Closed));
    }

    #[test]
    fn a_goodbye_has_a_limit() {
        let (executor, _) = executor();
        let start = Instant::now();
        assert!(!executor.finish(SHORT, pending()));
        assert!(start.elapsed() < LONG);
    }
}
