//! Runs statements.

use std::{
    ops::ControlFlow,
    sync::{Arc, atomic::Ordering},
    time::Duration,
};

use tokio::{select, sync::mpsc};
use tokio_util::sync::CancellationToken;

use crate::{
    Column, Control, DatabaseKind, Engine, Error, Row, ServerInfo,
    connection::Connector,
    link::Answer,
    mysql::MySqlLink,
    postgres::PostgresLink,
    sql_server::SqlServerLink,
    sqlite::SqliteLink,
    worker::{Claim, Origin, Request, Step, Task, Update, Worker, updates},
};

/// The number of rows that the app reads at once if the user does not choose
/// another number.
pub const DEFAULT_LIMIT: usize = 1_000;

/// Whether a statement changes something.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Access {
    /// The statement only reads. Yorozu can stop it early.
    Read,
    /// The statement can change data, the structure, or the session.
    Write,
}

/// One statement without a separator at the end.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Statement {
    /// The SQL text.
    pub text: String,
    /// Whether the statement changes something. Use [`Access::Write`] if this
    /// is not certain.
    pub access: Access,
}

impl Statement {
    /// Creates a statement that only reads.
    pub fn read(text: impl Into<String>) -> Self {
        Self {
            text: text.into(),
            access: Access::Read,
        }
    }

    /// Creates a statement that can change something.
    pub fn write(text: impl Into<String>) -> Self {
        Self {
            text: text.into(),
            access: Access::Write,
        }
    }
}

/// A part of the result of a statement.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Event {
    /// A result starts. A statement can have more than one result.
    Columns(Arc<[Column]>),
    /// The next rows of the last result.
    Rows(Vec<Row>),
    /// The number of rows that the statement changed.
    Affected(u64),
    /// The statement can change something and returned more rows than the limit.
    /// It ended completely, but the other rows are not available.
    Truncated,
    /// A message of the server.
    Notice(Notice),
}

/// A message of a server, for example a warning.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Notice {
    /// Whether the message is a warning.
    pub is_warning: bool,
    /// The text of the server.
    pub text: String,
}

/// The state of a statement that did not fail.
#[derive(Debug)]
pub struct Outcome {
    /// The time that the server and the network needed since the start or since
    /// the last pause.
    pub elapsed: Duration,
    /// The access to more rows if the result has more rows than the limit.
    pub rest: Option<Cursor>,
}

/// A change for [`Session::apply`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Change {
    /// The SQL text of one statement.
    pub text: String,
    /// The number of rows that the statement must affect.
    pub expected_rows: Option<u64>,
}

/// A sign-in at a server with its own transaction.
///
/// All functions block until the server answers, so call them outside the main
/// thread. A session runs one statement at a time. Another caller waits.
#[derive(Debug)]
pub struct Session {
    engine: Engine,
    info: ServerInfo,
    worker: Worker,
    /// Cancels the statements when the connection closes.
    shutdown: CancellationToken,
}

impl Session {
    pub(crate) fn open(connector: &Arc<Connector>, control: &Control) -> Result<Self, Error> {
        let token = connector.shutdown.child_token();
        let (sender, updates) = updates();
        let DatabaseKind::Sql(engine) = connector.profile.kind() else {
            return Err(Error::Closed);
        };
        let start = match engine {
            Engine::MySql => Worker::start::<MySqlLink>,
            Engine::PostgreSql => Worker::start::<PostgresLink>,
            Engine::Sqlite => Worker::start::<SqliteLink>,
            Engine::SqlServer => Worker::start::<SqlServerLink>,
        };
        let worker = start(connector.clone(), token.clone(), sender, connector.alive()?)?;
        let mut pending = Pending {
            worker: worker.clone(),
            token,
            claim: Claim::default(),
            updates,
        };
        // The worker connects at once.
        pending.claim.take();
        pending.finish(control)?;
        Ok(Self {
            engine,
            info: connector.info().ok_or(Error::Closed)?,
            worker,
            shutdown: connector.shutdown.clone(),
        })
    }

    /// Returns the kind of the database.
    pub fn engine(&self) -> Engine {
        self.engine
    }

    /// Describes the server.
    pub fn info(&self) -> &ServerInfo {
        &self.info
    }

    /// Returns whether a transaction of the user is open. The function does not
    /// block.
    pub fn is_in_transaction(&self) -> bool {
        self.worker.is_in_transaction.load(Ordering::Acquire)
    }

    /// Runs a statement of the user, and calls `on_event` in this thread for each
    /// part of the result.
    ///
    /// The statement never runs twice. It also does not run in a new connection
    /// before the user knows that the settings of the old one are gone. The
    /// function then returns [`Error::SettingsLost`], and the next call runs.
    ///
    /// The result pauses after `limit` rows. [`Outcome::rest`] continues it. The
    /// server keeps a paused result for 45 seconds, or until the next statement
    /// of this session starts.
    ///
    /// # Errors
    ///
    /// Returns an error if the server rejects the statement, if the connection
    /// is protected, if the connection was lost, or if `control` canceled the
    /// statement.
    pub fn run(
        &self,
        statement: &Statement,
        limit: usize,
        control: &Control,
        on_event: &mut dyn FnMut(Event),
    ) -> Result<Outcome, Error> {
        self.run_from(Origin::User, statement, limit, control, on_event)
    }

