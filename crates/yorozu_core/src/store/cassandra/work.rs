//! Sends the statements of one operation.

use std::{cell::Cell, sync::Arc, time::Duration};

use scylla::{
    cluster::metadata::ColumnType,
    response::{PagingState, PagingStateResponse, query_result::QueryRowsResult},
    statement::Statement,
    value::Row,
};
use tokio::time::timeout;
use tokio_util::sync::CancellationToken;

use super::{
    api::Api,
    failure::{self, Fault},
    link::Link,
    request::{Read, Write},
    value,
};
use crate::{Access, Data, Error, connection::lock};

/// The time for a read that settles a change. The user waits for the result of the change.
const SETTLE_LIMIT: Duration = Duration::from_secs(5);

/// The name and the type of a column of an answer.
pub(super) type Header = (String, ColumnType<'static>);

/// One operation of the user.
#[derive(Debug)]
pub(super) struct Work<'a> {
    pub api: &'a Api,
    /// Stops the password command and the start of the SSH tunnel.
    pub token: CancellationToken,
    /// The keyspace for tables without a keyspace.
    pub keyspace: Option<String>,
}

/// The answer to a statement.
#[derive(Debug)]
pub(super) struct Answer {
    /// `None` if the statement has no result.
    pub rows: Option<QueryRowsResult>,
    /// Where the next part of the rows starts.
    pub next: Option<PagingState>,
    /// What the server wants the user to know.
    pub warnings: Vec<String>,
}

impl Answer {
    /// Returns the columns. A statement without a result has none.
    pub fn header(&self) -> Vec<Header> {
        let Some(rows) = &self.rows else {
            return Vec::new();
        };
        let columns = rows.column_specs();
        let columns = columns.iter();
        columns
            .map(|column| (column.name().to_owned(), column.typ().clone().into_owned()))
            .collect()
    }

    /// Returns the values of the rows, in the order of the columns.
    pub fn values(&self) -> Result<Vec<Vec<Data>>, Error> {
        let Some(rows) = &self.rows else {
            return Ok(Vec::new());
        };
        let unreadable = |error: String| Fault::Unreadable(error).into_error(Access::Read);
        let content = rows
            .rows::<Row>()
            .map_err(|error| unreadable(error.to_string()))?;
        content
            .map(|row| {
                let row = row.map_err(|error| unreadable(error.to_string()))?;
                let values = row.columns.into_iter().zip(rows.column_specs().iter());
                let values = values.map(|(value, column)| value::read(value, column.typ()));
                Ok(values.collect())
            })
            .collect()
    }

    /// Returns the size of the values, in bytes.
    pub fn size(&self) -> usize {
        let rows = self.rows.as_ref();
        rows.map_or(0, QueryRowsResult::rows_bytes_size)
    }
}

