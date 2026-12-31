//! Runs commands in a session of the server.

use std::sync::Arc;

use futures_util::StreamExt as _;
use mongodb::{
    ClientSession,
    bson::{Bson, Document, RawDocument},
    error::Error as DriverError,
    options::{RunCommandOptions, RunCursorCommandOptions, SelectionCriteria},
    raw_batch_cursor::{RawBatch, SessionRawBatchCursor},
};
use tokio_util::sync::CancellationToken;

use super::{access, failure, failure::Failure, link::Link, values};
use crate::{Error, store::Permit};

/// The commands with the option `readConcern`.
const HAS_READ_CONCERN: [&str; 4] = ["aggregate", "count", "distinct", "find"];
/// The commands with the option `writeConcern`. An aggregation has it only if it changes
/// something.
const HAS_WRITE_CONCERN: [&str; 12] = [
    "aggregate",
    "collMod",
    "create",
    "createIndexes",
    "delete",
    "drop",
    "dropDatabase",
    "dropIndexes",
    "findAndModify",
    "insert",
    "renameCollection",
    "update",
];

/// A session, and the rules for its commands. The server can end the work of the session
/// alone, see [`Link::kill`].
pub(super) struct Channel {
    pub link: Arc<Link>,
    /// Ends the work before the next command.
    pub stop: CancellationToken,
    session: ClientSession,
    /// Without a permit, the channel sends only commands that are certain to read.
    permit: Option<Permit>,
    is_in_transaction: bool,
    has_changed: bool,
}

/// An open cursor of the server. The server closes it after the value is dropped.
#[derive(Debug)]
pub(super) struct Cursor(SessionRawBatchCursor);

impl Channel {
    /// Opens a session.
    pub async fn open(link: Arc<Link>, permit: Option<Permit>) -> Result<Self, Error> {
        let session = link.client.start_session().causal_consistency(false).await;
        let session = session.map_err(|error| failure::from_driver(&error).error)?;
        Ok(Self {
            link,
            stop: CancellationToken::new(),
            session,
            permit,
            is_in_transaction: false,
            has_changed: false,
        })
    }

    /// Returns the identifier of the session.
    pub fn id(&self) -> Document {
        self.session.id().clone()
    }

    /// Runs a command, and returns the answer of the server.
    pub async fn run(&mut self, database: &str, command: Document) -> Result<Document, Failure> {
        let (command, readers) = self.prepare(command)?;
        let is_change = !access::reads_only(&command);
        let mut options = RunCommandOptions::default();
        options.selection_criteria = readers;
        let database = self.link.client.database(database);
        let request = database.run_command(command).with_options(options);
        let answer = match request.session(&mut self.session).await {
            Ok(answer) => answer,
            Err(error) => return Err(self.failure(&error)),
        };
        if is_change {
            self.has_changed = true;
            if let Some(failure) = failure::in_answer(&answer) {
                return Err(self.refine(failure));
            }
        }
        Ok(answer)
    }

    /// Runs a command that returns a cursor. `batch` is the number of documents of each
    /// answer after the first one.
    pub async fn read(
        &mut self,
        database: &str,
        command: Document,
        batch: u32,
    ) -> Result<Cursor, Failure> {
        let (command, readers) = self.prepare(command)?;
        let is_change = !access::reads_only(&command);
        let mut options = RunCursorCommandOptions::default();
        options.selection_criteria = readers;
        options.batch_size = Some(batch);
        let database = self.link.client.database(database);
        let request = database.run_cursor_command(command).with_options(options);
        match request.session(&mut self.session).batch().await {
            Ok(cursor) => {
                self.has_changed |= is_change;
                Ok(Cursor(cursor))
            }
            Err(error) => Err(self.failure(&error)),
        }
    }

    /// Returns the next documents of a cursor, or `None` after the last ones.
    pub async fn next(&mut self, cursor: &mut Cursor) -> Result<Option<RawBatch>, Failure> {
        if self.stop.is_cancelled() {
            return Err(Error::Canceled.into());
        }
        let batch = cursor.0.stream(&mut self.session).next().await.transpose();
        batch.map_err(|error| self.failure(&error))
    }

