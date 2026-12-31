//! Ends a running command after a cancellation.

use std::{
    cell::Cell,
    pin::{Pin, pin},
    time::Duration,
};

use redis::Value;
use tokio::{
    select,
    time::{sleep, timeout},
};
use tokio_util::sync::CancellationToken;

use super::{
    hub::Hub,
    wire::{Wire, command, convert},
};
use crate::{Error, link::CANCEL_TIMEOUT};

/// The time for the answer of a command that ended at the same moment as the cancellation.
const SETTLE_TIME: Duration = Duration::from_millis(100);
/// The time for the answer of the request that ends a command, after the answer of the
/// command.
const CONFIRM_TIME: Duration = Duration::from_secs(5);
/// Why Yorozu does not know whether the request or the command itself caused the answer.
const UNCLEAR: &str = "The server did not confirm how the command ended.";
/// The database for the second connection. A server that runs a script rejects the
/// selection of another one.
const DEFAULT_DATABASE: u32 = 0;
/// The code of a server without a running script.
const NOT_BUSY: &str = "NOTBUSY";
/// The code for a script that already changed something.
const UNKILLABLE: &str = "UNKILLABLE";
/// The code of a waiting command that the server ended with an error.
const UNBLOCKED: &str = "UNBLOCKED";
/// A part of the text of an ended script.
const KILLED: &str = "killed by user";

/// How a cancellation ends a command.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Kind {
    /// The command can wait for another user. No other command runs for a long time and
    /// can end early.
    Waiting,
    Script,
    Function,
}

impl Kind {
    /// Returns the kind of a command by its name.
    pub fn of(name: &[u8]) -> Self {
        let name = name.to_ascii_lowercase();
        if name.starts_with(b"eval") {
            Self::Script
        } else if name.starts_with(b"fcall") {
            Self::Function
        } else {
            Self::Waiting
        }
    }
}

/// How a command ended after a cancellation.
#[derive(Debug, PartialEq)]
pub(super) enum End {
    /// The server stopped the command, and the command changed nothing.
    Stopped,
    /// The command ended by itself.
    Answered(Vec<Value>),
}

/// The answers of a running command.
pub(super) type Running<'a> = Pin<Box<dyn Future<Output = Result<Vec<Value>, Error>> + 'a>>;

/// The command or the transaction to end.
#[derive(Clone, Copy, Debug)]
pub(super) struct Task {
    pub kind: Kind,
    pub is_reading: bool,
    pub is_transaction: bool,
}

/// Ends a command or a transaction, and waits for its answer.
pub(super) fn stop(hub: &Hub, wire: &Wire, task: Task, running: Running<'_>) -> Result<End, Error> {
    let mut result = None;
    hub.finish(CANCEL_TIMEOUT, async {
        let is_requested = Cell::new(false);
        let interruption = interrupt(hub, wire, task.kind, &is_requested);
        result = Some(settle(running, interruption, &is_requested, task).await);
    });
    result.unwrap_or_else(|| Err(failed("The server did not end the command in time.")))
}

/// Waits for the answer of the command and for the answer of the request that ends it.
/// `is_requested` tells whether the request is on its way.
///
/// The answers use two connections, so the one of the command can arrive first although
/// the request caused it.
async fn settle(
    mut running: Running<'_>,
    interruption: impl Future<Output = Result<bool, Error>>,
    is_requested: &Cell<bool>,
    task: Task,
) -> Result<End, Error> {
    let mut interruption = pin!(interruption);
    let answers = select! {
        biased;
        answers = &mut running => answers?,
        is_ended = &mut interruption => {
            let is_ended = is_ended?;
            return Ok(end(running.await?, is_ended, task));
        }
    };
    if !is_requested.get() {
        return Ok(End::Answered(answers));
    }
    match timeout(CONFIRM_TIME, interruption).await {
        Ok(Ok(is_ended)) => Ok(end(answers, is_ended, task)),
        // Only a waiting command gives an empty answer in both cases.
        _ if task.kind == Kind::Waiting && answers == [Value::Nil] => {
            if task.is_reading {
                Ok(End::Stopped)
            } else {
                Err(Error::Incomplete(UNCLEAR.to_owned()))
            }
        }
        _ => Ok(end(answers, false, task)),
    }
}

/// Returns how a command ended. `is_ended` is `true` if the server confirmed the end of a
/// waiting command.
fn end(answers: Vec<Value>, is_ended: bool, task: Task) -> End {
    // The end of a script does not end its transaction. The server performed the other
    // commands, and the answer of `EXEC` contains their results.
    let is_performed = task.is_transaction && matches!(answers.last(), Some(Value::Array(_)));
    if !is_performed && (is_ended || answers.iter().any(is_interrupted)) {
        End::Stopped
    } else {
        End::Answered(answers)
    }
}

/// Asks the server to end the command of another connection. Returns whether the server
/// confirmed that the command only waited. Sets `is_requested` before the request.
async fn interrupt(
    hub: &Hub,
    wire: &Wire,
    kind: Kind,
    is_requested: &Cell<bool>,
) -> Result<bool, Error> {
    // A server does not answer while a script runs, until the script needs too much time.
    let other = hub
        .open(DEFAULT_DATABASE, &CancellationToken::new())
        .await
        .map_err(|error| failed(&error.to_string()))?;
    // The server handled the command before the sign-in, so its answer can be on its way.
    sleep(SETTLE_TIME).await;
    let request = match kind {
        Kind::Script => command(["SCRIPT", "KILL"]),
        Kind::Function => command(["FUNCTION", "KILL"]),
        Kind::Waiting => {
            // An address can have several servers, and each of them counts by itself.
            let is_same = wire.server.is_some() && wire.server == other.server;
            let Some(id) = wire.id.filter(|_| is_same) else {
                return Err(failed(
                    "Yorozu could not confirm that a new connection reaches the same server.",
                ));
            };
            command(["CLIENT", "UNBLOCK", &id.to_string()])
        }
    };
    is_requested.set(true);
    let answer = other.request(&request).await;
    match answer.map_err(|error| failed(&error.to_string()))? {
        Value::ServerError(error) if error.code() == NOT_BUSY => Ok(false),
        Value::ServerError(error) if error.code() == UNKILLABLE => Err(failed(
            "The script already changed data, so the server cannot stop it.",
        )),
        Value::ServerError(error) => Err(failed(&convert(&error).to_string())),
        answer => Ok(kind == Kind::Waiting && answer == Value::Int(1)),
    }
}

fn failed(reason: &str) -> Error {
    Error::CancelFailed(reason.to_owned())
}

/// Returns whether an answer is the error of a script or a command that the server ended.
fn is_interrupted(answer: &Value) -> bool {
    match answer {
        Value::ServerError(error) => {
            error.code() == UNBLOCKED || error.details().is_some_and(|text| text.contains(KILLED))
        }
        Value::Array(answers) => answers.iter().any(is_interrupted),
        _ => false,
    }
}

#[cfg(test)]
mod tests;
