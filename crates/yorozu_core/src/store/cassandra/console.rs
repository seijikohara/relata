//! Runs the statements of the user.
//!
//! 1. [`Sent`] prepares the text for the server.
//! 2. [`Read::command`] accepts a statement that only reads. Every other statement needs a
//!    [`Permit`].
//! 3. The connections of the keyspace send the same text, without another change.

mod answer;
mod cqlsh;
mod danger;
mod script;
mod secrets;
mod suggest;
mod words;

use std::{
    cell::Cell,
    ops::Range,
    time::{Duration, Instant},
};

use super::{
    CassandraStore, Console, Permit, Place, filter,
    request::{Read, Write},
    tokens::{TokenKind, tokens},
};
use crate::{
    Access, Control, Error, Reply, ServerError, Suggestions, SyntaxProblem,
    connection::lock,
    store::{Command, Language},
};
use answer::Results;
use script::{Sent, Words, selected};
use secrets::{Secrets, mask};
use suggest::Known;

pub(super) use script::reads;
pub(super) use suggest::Names;

const CANCELED: &str = "You canceled the statement after Yorozu sent it.";
const CLOSED: &str = "The connection was closed before the server answered.";
const EMPTY: &str = "The text has no statement.";
/// The server repeats a part of the statement in its explanation of a syntax error.
const HIDDEN_EXPLANATION: &str = "The server cannot read the statement at this position. Yorozu \
                                  hides the explanation of the server, because the statement \
                                  contains a password.";

/// The first words of the changes that keep every name.
const KEEPS_NAMES: [&str; 7] = [
    "begin", "delete", "grant", "insert", "revoke", "truncate", "update",
];

/// A statement for the server.
enum Request {
    Read(Read),
    Write(Write),
}

impl Console for CassandraStore {
    fn language(&self) -> Language {
        Language::Cql
    }

    fn plan(&self, text: &str, selection: Range<usize>) -> Vec<Command> {
        let tables = lock(&self.tables);
        let find = |keyspace: &str, name: &str| {
            let path = vec![keyspace.to_owned(), name.to_owned()];
            tables.get(&path).cloned()
        };
        let ranges = selected(text, selection).into_iter();
        let commands = ranges.map(|range| {
            let text = &text[range.clone()];
            Command {
                range,
                text: text.to_owned(),
                access: match reads(text) {
                    true => Access::Read,
                    false => Access::Write,
                },
                danger: danger::danger(text, find),
            }
        });
        commands.collect()
    }

    fn run(
        &self,
        command: &Command,
        place: Option<&Place>,
        limit: usize,
        permit: Option<Permit>,
        control: &Control,
        on_reply: &mut dyn FnMut(Reply),
    ) -> Result<Duration, Error> {
        // The text decides, because the caller can have changed the other fields.
        let sent = Sent::new(&command.text);
        let words = Words::new(&sent.text);
        if words.tokens.is_empty() {
            return Err(Error::NotPossible(EMPTY.to_owned()));
        }
        if let Some(refusal) = cqlsh::refusal(&words) {
            return Err(Error::NotPossible(refusal));
        }
        let request = match (Read::command(&sent.text), permit) {
            (Ok(read), _) => Request::Read(read),
            (Err(_), Some(permit)) => Request::Write(Write::new(&sent.text, permit)),
            (Err(error), None) => return Err(error),
        };
        let keyspace = self.keyspace(place);
        let mut results = Results::new(limit, on_reply);
        let is_waiting = Cell::new(false);
        let start = Instant::now();
        let result = self.api.run_in(keyspace, control, async |work| {
            let write = match &request {
                Request::Read(read) => return results.read(work, read).await,
                Request::Write(write) => write,
            };
            // A cancellation before the statement changes nothing.
            work.connect().await?;
            is_waiting.set(true);
            let answer = work.write(write).await;
            is_waiting.set(false);
            let answer = answer?;
            let result = results.add_last(&answer);
            // The server performed the statement, although its result is not readable.
            result.map_err(|error| Error::Incomplete(error.to_string()))
        });
        let time = start.elapsed();
        let secrets = Secrets::of(&command.text);
        match result {
            Ok(()) => {
                let is_change = matches!(request, Request::Write(_));
                if is_change {
                    self.forget(&words, keyspace);
                }
                results.finish(is_change, &secrets);
                Ok(time)
            }
            // Cassandra cannot stop a statement, so its result is unknown.
            Err(Error::Canceled) if is_waiting.get() => Err(Error::Incomplete(CANCELED.to_owned())),
            Err(Error::Closed) if is_waiting.get() => Err(Error::Incomplete(CLOSED.to_owned())),
            Err(error) => Err(explain(error, &sent, &command.text, &secrets)),
        }
    }