impl Work<'_> {
    /// Returns all rows of a statement that only reads.
    pub async fn rows(&self, read: &Read) -> Result<Vec<Vec<Data>>, Error> {
        let mut rows = Vec::new();
        let mut start = None;
        loop {
            let answer = self.read(read, start).await?;
            rows.extend(answer.values()?);
            start = answer.next;
            if start.is_none() {
                if let Some(list) = read.list() {
                    self.api.names.learn(list, &rows);
                }
                return Ok(rows);
            }
        }
    }

    /// Returns the columns of a statement. The server does not run it.
    pub async fn header(&self, read: &Read) -> Result<Vec<Header>, Error> {
        let link = self.link(None).await?;
        let prepared = link.session.prepare(read.statement()).await;
        let prepared = prepared.map_err(|error| {
            Error::NotPossible(format!("The server did not describe the columns: {error}"))
        })?;
        let columns = prepared.get_current_result_set_col_specs();
        let columns = columns.get();
        let columns = columns.iter();
        Ok(columns
            .map(|column| (column.name().to_owned(), column.typ().clone().into_owned()))
            .collect())
    }

    /// Sends a statement that only reads. `start` is the value of [`Answer::next`]. After the
    /// loss of the connection, the statement starts one more time.
    pub async fn read(&self, read: &Read, start: Option<PagingState>) -> Result<Answer, Error> {
        let start = read.has_pages().then(|| start.unwrap_or_default());
        let link = self.link(None).await?;
        let reason = match self.send(&link, read.statement(), start.clone()).await {
            Err(Fault::NotSent(reason) | Fault::Lost(reason)) => reason,
            result => return result.map_err(|fault| fault.into_error(Access::Read)),
        };
        log::debug!("The statement starts again after the loss of the connection: {reason}");
        let link = self.link(Some(&link)).await?;
        self.send(&link, read.statement(), start)
            .await
            .map_err(|fault| fault.into_error(Access::Read))
    }

    /// Sends a statement that can change something. The statement starts again only if it did
    /// not reach the server.
    ///
    /// `is_sent` tells whether the server can have received the statement. The value is also
    /// correct after a cancellation, for example during the sign-in.
    pub async fn write(&self, write: &Write, is_sent: &Cell<bool>) -> Result<Answer, Error> {
        is_sent.set(false);
        let send = async |link: &Link| {
            is_sent.set(true);
            let start = PagingState::start();
            let result = self.send(link, write.statement(), Some(start)).await;
            is_sent.set(!matches!(result, Err(Fault::NotSent(_))));
            result
        };
        let link = self.link(None).await?;
        let result = match send(&link).await {
            Err(Fault::NotSent(reason)) => {
                log::debug!("The connection ended before the change: {reason}");
                send(&*self.link(Some(&link)).await?).await
            }
            result => result,
        };
        result.map_err(|fault| fault.into_error(Access::Write))
    }

    /// Lets the server complete or discard a change with an unknown result, so the next read
    /// shows the final state. The function needs a connection that still works. A failure has
    /// no effect, because the condition of a change also protects the row later.
    pub async fn settle(&self, row: &Read) {
        let Some(link) = lock(&self.api.links).get(self.keyspace.as_deref()) else {
            return;
        };
        let read = self.send(&link, row.statement(), Some(PagingState::start()));
        if !matches!(timeout(SETTLE_LIMIT, read).await, Ok(Ok(_))) {
            log::debug!("The server did not settle the result of the change");
        }
    }

    /// Sends a statement one time. `start` is `None` if the answer must not have pages.
    async fn send(
        &self,
        link: &Link,
        statement: Statement,
        start: Option<PagingState>,
    ) -> Result<Answer, Fault> {
        let session = &link.session;
        let result = match start {
            Some(start) => session.query_single_page(statement, &(), start).await,
            None => {
                let result = session.query_unpaged(statement, &()).await;
                result.map(|result| (result, PagingStateResponse::NoMorePages))
            }
        };
        let (result, next) = result.map_err(failure::classify)?;
        let warnings = result.warnings().map(str::to_owned).collect();
        let rows = match result.is_rows() {
            true => Some(result.into_rows_result().map_err(Fault::unreadable)?),
            false => None,
        };
        let next = match next {
            PagingStateResponse::HasMorePages { state } => Some(state),
            PagingStateResponse::NoMorePages => None,
        };
        Ok(Answer {
            rows,
            next,
            warnings,
        })
    }

    /// Returns the connections. Signs in if none exist, or if `failed` are the current ones.
    async fn link(&self, failed: Option<&Arc<Link>>) -> Result<Arc<Link>, Error> {
        let keyspace = self.keyspace.as_deref();
        let current = || {
            let link = lock(&self.api.links).get(keyspace);
            link.filter(|link| failed.is_none_or(|failed| !Arc::ptr_eq(link, failed)))
        };
        if let Some(link) = current() {
            return Ok(link);
        }
        let _guard = self.api.sign_in.lock().await;
        if let Some(link) = current() {
            return Ok(link);
        }
        let connector = &self.api.context.connector;
        // The driver connects to the port of an ended SSH tunnel again and again. Another
        // program can use the port later, and would receive the password.
        let keep = |port| lock(&self.api.links).keep(|link| link.port == port);
        let link = connector.sign_in_with(&self.token, async |password| {
            let server = connector.profile.server().ok_or(Error::Closed)?;
            keep(connector.address(server, &self.token)?.1);
            Link::connect(connector, keyspace, password, &self.token).await
        });
        let link = Arc::new(link.await?);
        // The tunnel can have started again during the sign-in.
        keep(link.port);
        lock(&self.api.links).insert(keyspace, link.clone());
        Ok(link)
    }
}
