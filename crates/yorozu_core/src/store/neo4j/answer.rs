//! Reads the answers of the Query API.

use std::{fmt, ops::Range, sync::Arc};

use serde::Deserialize;
use serde_json::Value as Json;
use yorozu_sql::mask_addresses;

use super::value::read;
use crate::{Data, Error, ServerError};

/// The codes of a rejected sign-in. Other codes of the same group concern the privileges
/// of a user who signed in.
const SIGN_IN_CODES: [&str; 5] = [
    "Neo.ClientError.Security.AuthenticationRateLimit",
    "Neo.ClientError.Security.AuthorizationExpired",
    "Neo.ClientError.Security.CredentialsExpired",
    "Neo.ClientError.Security.TokenExpired",
    "Neo.ClientError.Security.Unauthorized",
];
/// The codes of a transaction that a user ended with `TERMINATE TRANSACTIONS`. The server
/// uses the second one for a statement that waited for another transaction.
const STOP_CODES: [&str; 2] = [
    "Neo.ClientError.Transaction.Terminated",
    "Neo.ClientError.Transaction.LockClientStopped",
];
/// The severity of a notification that the user has to see.
const WARNING: &str = "WARNING";
/// The nesting of the list with the rows, in `{"data": {"values": [`.
const ROWS_DEPTH: usize = 3;

/// Separates the rows from the rest of an answer, so a large result needs little memory.
#[derive(Debug, Default)]
pub(super) struct Splitter {
    /// The answer without its rows.
    frame: Vec<u8>,
    /// The start of a row.
    row: Vec<u8>,
    depth: usize,
    is_in_text: bool,
    is_escaped: bool,
    /// Whether the object at the second level is the value of `data`.
    is_in_data: bool,
    is_in_rows: bool,
    fields: Option<Arc<[String]>>,
}

impl Splitter {
    /// Adds a part of the answer, and returns the complete rows.
    pub fn push(&mut self, chunk: &[u8]) -> Result<Vec<Vec<Data>>, Error> {
        let mut rows = Vec::new();
        for &byte in chunk {
            let is_between_rows = self.is_in_rows && self.depth == ROWS_DEPTH;
            if self.is_in_text {
                self.is_in_text = self.is_escaped || byte != b'"';
                self.is_escaped = byte == b'\\' && !self.is_escaped;
            } else {
                match byte {
                    b'"' => self.is_in_text = true,
                    b'{' | b'[' => {
                        self.open(byte)?;
                        if is_between_rows {
                            self.row.clear();
                        }
                    }
                    b'}' | b']' => {
                        self.depth = self.depth.saturating_sub(1);
                        if is_between_rows {
                            self.is_in_rows = false;
                        }
                    }
                    // The frame needs no commas between the missing rows.
                    _ if is_between_rows => continue,
                    _ => {}
                }
            }
            if self.is_in_rows && (self.depth > ROWS_DEPTH || !self.row.is_empty()) {
                self.row.push(byte);
                if self.depth == ROWS_DEPTH {
                    let row: Vec<Json> = serde_json::from_slice(&self.row).map_err(unreadable)?;
                    rows.push(row.into_iter().map(read).collect());
                    self.row.clear();
                }
            } else {
                self.frame.push(byte);
            }
        }
        Ok(rows)
    }

    fn open(&mut self, byte: u8) -> Result<(), Error> {
        self.depth += 1;
        if byte == b'{' && self.depth == 2 {
            self.is_in_data = self.follows("\"data\"");
        }
        if byte == b'[' && self.depth == ROWS_DEPTH && self.is_in_data && self.follows("\"values\"")
        {
            self.is_in_rows = true;
            let start = [&self.frame, &b"[]}}"[..]].concat();
            let start: Summary = serde_json::from_slice(&start).map_err(unreadable)?;
            self.fields = Some(start.data.unwrap_or_default().fields.into());
        }
        Ok(())
    }

    /// Returns whether the frame ends with a name and a colon.
    fn follows(&self, name: &str) -> bool {
        let frame = self.frame.trim_ascii_end().strip_suffix(b":");
        frame.is_some_and(|frame| frame.trim_ascii_end().ends_with(name.as_bytes()))
    }

    /// Returns the names of the columns, after the first part of the answer.
    pub fn fields(&self) -> Option<Arc<[String]>> {
        self.fields.clone()
    }

    /// Reads the rest of the answer after the last part.
    pub fn finish(self) -> Result<Summary, Error> {
        Summary::read(&self.frame)
    }
}

fn unreadable(error: serde_json::Error) -> Error {
    Error::NotPossible(format!(
        "Yorozu cannot read the answer of the server: {error}."
    ))
}

/// An answer without its rows.
#[derive(Debug, Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub(super) struct Summary {
    data: Option<Header>,
    pub counters: Option<Counters>,
    notifications: Vec<Notification>,
    query_plan: Option<Json>,
    profiled_query_plan: Option<Json>,
    pub bookmarks: Option<Vec<String>>,
    pub transaction: Option<Transaction>,
    pub errors: Vec<Problem>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct Header {
    fields: Vec<String>,
}

/// A transaction that stays open.
#[derive(Debug, Deserialize)]
pub(super) struct Transaction {
    pub id: String,
}

#[derive(Debug, Deserialize)]
struct Notification {
    title: String,
    description: String,
    severity: String,
}

/// An error of the server.
#[derive(Clone, Debug, Deserialize)]
pub(super) struct Problem {
    pub code: String,
    pub message: String,
}

/// A number with its noun for one and for more.
type Count = (u64, &'static str, &'static str);

