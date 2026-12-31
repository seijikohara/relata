//! Runs the operations of the user in the sessions of one sign-in.

use std::{
    cell::Cell,
    convert::Infallible,
    fmt,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};

use mongodb::bson::Document;
use tokio::{
    select,
    sync::{Mutex as Queue, mpsc},
    task::{JoinError, JoinHandle},
    time::sleep,
};
use tokio_util::sync::CancellationToken;

use super::{channel::Channel, failure::Failure, known::Known, link::Link};
use crate::{
    Cluster, Control, Error, ServerInfo,
    connection::lock,
    link::CANCEL_TIMEOUT,
    store::{Context, Permit},
};

/// The time between two requests to end the work of a session. A request can arrive at
/// the server before the command.
const KILL_INTERVAL: Duration = Duration::from_millis(200);
/// The time to end the sessions before the app closes.
const GOODBYE_TIMEOUT: Duration = Duration::from_secs(2);
/// The number of parts of a result that wait for the thread of the caller.
const WAITING_PARTS: usize = 1;

/// Receives the parts of a result in the thread of the caller.
pub(super) type Parts<T> = mpsc::Sender<T>;

/// The connection to MongoDB.
pub(super) struct Hub {
    context: Context,
    pub cluster: Cluster,
    link: Mutex<Option<Arc<Link>>>,
    /// Only one thread signs in, and the others wait for its result.
    sign_in: Queue<()>,
    info: Mutex<ServerInfo>,
    has_transactions: AtomicBool,
    pub known: Known,
}

/// An operation in a thread of the runtime. The driver does not support the end of a
/// future before its result, so the operation continues until the server answers.
struct Running<T> {
    link: Arc<Link>,
    session: Document,
    stop: CancellationToken,
    task: JoinHandle<Result<T, Failure>>,
}

impl fmt::Debug for Hub {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.debug_struct("Hub").finish_non_exhaustive()
    }
}

impl Hub {
    /// Signs in.
    pub fn open(context: Context, cluster: Cluster, control: &Control) -> Result<Self, Error> {
        let hub = Self {
            context,
            info: Mutex::new(ServerInfo {
                product: String::new(),
                version: String::new(),
                database: None,
            }),
            cluster,
            link: Mutex::default(),
            sign_in: Queue::default(),
            has_transactions: AtomicBool::default(),
            known: Known::default(),
        };
        let executor = &hub.context.executor;
        executor.run(control, async { hub.link(control).await.map(drop) })?;
        Ok(hub)
    }

    /// Describes the server of the last sign-in.
    pub fn info(&self) -> ServerInfo {
        lock(&self.info).clone()
    }

    /// Returns whether the server can perform more than one change together.
    pub fn has_transactions(&self) -> bool {
        self.has_transactions.load(Ordering::Acquire)
    }

    /// Runs commands that read. If the connection was lost, the commands run once more
    /// with a new one.
    pub fn read<T, W>(&self, control: &Control, work: impl Fn(Channel) -> W) -> Result<T, Error>
    where
        T: Send + 'static,
        W: Future<Output = Result<T, Failure>> + Send + 'static,
    {
        let work = |channel, _: Parts<Infallible>| work(channel);
        self.read_parts(control, work, &mut |part| match part {})
    }

    /// Runs commands that read, and gives the parts of the result to `on_part`. The
    /// commands run once more only if the caller received no part.
    pub fn read_parts<T, P, W>(
        &self,
        control: &Control,
        work: impl Fn(Channel, Parts<P>) -> W,
        on_part: &mut dyn FnMut(P),
    ) -> Result<T, Error>
    where
        T: Send + 'static,
        W: Future<Output = Result<T, Failure>> + Send + 'static,
    {
        let has_part = Cell::new(false);
        let on_part = &mut |part| {
            has_part.set(true);
            on_part(part);
        };
        let result = match self.run(None, None, control, &work, on_part) {
            Err(failure) if failure.can_repeat && !has_part.get() => {
                self.forget_sign_in(&failure);
                self.run(None, None, control, &work, on_part)
            }
            result => result,
        };
        result.map_err(|failure| self.explain(failure.error))
    }

    /// Runs commands that read in an existing session. The commands do not run again.
    pub fn resume<T, W>(
        &self,
        channel: Channel,
        control: &Control,
        work: impl FnOnce(Channel) -> W,
    ) -> Result<T, Failure>
    where
        T: Send + 'static,
        W: Future<Output = Result<T, Failure>> + Send + 'static,
    {
        let work = |channel, _: Parts<Infallible>| work(channel);
        self.run(
            Some(channel),
            None,
            control,
            work,
            &mut |part| match part {},
        )
    }

    /// Runs commands that change something. They run once more only if the server
    /// rejected the sign-in, because no command reached the server then.
    pub fn change<T, W>(
        &self,
        permit: Permit,
        control: &Control,
        work: impl Fn(Channel) -> W,
    ) -> Result<T, Error>
    where
        T: Send + 'static,
        W: Future<Output = Result<T, Failure>> + Send + 'static,
    {
        let work = |channel, _: Parts<Infallible>| work(channel);
        let on_part: &mut dyn FnMut(_) = &mut |part| match part {};
        let result = match self.run(None, Some(permit), control, work, on_part) {
            Err(failure) if failure.is_unsent && failure.needs_sign_in() => {
                self.forget_sign_in(&failure);
                self.run(None, Some(permit), control, work, on_part)
            }
            result => result,
        };
        result.map_err(|failure| self.explain(failure.error))
    }

