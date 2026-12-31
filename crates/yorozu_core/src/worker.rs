//! The thread that owns the physical connection of a session.

use std::{
    ops::ControlFlow,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc::Sender as StdSender,
    },
    thread,
    time::{Duration, Instant},
};

use tokio::{
    runtime::{Builder, Handle},
    select,
    sync::mpsc,
    time::{sleep, timeout},
};
use tokio_util::sync::CancellationToken;
use yorozu_sql::{Dialect, StatementKind, classify};

use crate::{
    Access, Error, Event, Row, Statement,
    connection::Connector,
    link::{Answer, Link, Sink, Work},
};

/// The number of rows that travel together.
const BATCH_SIZE: usize = 256;
/// The longest time that a row waits for the other rows of its batch.
const BATCH_TIME: Duration = Duration::from_millis(100);
/// The number of parts that can wait for the user. The worker reads more rows
/// from the server only if there is space.
const UPDATE_CAPACITY: usize = 16;
/// The time that a result with more rows stays open. An open result holds locks
/// on the server, so other users can wait for it. MySQL also closes a
/// connection after 60 seconds without progress.
const PAUSE_LIMIT: Duration = Duration::from_secs(45);
/// The idle time after which the server can have closed the connection.
const PING_AFTER: Duration = Duration::from_secs(2);
/// The time that a server can take to answer a check of the connection.
const PING_TIMEOUT: Duration = Duration::from_secs(5);
/// The time that a server can take to receive the end of a connection.
const CLOSE_TIMEOUT: Duration = Duration::from_secs(1);

/// An order for a worker.
pub(crate) struct Request {
    pub task: Task,
    /// Cancels the task.
    pub token: CancellationToken,
    pub claim: Claim,
    pub updates: mpsc::Sender<Update>,
}

/// Decides whether a task runs. The worker or the caller takes the claim, so a
/// task that the caller gives up never runs.
#[derive(Clone, Debug, Default)]
pub(crate) struct Claim(Arc<AtomicBool>);

impl Claim {
    /// Returns whether this call is the first one.
    pub fn take(&self) -> bool {
        !self.0.swap(true, Ordering::AcqRel)
    }
}

/// Who wrote a statement.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Origin {
    /// The user. The statement can depend on the settings of the session, and a
    /// query can call a function that changes data.
    User,
    /// This crate. The statement contains the names of the schemas.
    App,
}

pub(crate) enum Task {
    /// Runs a statement, and sends the rows in parts.
    Run {
        statement: Statement,
        origin: Origin,
        limit: usize,
        /// The number of rows to send after a pause.
        demand: mpsc::Receiver<usize>,
    },
    /// Reads all rows of a statement of this crate.
    Fetch(String),
    /// Explains how the server would run a statement of the user.
    Explain(String),
    /// Runs the statements of the caller in one transaction. The end of the
    /// channel without [`Step::Commit`] discards all changes.
    Transaction(mpsc::Receiver<Step>),
    /// Ends the open transaction.
    End { is_commit: bool },
}

/// An order inside of a transaction.
pub(crate) enum Step {
    /// Runs a statement, and answers with [`Update::Fetched`].
    Run(Statement),
    /// Ends the transaction.
    Commit,
}

/// A message of a worker.
pub(crate) enum Update {
    Event(Event),
    /// The result has more rows than the limit.
    Paused(Duration),
    Finished(Duration),
    Fetched(Answer),
    Failed(Error),
}

/// Creates the channel for the updates of a task.
pub(crate) fn updates() -> (mpsc::Sender<Update>, mpsc::Receiver<Update>) {
    mpsc::channel(UPDATE_CAPACITY)
}

/// The access to a worker.
#[derive(Clone, Debug)]
pub(crate) struct Worker {
    pub requests: mpsc::UnboundedSender<Request>,
    /// Waits for updates in the thread of the caller.
    pub runtime: Handle,
    pub is_in_transaction: Arc<AtomicBool>,
}