    /// Runs a statement. See [`Self::run`].
    pub(crate) fn run_from(
        &self,
        origin: Origin,
        statement: &Statement,
        limit: usize,
        control: &Control,
        on_event: &mut dyn FnMut(Event),
    ) -> Result<Outcome, Error> {
        let (more, demand) = mpsc::channel(1);
        let pending = self.send(Task::Run {
            statement: statement.clone(),
            origin,
            limit,
            demand,
        })?;
        pending.follow(more, control, on_event)
    }

    /// Commits the open transaction. Does nothing without a transaction.
    ///
    /// # Errors
    ///
    /// Returns an error if the server cannot commit. Returns
    /// [`Error::CommitUnknown`] if the connection was lost.
    pub fn commit(&self) -> Result<(), Error> {
        self.send(Task::End { is_commit: true })?
            .finish(&Control::default())
    }

    /// Rolls the open transaction back. Does nothing without a transaction.
    ///
    /// # Errors
    ///
    /// Returns an error if the connection was lost.
    pub fn roll_back(&self) -> Result<(), Error> {
        self.send(Task::End { is_commit: false })?
            .finish(&Control::default())
    }

    /// Runs all changes in one transaction. If one change fails or affects
    /// another number of rows than expected, the server discards all changes.
    ///
    /// The number of affected rows includes the rows that already contain the
    /// new values. MySQL commits a change of the structure at once, so do not
    /// mix such changes with changes of rows.
    ///
    /// # Errors
    ///
    /// Returns an error if a change fails, if the connection is protected, or
    /// if a transaction is already open.
    pub fn apply(&self, changes: Vec<Change>, control: &Control) -> Result<(), Error> {
        self.transaction(control, |transaction| {
            changes
                .into_iter()
                .try_for_each(|item| transaction.change(item))
        })
    }

    /// Runs the statements of a function in one transaction. The server
    /// discards all changes if the function fails.
    pub(crate) fn transaction<T>(
        &self,
        control: &Control,
        run: impl FnOnce(&mut Transaction<'_>) -> Result<T, Error>,
    ) -> Result<T, Error> {
        let (steps, receiver) = mpsc::channel(1);
        let mut transaction = Transaction {
            pending: self.send(Task::Transaction(receiver))?,
            steps,
            control,
            count: 0,
            is_over: false,
        };
        let result = run(&mut transaction).and_then(|value| {
            transaction.order(Step::Commit)?;
            Ok(value)
        });
        let Transaction {
            mut pending,
            steps,
            is_over,
            ..
        } = transaction;
        drop(steps);
        if !is_over {
            // Waits until the server discarded the changes, or until the end of
            // the task.
            while pending.next(&Control::default()).is_ok() {}
        }
        result
    }

    /// Explains how the server would run a statement. The statement does not
    /// run, so this function also accepts changes in a protected connection. The
    /// server then rejects the changes of functions that it calls for the plan.
    ///
    /// # Errors
    ///
    /// Returns an error if the server cannot explain the statement. Returns
    /// [`Error::Protected`] for a change in a protected connection to MySQL or
    /// MariaDB, because these servers need the permission for a plan. Returns
    /// [`Error::SettingsLost`] after a new connection, as [`Self::run`] does.
    pub fn explain(&self, text: &str, control: &Control) -> Result<String, Error> {
        let answer = self.send(Task::Explain(text.to_owned()))?.answer(control)?;
        Ok(answer.lines())
    }

    /// Reads all rows of a statement of this crate.
    pub(crate) fn fetch(&self, text: String, control: &Control) -> Result<Answer, Error> {
        self.send(Task::Fetch(text))?.answer(control)
    }

    /// Reads the rows of a table with a statement of this crate, and returns all
    /// rows. The caller limits the number of rows in the statement.
    pub(crate) fn read(
        &self,
        text: String,
        control: &Control,
    ) -> Result<(Answer, Duration), Error> {
        let mut answer = Answer::default();
        let on_event = &mut |event| match event {
            Event::Columns(columns) => answer.columns = columns.to_vec(),
            Event::Rows(rows) => answer.rows.extend(rows),
            _ => {}
        };
        let statement = Statement::read(text);
        let outcome = self.run_from(Origin::App, &statement, usize::MAX, control, on_event)?;
        Ok((answer, outcome.elapsed))
    }

    fn send(&self, task: Task) -> Result<Pending, Error> {
        let token = self.shutdown.child_token();
        let claim = Claim::default();
        let (sender, updates) = updates();
        self.worker
            .requests
            .send(Request {
                task,
                token: token.clone(),
                claim: claim.clone(),
                updates: sender,
            })
            .map_err(|_| Error::Closed)?;
        Ok(Pending {
            worker: self.worker.clone(),
            token,
            claim,
            updates,
        })
    }
}

/// An open transaction of this crate.
pub(crate) struct Transaction<'a> {
    pending: Pending,
    steps: mpsc::Sender<Step>,
    control: &'a Control,
    /// The number of changes that succeeded.
    count: usize,
    /// Whether the worker ended the transaction.
    is_over: bool,
}