    /// Ends the sessions and the network connections.
    pub fn close(&self) {
        let Some(link) = lock(&self.link).take() else {
            return;
        };
        let executor = &self.context.executor;
        if !executor.finish(GOODBYE_TIMEOUT, link.close()) {
            log::warn!("The server does not confirm the end of the sessions");
        }
    }

    /// Runs work in another thread, and waits for its result. A cancellation ends the
    /// work of the server.
    fn run<T, P, W>(
        &self,
        channel: Option<Channel>,
        permit: Option<Permit>,
        control: &Control,
        work: impl FnOnce(Channel, Parts<P>) -> W,
        on_part: &mut dyn FnMut(P),
    ) -> Result<T, Failure>
    where
        T: Send + 'static,
        W: Future<Output = Result<T, Failure>> + Send + 'static,
    {
        let mut started = None;
        let result = self.context.executor.run(control, async {
            let mut channel = match channel {
                Some(channel) => channel,
                None => Channel::open(self.link(control).await?, permit).await?,
            };
            channel.stop = CancellationToken::new();
            let (sender, mut parts) = mpsc::channel(WAITING_PARTS);
            let running = started.insert(Running {
                link: channel.link.clone(),
                session: channel.id(),
                stop: channel.stop.clone(),
                task: tokio::spawn(work(channel, sender)),
            });
            while let Some(part) = parts.recv().await {
                on_part(part);
            }
            Ok(finished((&mut running.task).await))
        });
        match (result, started) {
            (Ok(result), _) => result,
            (Err(reason), None) => Err(reason.into()),
            (Err(reason), Some(running)) => self.stop(running, reason, permit.is_some()),
        }
    }

    /// Ends the work on the server, and waits until it ended.
    fn stop<T>(
        &self,
        mut running: Running<T>,
        reason: Error,
        is_change: bool,
    ) -> Result<T, Failure> {
        running.stop.cancel();
        let mut result = None;
        let is_over = self.context.executor.finish(CANCEL_TIMEOUT, async {
            loop {
                let request = async {
                    running.link.kill(&running.session).await;
                    sleep(KILL_INTERVAL).await;
                };
                select! {
                    biased;
                    end = &mut running.task => {
                        result = Some(finished(end));
                        return;
                    }
                    () = request => {}
                }
            }
        });
        if !is_over {
            running.task.abort();
            self.forget(&running.link);
            let text = "The server did not answer the request to end the operation.".to_owned();
            return Err(Error::CancelFailed(text).into());
        }
        match result {
            // The server completed the change before it received the request.
            Some(Ok(result)) if is_change => Ok(result),
            Some(Err(failure)) if is_change && failure.error != Error::Canceled => Err(failure),
            _ => Err(reason.into()),
        }
    }
}

fn finished<T>(end: Result<Result<T, Failure>, JoinError>) -> Result<T, Failure> {
    end.unwrap_or_else(|error| Err(Error::NotPossible(error.to_string()).into()))
}

impl Hub {
    /// Returns the current sign-in. Signs in again if there is none, or if the SSH tunnel
    /// started again.
    async fn link(&self, control: &Control) -> Result<Arc<Link>, Error> {
        let connector = &self.context.connector;
        let token = connector.shutdown.child_token();
        let _end = token.clone().drop_guard();
        // A password command and the start of a tunnel block the thread, so another
        // thread waits for the user.
        tokio::spawn({
            let (control, token) = (control.clone(), token.clone());
            async move {
                select! {
                    () = control.canceled() => token.cancel(),
                    () = token.cancelled() => {}
                }
            }
        });
        let _turn = self.sign_in.lock().await;
        let server = &self.cluster.server;
        let proxy = || {
            let (_, port) = connector.address(server, &token)?;
            Ok::<_, Error>(server.tunnel.as_ref().map(|_| port))
        };
        let port = proxy()?;
        let current = lock(&self.link).clone();
        if let Some(link) = current.filter(|link| link.proxy == port) {
            return Ok(link);
        }
        *lock(&self.link) = None;
        let limit = connector.profile.connect_timeout;
        let sign_in = async |password: Option<&_>| {
            Link::connect(&self.cluster, password, proxy()?, limit).await
        };
        let link = Arc::new(connector.sign_in_with(&token, sign_in).await?);
        *lock(&self.info) = link.info.clone();
        self.has_transactions
            .store(link.has_transactions, Ordering::Release);
        *lock(&self.link) = Some(link.clone());
        Ok(link)
    }

    /// Removes a sign-in that the server does not accept any more.
    fn forget_sign_in(&self, failure: &Failure) {
        if failure.needs_sign_in() {
            *lock(&self.link) = None;
        }
    }

    fn forget(&self, link: &Arc<Link>) {
        let mut current = lock(&self.link);
        if current
            .as_ref()
            .is_some_and(|current| Arc::ptr_eq(current, link))
        {
            *current = None;
        }
    }

    /// Adds the address of the server to an error.
    pub fn explain(&self, error: Error) -> Error {
        match error {
            Error::Connect { reason, .. } => self.context.connector.unreachable(reason),
            error => error,
        }
    }
}