    fn changes_names(&self, command: &Command) -> bool {
        changes_names(&command.text)
    }

    fn suggest(&self, text: &str, offset: usize, place: Option<&Place>) -> Suggestions {
        let known = Known {
            names: &self.api.names,
            tables: &lock(&self.tables),
            keyspace: self.keyspace(place),
        };
        known.suggest(text, offset)
    }

    fn mask_secrets(&self, text: &str) -> String {
        mask(text)
    }
}

impl CassandraStore {
    /// Returns the keyspace for tables without a keyspace.
    fn keyspace<'a>(&'a self, place: Option<&'a Place>) -> Option<&'a str> {
        let place = place.map(Place::root).filter(|root| !root.is_empty());
        place.or(self.info.database.as_deref())
    }

    /// Forgets the descriptions of deleted tables. A new table can have the same name and
    /// another primary key.
    fn forget(&self, words: &Words<'_>, keyspace: Option<&str>) {
        if !words.is(0, "drop") {
            return;
        }
        let start = if words.is(1, "materialized") { 3 } else { 2 };
        let Some(dropped) = words.name(words.after_if(start)) else {
            return;
        };
        let keyspace = dropped.keyspace.as_deref().or(keyspace);
        let drops_keyspace = words.is_any(1, &["keyspace", "schema"]);
        let drops_table = words.is_any(1, &["table", "columnfamily", "materialized"]);
        lock(&self.tables).retain(|path, _| match path.as_slice() {
            [owner, _] if drops_keyspace => *owner != dropped.name,
            [owner, name] if drops_table => {
                Some(owner.as_str()) != keyspace || *name != dropped.name
            }
            _ => true,
        });
    }
}

/// Returns whether a text can change the list of the keyspaces and their tables. `CREATE`,
/// `ALTER`, and `DROP` do so. An unknown text counts, because nobody knows its effect.
fn changes_names(text: &str) -> bool {
    let is_complete = tokens(text)
        .iter()
        .all(|token| token.kind != TokenKind::Open);
    let is_one = selected(text, 0..text.len()).len() == 1;
    let keeps_names = reads(text) || Words::new(text).is_any(0, &KEEPS_NAMES);
    !(is_complete && is_one && keeps_names)
}

/// Explains why the server rejected a statement. A position in the sent text becomes a position
/// in the text of the user, and no explanation contains a password.
fn explain(error: Error, sent: &Sent, text: &str, secrets: &Secrets) -> Error {
    match error {
        Error::Server(error) => {
            if let Some((position, message)) = filter::locate(&sent.text, &error) {
                let message = match secrets.is_empty() {
                    true => message,
                    false => HIDDEN_EXPLANATION,
                };
                return Error::Syntax(SyntaxProblem {
                    message: message.to_owned(),
                    range: word_at(text, sent.position(position)),
                });
            }
            Error::Server(ServerError {
                message: secrets.hide(&error.message),
                detail: error.detail.map(|detail| secrets.hide(&detail)),
                ..error
            })
        }
        Error::Incomplete(reason) => Error::Incomplete(secrets.hide(&reason)),
        Error::ConnectionLost(reason) => Error::ConnectionLost(secrets.hide(&reason)),
        Error::NotPossible(reason) => Error::NotPossible(secrets.hide(&reason)),
        error => error,
    }
}

/// Returns the range from a position to the end of its word.
fn word_at(text: &str, position: usize) -> Range<usize> {
    let token = tokens(text)
        .into_iter()
        .find(|token| token.range.contains(&position));
    token.map_or(position..position, |token| position..token.range.end)
}

#[cfg(test)]
mod tests;