impl Worker {
    /// Starts a thread that connects. The thread sends the result of the
    /// sign-in.
    ///
    /// `alive` closes as soon as the thread ended and released everything.
    pub fn start<L: Link>(
        connector: Arc<Connector>,
        token: CancellationToken,
        updates: mpsc::Sender<Update>,
        alive: StdSender<()>,
    ) -> Result<Self, Error> {
        let failed = |error: std::io::Error| Error::NotPossible(error.to_string());
        let runtime = Builder::new_current_thread()
            .enable_all()
            .build()
            .map_err(failed)?;
        let (sender, requests) = mpsc::unbounded_channel();
        let worker = Self {
            requests: sender,
            runtime: runtime.handle().clone(),
            is_in_transaction: Arc::default(),
        };
        let is_in_transaction = worker.is_in_transaction.clone();
        thread::Builder::new()
            .name("yorozu-session".to_owned())
            .spawn(move || {
                let mut connected = Connected::<L> {
                    connector,
                    link: None,
                    is_replaced: false,
                    last_use: Instant::now(),
                };
                runtime.block_on(async {
                    match connected.connect(&token).await {
                        Ok(()) => {
                            let _ = updates.send(Update::Finished(Duration::ZERO)).await;
                            drop(updates);
                            connected.serve(requests, &is_in_transaction).await;
                        }
                        Err(error) => {
                            let _ = updates.send(Update::Failed(error)).await;
                        }
                    }
                });
                // A search for the address of a host can still run.
                runtime.shutdown_background();
                // The last session also ends the SSH tunnel.
                drop(connected);
                drop(alive);
            })
            .map_err(failed)?;
        Ok(worker)
    }
}

/// The physical connection, and the rules to replace it.
struct Connected<L> {
    connector: Arc<Connector>,
    link: Option<L>,
    /// Whether the settings of the user are lost, and the user does not know it.
    is_replaced: bool,
    last_use: Instant,
}

impl<L: Link> Connected<L> {
    async fn connect(&mut self, token: &CancellationToken) -> Result<(), Error> {
        self.link = Some(self.connector.link(token).await?);
        self.last_use = Instant::now();
        Ok(())
    }

    /// Runs the tasks until the session or the connection closes.
    async fn serve(
        &mut self,
        mut requests: mpsc::UnboundedReceiver<Request>,
        is_in_transaction: &AtomicBool,
    ) {
        let shutdown = self.connector.shutdown.clone();
        let mut next = None;
        loop {
            let request = match next.take() {
                Some(request) => request,
                None => select! {
                    biased;
                    () = shutdown.cancelled() => break,
                    request = requests.recv() => match request {
                        Some(request) => request,
                        None => break,
                    },
                },
            };
            let Request {
                task,
                token,
                claim,
                updates,
            } = request;
            if !claim.take() {
                continue;
            }
            if token.is_cancelled() {
                let _ = updates.send(Update::Failed(Error::Canceled)).await;
                continue;
            }
            let result = match task {
                Task::Run {
                    statement,
                    origin,
                    limit,
                    mut demand,
                } => {
                    let mut sender = Sender {
                        updates: &updates,
                        demand: &mut demand,
                        requests: &mut requests,
                        next: &mut next,
                        token: &token,
                        access: statement.access,
                        allowed: limit,
                        batch: Vec::new(),
                        last_batch: Instant::now(),
                        started: Instant::now(),
                        has_output: false,
                        is_closed: false,
                    };
                    let result = self.run(&statement, origin, &mut sender, &token).await;
                    sender.send_batch().await;
                    if sender.is_closed {
                        // The closed channel tells the user that there are no
                        // more rows.
                        self.finish_task(is_in_transaction);
                        continue;
                    }
                    result.map(|()| Update::Finished(sender.started.elapsed()))
                }
                Task::Fetch(text) => self.fetch(&text, &token).await.map(Update::Fetched),
                Task::Explain(text) => self.explain(&text, &token).await.map(Update::Fetched),
                Task::Transaction(steps) => self
                    .transaction(steps, &updates, &token)
                    .await
                    .map(|()| Update::Finished(Duration::ZERO)),
                Task::End { is_commit } => self
                    .end(is_commit)
                    .await
                    .map(|()| Update::Finished(Duration::ZERO)),
            };
            self.finish_task(is_in_transaction);
            let _ = updates.send(result.unwrap_or_else(Update::Failed)).await;
        }
        self.discard().await;
    }

