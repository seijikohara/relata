//! Ends a running command after a cancellation.

use std::{pin::Pin, time::Duration};

use redis::Value;
use tokio::{select, time::sleep};
use tokio_util::sync::CancellationToken;

use super::{
    hub::Hub,
    wire::{Wire, command, convert},
};
use crate::{Error, link::CANCEL_TIMEOUT};

/// The time for the answer of a command that ended at the same moment as the cancellation.
const SETTLE_TIME: Duration = Duration::from_millis(100);
/// The database for the second connection. A server that runs a script rejects the
/// selection of another one.
const DEFAULT_DATABASE: u32 = 0;
/// The code of a server without a running script.
const NOT_BUSY: &str = "NOTBUSY";
/// The code for a script that already changed something.
const UNKILLABLE: &str = "UNKILLABLE";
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

/// Ends a command or a transaction, and waits for its answer.
pub(super) fn stop(
    hub: &Hub,
    wire: &Wire,
    kind: Kind,
    is_transaction: bool,
    mut running: Running<'_>,
) -> Result<End, Error> {
    let mut result = None;
    hub.finish(CANCEL_TIMEOUT, async {
        let interruption = select! {
            biased;
            answers = &mut running => {
                result = Some(answers.map(End::Answered));
                return;
            }
            interruption = interrupt(hub, wire, kind) => interruption,
        };
        result = Some(match interruption {
            Err(error) => Err(error),
            Ok(is_ended) => running
                .await
                .map(|answers| end(answers, is_ended, is_transaction)),
        });
    });
    result.unwrap_or_else(|| Err(failed("The server did not end the command in time.")))
}

/// Returns how a command ended. `is_ended` is `true` if the server confirmed the end of a
/// waiting command.
fn end(answers: Vec<Value>, is_ended: bool, is_transaction: bool) -> End {
    // The end of a script does not end its transaction. The server performed the other
    // commands, and the answer of `EXEC` contains their results.
    let is_performed = is_transaction && matches!(answers.last(), Some(Value::Array(_)));
    if !is_performed && (is_ended || answers.iter().any(is_killed)) {
        End::Stopped
    } else {
        End::Answered(answers)
    }
}

/// Asks the server to end the command of another connection. Returns whether the server
/// confirmed that the command only waited.
async fn interrupt(hub: &Hub, wire: &Wire, kind: Kind) -> Result<bool, Error> {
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

/// Returns whether an answer is the error of an ended script.
fn is_killed(answer: &Value) -> bool {
    match answer {
        Value::ServerError(error) => error.details().is_some_and(|text| text.contains(KILLED)),
        Value::Array(answers) => answers.iter().any(is_killed),
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_name_shows_how_to_end_the_command() {
        assert_eq!(Kind::of(b"EvalSha_RO"), Kind::Script);
        assert_eq!(Kind::of(b"FCALL"), Kind::Function);
        assert_eq!(Kind::of(b"BLPOP"), Kind::Waiting);
    }

    #[test]
    fn a_transaction_continues_after_the_end_of_its_script() {
        let killed = b"-ERR Script killed by user with SCRIPT KILL.\r\n";
        let killed = redis::parse_redis_value(killed).unwrap();
        let queued = Value::SimpleString("QUEUED".to_owned());
        let answers = vec![queued, Value::Array(vec![Value::Okay, killed.clone()])];
        assert_eq!(end(answers.clone(), false, true), End::Answered(answers));
        assert_eq!(end(vec![killed], false, false), End::Stopped);
        assert_eq!(end(vec![Value::Nil], true, false), End::Stopped);
        let answers = vec![Value::Int(1)];
        assert_eq!(end(answers.clone(), false, false), End::Answered(answers));
    }

    #[test]
    fn a_killed_script_has_an_error() {
        let killed = b"-ERR Error running script: Script killed by user with SCRIPT KILL.\r\n";
        let killed = redis::parse_redis_value(killed).unwrap();
        assert!(is_killed(&killed));
        assert!(is_killed(&Value::Array(vec![Value::Nil, killed])));
        assert!(!is_killed(&Value::Okay));
    }
}