    /// Runs a command that returns a cursor, and reads all documents. The caller knows
    /// that the result is small.
    pub async fn all(
        &mut self,
        database: &str,
        command: Document,
        batch: u32,
    ) -> Result<Vec<Document>, Failure> {
        let mut cursor = self.read(database, command, batch).await?;
        let mut documents = Vec::new();
        while let Some(batch) = self.next(&mut cursor).await? {
            for document in documents_of(&batch)? {
                let document = Document::try_from(document?).map_err(values::damaged)?;
                documents.push(document);
            }
        }
        Ok(documents)
    }

    /// Starts a transaction.
    pub async fn begin(&mut self) -> Result<(), Failure> {
        let begin = self.session.start_transaction().await;
        begin.map_err(|error| self.failure(&error))?;
        self.is_in_transaction = true;
        Ok(())
    }

    /// Saves the changes of the transaction.
    pub async fn commit(&mut self) -> Result<(), Failure> {
        self.is_in_transaction = false;
        let commit = self.session.commit_transaction().await;
        commit.map_err(|error| {
            let mut failure = self.failure(&error);
            // The driver repeated the request, but no server confirmed the end.
            let is_unknown =
                error.contains_label(mongodb::error::UNKNOWN_TRANSACTION_COMMIT_RESULT);
            if is_unknown || matches!(failure.error, Error::ConnectionLost(_)) {
                failure.error = Error::CommitUnknown;
            }
            failure
        })
    }

    /// Discards the changes of the transaction.
    pub async fn abort(&mut self) {
        self.is_in_transaction = false;
        if let Err(error) = self.session.abort_transaction().await {
            // The server discards the transaction after a time limit.
            log::warn!("Cannot discard a transaction: {error}");
        }
    }

    /// Checks the rules, and adds the guarantees that the options of the connection say.
    fn prepare(
        &self,
        mut command: Document,
    ) -> Result<(Document, Option<SelectionCriteria>), Failure> {
        if self.stop.is_cancelled() {
            return Err(Error::Canceled.into());
        }
        let is_change = !access::reads_only(&command);
        if is_change && self.permit.is_none() {
            return Err(Error::Protected.into());
        }
        // A transaction has its own guarantees, and it uses the primary server.
        if self.is_in_transaction {
            return Ok((command, None));
        }
        let (field, names, concern): (_, &[&str], &Option<Bson>) = match is_change {
            true => ("writeConcern", &HAS_WRITE_CONCERN, &self.link.write_concern),
            false => ("readConcern", &HAS_READ_CONCERN, &self.link.read_concern),
        };
        let name = command
            .keys()
            .next()
            .map(String::as_str)
            .unwrap_or_default();
        if let Some(concern) = concern
            && names.contains(&name)
            && !command.contains_key(field)
        {
            command.insert(field, concern.clone());
        }
        let readers = match is_change {
            true => None,
            false => self.link.readers.clone(),
        };
        Ok((command, readers))
    }

    fn failure(&self, error: &DriverError) -> Failure {
        self.refine(failure::from_driver(error))
    }

    /// Adds the knowledge of the session to an error.
    fn refine(&self, mut failure: Failure) -> Failure {
        // The server ended the work because Yorozu asked for the end.
        let is_ended = self.stop.is_cancelled() && matches!(failure.error, Error::Server(_));
        failure.error = match is_ended && failure.changed == 0 {
            true => Error::Canceled,
            false => self.link.explain(failure.error),
        };
        failure.is_unsent &= !self.has_changed;
        failure
    }
}

/// Returns the documents of an answer.
pub(super) fn documents_of(
    batch: &RawBatch,
) -> Result<impl Iterator<Item = Result<&RawDocument, Error>>, Error> {
    let documents = batch.doc_slices().map_err(values::damaged)?;
    Ok(documents.into_iter().map(|document| {
        let document = document.map_err(values::damaged)?;
        let document = document.as_document();
        document.ok_or_else(|| values::damaged("The server sent another value."))
    }))
}

/// Returns whether the server closed the cursor after it sent the documents.
pub(super) fn is_last(batch: &RawBatch) -> bool {
    let cursor = batch.as_raw_document().get_document("cursor");
    cursor
        .and_then(|cursor| cursor.get_i64("id"))
        .is_ok_and(|id| id == 0)
}
