//! Commands in the language of a database without SQL.

use std::{ops::Range, sync::Arc, time::Duration};

use super::{Permit, Place};
use crate::{Access, Control, Data, Error, Suggestions};

/// The language of a console.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Language {
    /// The commands of the MongoDB shell, such as `db.orders.find({ status: "open" })`.
    MongoShell,
    /// One Redis command in each line, such as `HGETALL user:1`.
    RedisCommands,
    /// Cypher with semicolons between the statements.
    Cypher,
    /// Requests with a method, a path, and a JSON body, such as `GET /orders/_search`.
    SearchRequests,
    /// Statements of PartiQL, and operations of the DynamoDB API with a JSON body, such as
    /// `DescribeTable {"TableName": "orders"}`.
    PartiQl,
    /// Statements of the Cassandra Query Language with semicolons between them.
    Cql,
}

/// A command that the user wants to run.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Command {
    /// The position in the text of the console, in bytes.
    pub range: Range<usize>,
    /// The text of the command.
    pub text: String,
    /// Whether the command changes something. An unknown command is a change.
    pub access: Access,
    /// What the command can destroy, as a sentence for a question before the command
    /// runs.
    pub danger: Option<String>,
}

/// A part of the result of a command.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Reply {
    /// The next documents.
    Documents(Vec<Data>),
    /// The next rows of a table.
    Rows {
        /// The names of the columns.
        columns: Arc<[String]>,
        /// The rows. Every row has a value for each column.
        rows: Vec<Vec<Data>>,
    },
    /// One value.
    Value(Data),
    /// A message for the user, such as `Deleted 3 documents.`
    Message(String),
    /// The result has more documents or rows than the limit.
    Truncated,
}

/// Runs the commands of the user.
pub trait Console: Send + Sync {
    /// Returns the language.
    fn language(&self) -> Language;

    /// Finds the commands that run for a selection.
    ///
    /// An empty selection is the position of the cursor, and gives the command at the
    /// position. Another selection gives the commands in the selected text.
    fn plan(&self, text: &str, selection: Range<usize>) -> Vec<Command>;

    /// Runs a command, and calls `on_reply` in the thread of the caller for each part of
    /// the result. Returns the time that the server and the network needed.
    ///
    /// `place` is the database for a command without a database. Without a `permit`, the
    /// command must not change anything: the implementation refuses a command that is not
    /// certain to read, and the server refuses changes if it has such a mode.
    ///
    /// # Errors
    ///
    /// Returns [`Error::Syntax`] with a position in the text of the command, or another
    /// error if the server rejects the command.
    fn run(
        &self,
        command: &Command,
        place: Option<&Place>,
        limit: usize,
        permit: Option<Permit>,
        control: &Control,
        on_reply: &mut dyn FnMut(Reply),
    ) -> Result<Duration, Error>;

    /// Returns how the server would run a command, or `None` if the language has no such
    /// function. The command does not run.
    ///
    /// # Errors
    ///
    /// Returns the same errors as [`Self::run`].
    fn explain(
        &self,
        command: &Command,
        place: Option<&Place>,
        control: &Control,
    ) -> Result<Option<Data>, Error> {
        let _ = (command, place, control);
        Ok(None)
    }

    /// Returns whether a command can create, rename, or remove a place. The app then reads the
    /// names again.
    ///
    /// By default, every change counts, because the first document can create its collection.
    fn changes_names(&self, command: &Command) -> bool {
        command.access == Access::Write
    }

    /// Suggests names for the position of the cursor in bytes. The function uses the names
    /// that the store read before, so it does not wait for the server.
    fn suggest(&self, text: &str, offset: usize, place: Option<&Place>) -> Suggestions;

    /// Returns the text for the history. A placeholder replaces each password.
    fn mask_secrets(&self, text: &str) -> String;
}
