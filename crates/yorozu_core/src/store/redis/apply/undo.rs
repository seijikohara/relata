//! How to restore the state before a change.

use redis::Value;

use super::super::{read::document, reply::text};
use crate::{Data, KeyChange, KeyName};

/// How to undo a change.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum Undo {
    Change(KeyChange),
    /// Removes the stream entry whose identifier is the answer of a command.
    Entry {
        name: KeyName,
        command: usize,
    },
    /// Replaces a JSON document. `before` is the command that reads the document after the
    /// change, because the server can write its numbers in another form.
    Document {
        name: KeyName,
        before: usize,
        after: Document,
    },
    Impossible,
}

/// A JSON document that an undo restores.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum Document {
    Known(Data),
    /// The answer of a command contains the document.
    Stored(usize),
}

impl Undo {
    /// Creates the change that restores the state, or `None` if no change can do it.
    /// `answers` are the answers of the commands in the transaction.
    pub fn change(self, answers: &[Value]) -> Option<KeyChange> {
        let stored = |command: usize| document(answers.get(command)?).ok();
        match self {
            Self::Change(change) => Some(change),
            Self::Entry { name, command } => Some(KeyChange::RemoveEntry {
                name,
                id: text(answers.get(command)?)?,
            }),
            Self::Document {
                name,
                before,
                after,
            } => Some(KeyChange::SetJson {
                name,
                before: stored(before)?,
                after: match after {
                    Document::Known(document) => document,
                    Document::Stored(command) => stored(command)?,
                },
            }),
            Self::Impossible => None,
        }
    }
}