/// The number of the changes of a statement.
#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub(super) struct Counters {
    nodes_created: u64,
    nodes_deleted: u64,
    relationships_created: u64,
    relationships_deleted: u64,
    properties_set: u64,
    labels_added: u64,
    labels_removed: u64,
    indexes_added: u64,
    indexes_removed: u64,
    constraints_added: u64,
    constraints_removed: u64,
    system_updates: u64,
}

impl Summary {
    pub fn read(text: &[u8]) -> Result<Self, Error> {
        serde_json::from_slice(text).map_err(unreadable)
    }

    /// Returns the plan of `EXPLAIN` or of `PROFILE`.
    pub fn plan(&mut self) -> Option<Data> {
        let plan = self.profiled_query_plan.take().or(self.query_plan.take())?;
        Some(read(plan))
    }

    /// Returns the texts of the warnings.
    pub fn warnings(&self) -> impl Iterator<Item = String> {
        let warnings = self
            .notifications
            .iter()
            .filter(|item| item.severity == WARNING);
        warnings.map(|item| {
            let title = item.title.trim_end_matches('.');
            mask_addresses(&format!("{title}. {}", item.description))
        })
    }
}

impl Problem {
    /// Converts the error. `origin` is the part of the sent text that the user wrote.
    pub fn explain(&self, sent: &str, origin: &Range<usize>) -> Error {
        let (message, offset) = split_position(&self.message);
        if SIGN_IN_CODES.contains(&self.code.as_str()) {
            return Error::Authentication(message.to_owned());
        }
        let before = offset.and_then(|offset| {
            let position = byte_position(sent, offset)?;
            let is_inside = origin.start <= position && position <= origin.end;
            is_inside.then(|| &sent[origin.start..position])
        });
        Error::Server(ServerError {
            code: self.code.clone(),
            // The server repeats the address of `LOAD CSV`.
            message: mask_addresses(message),
            detail: None,
            position: before.map(|text| text.chars().count()),
            line: before.map(|text| text.matches('\n').count()),
        })
    }
}

/// Returns whether the server confirms that it ended a transaction before its end.
pub(super) fn is_stop(error: &Error) -> bool {
    matches!(error, Error::Server(error) if STOP_CODES.contains(&error.code.as_str()))
}

/// Separates a position such as `(line 1, column 8 (offset: 7))` from a message. The
/// server repeats a part of the statement after it.
fn split_position(message: &str) -> (&str, Option<usize>) {
    let Some((text, position)) = message.split_once("(line ") else {
        return (message, None);
    };
    let offset = position
        .split_once("(offset: ")
        .and_then(|(_, rest)| rest.split_once(')'))
        .and_then(|(offset, _)| offset.parse().ok());
    match offset {
        Some(offset) => (text.trim_end(), Some(offset)),
        None => (message, None),
    }
}

/// Converts an offset of the server. It counts the units of UTF-16.
fn byte_position(text: &str, offset: usize) -> Option<usize> {
    let mut units = 0;
    let ends = text.char_indices().map(|(index, character)| {
        let start = units;
        units += character.len_utf16();
        (start, index)
    });
    let starts: Vec<(usize, usize)> = ends.collect();
    let end = (units, text.len());
    let mut all = starts.into_iter().chain([end]);
    all.find_map(|(start, index)| (start >= offset).then_some(index))
}

impl Counters {
    /// Returns whether the statement changed something.
    pub fn has_changes(&self) -> bool {
        self.system_updates > 0 || !self.sentences().is_empty()
    }

    fn sentences(&self) -> Vec<String> {
        let groups: [(&str, Vec<Count>); 5] = [
            (
                "Created",
                vec![
                    (self.nodes_created, "node", "nodes"),
                    (self.relationships_created, "relationship", "relationships"),
                    (self.indexes_added, "index", "indexes"),
                    (self.constraints_added, "constraint", "constraints"),
                ],
            ),
            (
                "Deleted",
                vec![
                    (self.nodes_deleted, "node", "nodes"),
                    (self.relationships_deleted, "relationship", "relationships"),
                    (self.indexes_removed, "index", "indexes"),
                    (self.constraints_removed, "constraint", "constraints"),
                ],
            ),
            ("Set", vec![(self.properties_set, "property", "properties")]),
            ("Added", vec![(self.labels_added, "label", "labels")]),
            ("Removed", vec![(self.labels_removed, "label", "labels")]),
        ];
        let sentences = groups.into_iter().filter_map(|(verb, parts)| {
            let parts: Vec<String> = parts
                .into_iter()
                .filter(|(count, ..)| *count > 0)
                .map(|(count, one, many)| plural(count, one, many))
                .collect();
            let list = match parts.as_slice() {
                [] => return None,
                [one] => one.clone(),
                [first, second] => format!("{first} and {second}"),
                [start @ .., last] => format!("{}, and {last}", start.join(", ")),
            };
            Some(format!("{verb} {list}."))
        });
        sentences.collect()
    }
}

impl fmt::Display for Counters {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        let sentences = self.sentences();
        if !sentences.is_empty() {
            formatter.write_str(&sentences.join(" "))
        } else if self.system_updates > 0 {
            formatter.write_str("The server performed the command.")
        } else {
            formatter.write_str("The statement changed nothing.")
        }
    }
}

/// Writes a number with its noun.
pub(super) fn plural(count: u64, one: &str, many: &str) -> String {
    format!("{count} {}", if count == 1 { one } else { many })
}

#[cfg(test)]
mod tests;