    fn finish_task(&mut self, is_in_transaction: &AtomicBool) {
        self.last_use = Instant::now();
        let is_open = self.link.as_ref().is_some_and(Link::is_in_transaction);
        is_in_transaction.store(is_open, Ordering::Release);
    }

    /// Checks the connection, and replaces it once if it is lost. A statement of
    /// the user does not run after a replacement, because its settings are gone.
    async fn ensure(&mut self, origin: Origin, token: &CancellationToken) -> Result<(), Error> {
        self.replace_lost(token).await?;
        if origin == Origin::User && std::mem::take(&mut self.is_replaced) {
            return Err(Error::SettingsLost);
        }
        Ok(())
    }

    async fn replace_lost(&mut self, token: &CancellationToken) -> Result<(), Error> {
        if let Some(link) = &mut self.link {
            if self.last_use.elapsed() < PING_AFTER
                || matches!(timeout(PING_TIMEOUT, link.ping()).await, Ok(Ok(())))
            {
                return Ok(());
            }
            let was_in_transaction = link.is_in_transaction();
            self.link = None;
            if was_in_transaction {
                return Err(Error::TransactionLost);
            }
        }
        log::info!("The connection was lost. Connecting again");
        self.connect(token).await?;
        self.is_replaced = true;
        Ok(())
    }

    /// Closes the connection. A driver could otherwise read the rest of a result
    /// before it closes, so the server would continue to work.
    async fn discard(&mut self) {
        if let Some(link) = self.link.take() {
            let _ = timeout(CLOSE_TIMEOUT, link.close()).await;
        }
    }

    /// Runs one statement. A statement of this crate that only reads runs again if
    /// the connection was lost before the first result.
    async fn execute(
        &mut self,
        work: &Work<'_>,
        origin: Origin,
        sink: &mut Sink<'_, '_>,
        token: &CancellationToken,
    ) -> Result<(), Error> {
        let mut can_repeat = origin == Origin::App && work.access == Access::Read;
        loop {
            self.ensure(origin, token).await?;
            let Some(link) = &mut self.link else {
                return Err(Error::Closed);
            };
            let was_in_transaction = link.is_in_transaction();
            check_protection(link, work)?;
            let error = match link.run(work, sink, token).await {
                Err(error) if error.is_connection_lost() => error,
                result => return result,
            };
            self.discard().await;
            if was_in_transaction && matches!(error, Error::ConnectionLost(_)) {
                let dialect = L::ENGINE.dialect();
                return Err(lost_transaction(dialect, work.text));
            }
            if !can_repeat || sink.has_output() || matches!(error, Error::CancelFailed(_)) {
                return Err(error);
            }
            can_repeat = false;
        }
    }

    async fn run(
        &mut self,
        statement: &Statement,
        origin: Origin,
        sender: &mut Sender<'_>,
        token: &CancellationToken,
    ) -> Result<(), Error> {
        let is_read_only = !self.connector.allows_changes();
        if is_read_only && statement.access == Access::Write {
            return Err(Error::Protected);
        }
        let work = Work {
            text: &statement.text,
            access: statement.access,
            is_read_only,
        };
        self.execute(&work, origin, &mut Sink::Send(sender), token)
            .await
            .map_err(|error| error.without_secrets(L::ENGINE.dialect(), work.text))
    }

    async fn fetch(&mut self, text: &str, token: &CancellationToken) -> Result<Answer, Error> {
        let mut answer = Answer::default();
        let sink = &mut Sink::Collect(&mut answer);
        self.execute(&Work::read(text), Origin::App, sink, token)
            .await
            .map_err(|error| error.without_secrets(L::ENGINE.dialect(), text))?;
        Ok(answer)
    }

    async fn explain(&mut self, text: &str, token: &CancellationToken) -> Result<Answer, Error> {
        self.ensure(Origin::User, token).await?;
        let Some(link) = &mut self.link else {
            return Err(Error::Closed);
        };
        let work = Work {
            is_read_only: !self.connector.allows_changes(),
            ..Work::read(text)
        };
        check_protection(link, &work)?;
        match link.explain(&work, token).await {
            Ok(plan) => Ok(Answer {
                rows: vec![vec![crate::Value::Text(plan)]],
                ..Answer::default()
            }),
            Err(error) => {
                if error.is_connection_lost() {
                    self.discard().await;
                }
                Err(error.without_secrets(L::ENGINE.dialect(), text))
            }
        }
    }