impl Transaction<'_> {
    /// Runs a change, and checks the number of its rows.
    pub fn change(&mut self, change: Change) -> Result<(), Error> {
        self.change_returning(change.text, change.expected_rows)
            .map(drop)
    }

    /// Runs a change that also returns rows.
    pub fn change_returning(
        &mut self,
        text: String,
        expected: Option<u64>,
    ) -> Result<Answer, Error> {
        let answer = self.run(Statement::write(text))?;
        let actual = answer.affected.unwrap_or(0);
        if let Some(expected) = expected
            && actual != expected
        {
            return Err(Error::UnexpectedRowCount {
                index: self.count,
                expected,
                actual,
            });
        }
        self.count += 1;
        Ok(answer)
    }

    /// Reads rows. The result contains the changes of the transaction.
    pub fn read(&mut self, text: String) -> Result<Answer, Error> {
        self.run(Statement::read(text))
    }

    fn run(&mut self, statement: Statement) -> Result<Answer, Error> {
        match self.order(Step::Run(statement))? {
            Update::Fetched(answer) => Ok(answer),
            _ => Err(Error::Closed),
        }
    }

    /// Gives an order to the worker, and waits for the answer.
    fn order(&mut self, step: Step) -> Result<Update, Error> {
        // The worker already sent its error if it takes no more orders.
        let _ = self.steps.try_send(step);
        let result = self.pending.next(self.control);
        self.is_over = result.is_err();
        result
    }
}

/// The access to more rows of a result. The server closes the result when this
/// value is dropped.
#[derive(Debug)]
pub struct Cursor {
    pending: Pending,
    more: mpsc::Sender<usize>,
}

impl Cursor {
    /// Reads up to `limit` more rows. See [`Session::run`].
    ///
    /// # Errors
    ///
    /// Returns [`Error::ResultClosed`] if the server closed the result. See
    /// [`Session::run`] for the other errors.
    pub fn more(
        self,
        limit: usize,
        control: &Control,
        on_event: &mut dyn FnMut(Event),
    ) -> Result<Outcome, Error> {
        self.more.try_send(limit).map_err(|_| Error::ResultClosed)?;
        match self.pending.follow(self.more, control, on_event) {
            // The worker closed the result at the same time.
            Err(Error::Closed) => Err(Error::ResultClosed),
            result => result,
        }
    }
}

/// A task that a worker runs.
#[derive(Debug)]
struct Pending {
    worker: Worker,
    token: CancellationToken,
    claim: Claim,
    updates: mpsc::Receiver<Update>,
}

impl Pending {
    /// Waits for the next update. Passes the cancellation to the worker.
    fn next(&mut self, control: &Control) -> Result<Update, Error> {
        loop {
            let is_canceled = self.token.is_cancelled();
            let update = self.worker.runtime.block_on(async {
                select! {
                    biased;
                    () = control.canceled(), if !is_canceled => ControlFlow::Continue(()),
                    update = self.updates.recv() => ControlFlow::Break(update),
                }
            });
            match update {
                ControlFlow::Continue(()) => {
                    self.token.cancel();
                    if self.claim.take() {
                        // Another statement still runs in this session.
                        return Err(Error::Canceled);
                    }
                }
                ControlFlow::Break(Some(Update::Failed(error))) => return Err(error),
                ControlFlow::Break(Some(update)) => return Ok(update),
                ControlFlow::Break(None) => return Err(Error::Closed),
            }
        }
    }

    /// Waits for the end of a task without a result.
    fn finish(&mut self, control: &Control) -> Result<(), Error> {
        self.next(control).map(drop)
    }

    /// Waits for all rows of a statement of this crate.
    fn answer(&mut self, control: &Control) -> Result<Answer, Error> {
        match self.next(control)? {
            Update::Fetched(answer) => Ok(answer),
            _ => Ok(Answer::default()),
        }
    }

    /// Passes the events to the user until the result ends or pauses.
    fn follow(
        mut self,
        more: mpsc::Sender<usize>,
        control: &Control,
        on_event: &mut dyn FnMut(Event),
    ) -> Result<Outcome, Error> {
        loop {
            match self.next(control)? {
                Update::Event(event) => on_event(event),
                Update::Paused(elapsed) => {
                    return Ok(Outcome {
                        elapsed,
                        rest: Some(Cursor {
                            pending: self,
                            more,
                        }),
                    });
                }
                Update::Finished(elapsed) => {
                    return Ok(Outcome {
                        elapsed,
                        rest: None,
                    });
                }
                Update::Fetched(_) | Update::Failed(_) => {}
            }
        }
    }
}
