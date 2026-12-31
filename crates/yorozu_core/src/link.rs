//! One physical connection to a database, and the consumer of its results.

use std::{ops::ControlFlow, sync::Arc, time::Duration};

use secrecy::SecretString;
use tokio_util::sync::CancellationToken;

use crate::{
    Access, Column, Engine, Error, Event, Notice, Row, ServerInfo, Value, connection::Connector,
    worker::Sender,
};

/// The time that a server can take to confirm a cancellation.
pub(crate) const CANCEL_TIMEOUT: Duration = Duration::from_secs(10);

/// A statement, and the rules for its execution.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Work<'a> {
    pub text: &'a str,
    pub access: Access,
    /// Whether the server must reject changes. The link then runs the statement
    /// in a transaction that cannot change data.
    pub is_read_only: bool,
}

impl<'a> Work<'a> {
    /// A statement of this crate that reads data.
    pub fn read(text: &'a str) -> Self {
        Self {
            text,
            access: Access::Read,
            is_read_only: false,
        }
    }

    /// A statement of this crate that changes data or the transaction.
    pub fn write(text: &'a str) -> Self {
        Self {
            access: Access::Write,
            ..Self::read(text)
        }
    }
}

/// One physical connection. A worker thread owns it.
///
/// A method returns [`Error::ConnectionLost`] or [`Error::CancelFailed`] if the
/// connection is not usable any more.
pub(crate) trait Link: Sized {
    /// The kind of the database.
    const ENGINE: Engine;
    /// Whether [`Work::is_read_only`] also works in an open transaction.
    const GUARDS_OPEN_TRANSACTION: bool = false;

    /// Signs in. The caller limits the time.
    async fn connect(
        connector: &Arc<Connector>,
        password: Option<&SecretString>,
        token: &CancellationToken,
    ) -> Result<Self, Error>;

    /// Describes the server.
    fn info(&self) -> ServerInfo;

    /// Runs a statement. If `token` is canceled, the statement ends on the
    /// server before this method returns.
    async fn run(
        &mut self,
        work: &Work<'_>,
        sink: &mut Sink<'_, '_>,
        token: &CancellationToken,
    ) -> Result<(), Error>;

    /// Returns how the server would run the statement of the work, without running
    /// it. The server can call a function of the statement to find a plan, so the
    /// rules of the work also apply here.
    async fn explain(
        &mut self,
        work: &Work<'_>,
        token: &CancellationToken,
    ) -> Result<String, Error>;

    /// Checks whether the server answers.
    async fn ping(&mut self) -> Result<(), Error>;

    /// Returns whether a transaction of the user is open.
    fn is_in_transaction(&self) -> bool;

    /// Says goodbye to the server.
    async fn close(self);

    /// Runs a statement of this crate, and returns all rows.
    async fn fetch(&mut self, work: &Work<'_>, token: &CancellationToken) -> Result<Answer, Error> {
        let mut answer = Answer::default();
        self.run(work, &mut Sink::Collect(&mut answer), token)
            .await?;
        Ok(answer)
    }
}

/// The complete result of a statement.
#[derive(Clone, Debug, Default)]
pub(crate) struct Answer {
    pub columns: Vec<Column>,
    pub rows: Vec<Row>,
    pub affected: Option<u64>,
}

impl Answer {
    /// Joins the first column of all rows with line breaks.
    pub fn lines(&self) -> String {
        let lines: Vec<String> = self
            .rows
            .iter()
            .filter_map(|row| row.first().map(Value::to_string))
            .collect();
        lines.join("\n")
    }
}

/// Receives the result of a statement.
pub(crate) enum Sink<'a, 'b> {
    /// Keeps everything. Only the last result of a statement stays.
    Collect(&'a mut Answer),
    /// Sends the parts to the user.
    Send(&'a mut Sender<'b>),
}

impl Sink<'_, '_> {
    /// Starts a result.
    pub async fn columns(&mut self, columns: Vec<Column>) {
        match self {
            Self::Collect(answer) => {
                answer.columns = columns;
                answer.rows.clear();
            }
            Self::Send(sender) => sender.event(Event::Columns(columns.into())).await,
        }
    }

    /// Adds a row. Can wait until the user needs the row. The link must end the
    /// statement if the user needs no more rows.
    pub async fn row(&mut self, row: Row) -> ControlFlow<()> {
        match self {
            Self::Collect(answer) => {
                answer.rows.push(row);
                ControlFlow::Continue(())
            }
            Self::Send(sender) => sender.row(row).await,
        }
    }

    /// Reports the number of rows that the statement changed.
    pub async fn affected(&mut self, count: u64) {
        match self {
            Self::Collect(answer) => answer.affected = Some(count),
            Self::Send(sender) => sender.event(Event::Affected(count)).await,
        }
    }

    /// Reports a message of the server.
    pub async fn notice(&mut self, notice: Notice) {
        match self {
            Self::Collect(_) => {}
            Self::Send(sender) => sender.event(Event::Notice(notice)).await,
        }
    }

    /// Returns the number of rows until the next pause, plus the row that
    /// causes the pause. Returns `None` if there is no pause.
    pub fn wanted(&self) -> Option<usize> {
        match self {
            Self::Collect(_) => None,
            Self::Send(sender) => sender.wanted(),
        }
    }

    /// Returns whether the user already received a part of the result.
    pub fn has_output(&self) -> bool {
        match self {
            Self::Collect(_) => false,
            Self::Send(sender) => sender.has_output(),
        }
    }
}