    async fn transaction(
        &mut self,
        steps: mpsc::Receiver<Step>,
        updates: &mpsc::Sender<Update>,
        token: &CancellationToken,
    ) -> Result<(), Error> {
        if !self.connector.allows_changes() {
            return Err(Error::Protected);
        }
        self.ensure(Origin::App, token).await?;
        let engine = L::ENGINE;
        let Some(link) = &mut self.link else {
            return Err(Error::Closed);
        };
        if link.is_in_transaction() {
            return Err(Error::NotPossible(
                "Commit or roll back the open transaction before you apply changes.".to_owned(),
            ));
        }
        let mut result = follow(link, engine.begin(), steps, updates, token).await;
        // The user cannot cancel the end of the transaction. The result would
        // be unknown.
        let end = CancellationToken::new();
        if result.is_ok() {
            result = change(link, engine.commit(), &end).await;
        }
        if let Err(error) = &result {
            let is_lost = error.is_connection_lost()
                || (link.is_in_transaction()
                    && change(link, engine.rollback(), &end).await.is_err());
            if is_lost {
                // The server discards the changes together with the connection.
                self.discard().await;
            }
        }
        result
    }

    async fn end(&mut self, is_commit: bool) -> Result<(), Error> {
        let engine = L::ENGINE;
        let Some(link) = &mut self.link else {
            return Ok(());
        };
        if !link.is_in_transaction() {
            return Ok(());
        }
        let text = if is_commit {
            engine.commit()
        } else {
            engine.rollback()
        };
        match change(link, text, &CancellationToken::new()).await {
            Err(error) if error.is_connection_lost() => {
                self.link = None;
                Err(if is_commit {
                    Error::CommitUnknown
                } else {
                    Error::TransactionLost
                })
            }
            result => result,
        }
    }
}

/// Returns the error for a connection that ended during a statement in a transaction.
/// The server discards an open transaction. The answer to a commit can get lost after
/// the server saved the changes.
fn lost_transaction(dialect: Dialect, statement: &str) -> Error {
    // The server can also commit in a procedure. MySQL commits before and after a
    // change of a definition.
    let can_commit = match classify(dialect, statement) {
        StatementKind::Unknown | StatementKind::Definition => true,
        StatementKind::Read | StatementKind::Transaction | StatementKind::Write => {
            let statement = statement.trim_start().to_ascii_uppercase();
            statement.contains("COMMIT") || statement.starts_with("END")
        }
    };
    if can_commit {
        Error::CommitUnknown
    } else {
        Error::TransactionLost
    }
}

/// Returns an error if the server cannot reject the changes of the work, because
/// a transaction started before the protection.
fn check_protection<L: Link>(link: &L, work: &Work<'_>) -> Result<(), Error> {
    if work.is_read_only && link.is_in_transaction() && !L::GUARDS_OPEN_TRANSACTION {
        return Err(Error::NotPossible(
            "Commit or roll back the open transaction before you run a statement on a protected \
             connection."
                .to_owned(),
        ));
    }
    Ok(())
}

/// Starts a transaction, and runs the statements of the caller. Leaves the
/// transaction open.
async fn follow<L: Link>(
    link: &mut L,
    begin: &str,
    mut steps: mpsc::Receiver<Step>,
    updates: &mpsc::Sender<Update>,
    token: &CancellationToken,
) -> Result<(), Error> {
    change(link, begin, token).await?;
    loop {
        let step = select! {
            biased;
            () = token.cancelled() => return Err(Error::Canceled),
            step = steps.recv() => step,
        };
        let statement = match step {
            Some(Step::Run(statement)) => statement,
            Some(Step::Commit) => return Ok(()),
            None => return Err(Error::Canceled),
        };
        let work = Work {
            text: &statement.text,
            access: statement.access,
            is_read_only: false,
        };
        let mut answer = Answer::default();
        link.run(&work, &mut Sink::Collect(&mut answer), token)
            .await
            .map_err(|error| error.without_secrets(L::ENGINE.dialect(), work.text))?;
        // The channel closes next if the caller is gone.
        let _ = updates.send(Update::Fetched(answer)).await;
    }
}

/// Runs a statement of this module that changes the transaction.
async fn change<L: Link>(link: &mut L, text: &str, token: &CancellationToken) -> Result<(), Error> {
    let mut answer = Answer::default();
    link.run(&Work::write(text), &mut Sink::Collect(&mut answer), token)
        .await
}

/// Sends the result of a statement to the user, and waits at the limit.
pub(crate) struct Sender<'a> {
    updates: &'a mpsc::Sender<Update>,
    demand: &'a mut mpsc::Receiver<usize>,
    requests: &'a mut mpsc::UnboundedReceiver<Request>,
    /// The request that ended a pause.
    next: &'a mut Option<Request>,
    token: &'a CancellationToken,
    access: Access,
    /// The number of rows until the next pause.
    allowed: usize,
    batch: Vec<Row>,
    last_batch: Instant,
    /// The start of the statement, or the end of the last pause.
    started: Instant,
    has_output: bool,
    /// Whether the user needs no more updates.
    is_closed: bool,
}

impl Sender<'_> {
    pub fn wanted(&self) -> Option<usize> {
        self.allowed.checked_add(1)
    }

    pub fn has_output(&self) -> bool {
        self.has_output
    }

    pub async fn event(&mut self, event: Event) {
        self.send_batch().await;
        self.has_output = true;
        self.send(Update::Event(event)).await;
    }

    pub async fn row(&mut self, row: Row) -> ControlFlow<()> {
        if self.allowed == 0 {
            self.send_batch().await;
            if self.access == Access::Write {
                // An open result would delay the end of the change.
                self.event(Event::Truncated).await;
                return ControlFlow::Break(());
            }
            match self.pause().await {
                Some(limit) if limit > 0 => self.allowed = limit,
                _ => {
                    self.is_closed = true;
                    return ControlFlow::Break(());
                }
            }
        }
        self.allowed -= 1;
        self.batch.push(row);
        if self.batch.len() >= BATCH_SIZE || self.last_batch.elapsed() >= BATCH_TIME {
            self.send_batch().await;
        }
        if self.updates.is_closed() {
            self.is_closed = true;
            return ControlFlow::Break(());
        }
        ControlFlow::Continue(())
    }

    /// Waits until the user needs more rows. Returns `None` if the user needs
    /// none, or if the result was open for too long.
    async fn pause(&mut self) -> Option<usize> {
        self.send(Update::Paused(self.started.elapsed())).await;
        let demand = select! {
            biased;
            () = self.token.cancelled() => None,
            demand = self.demand.recv() => demand,
            request = self.requests.recv() => {
                *self.next = request;
                None
            }
            () = sleep(PAUSE_LIMIT) => None,
        };
        self.started = Instant::now();
        demand
    }

    async fn send_batch(&mut self) {
        self.last_batch = Instant::now();
        if !self.batch.is_empty() {
            self.has_output = true;
            let rows = std::mem::take(&mut self.batch);
            self.send(Update::Event(Event::Rows(rows))).await;
        }
    }

    async fn send(&mut self, update: Update) {
        if !self.is_closed {
            // The next row notices that the user is gone.
            let _ = self.updates.send(update).await;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_result_of_a_lost_commit_is_unknown() {
        use Dialect::{MySql, Postgres, SqlServer};
        for (dialect, statement) in [
            (MySql, "COMMIT"),
            (Postgres, " commit and chain"),
            (Postgres, "END"),
            (SqlServer, "UPDATE t SET a = 1 COMMIT TRANSACTION"),
            // The server can commit in these statements too.
            (MySql, "CREATE TABLE t (a int)"),
            (Postgres, "CALL transfer()"),
        ] {
            let error = lost_transaction(dialect, statement);
            assert_eq!(error, Error::CommitUnknown, "{statement}");
        }
        for (dialect, statement) in [
            (MySql, "SELECT 1"),
            (Postgres, "UPDATE t SET a = 1"),
            (Postgres, "ROLLBACK"),
            (MySql, "SAVEPOINT a"),
        ] {
            let error = lost_transaction(dialect, statement);
            assert_eq!(error, Error::TransactionLost, "{statement}");
        }
    }
}
