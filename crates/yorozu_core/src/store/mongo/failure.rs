//! The errors of the driver and of the server.

use mongodb::{
    bson::{Bson, Document, RawDocument},
    error::{Error as DriverError, ErrorKind, WriteFailure},
};

use super::values;
use crate::{Error, ServerError, tls};

/// The driver does not know the protocol of a server before the version 4.4.
const OLD_SERVER: &str = "Yorozu needs MongoDB 4.4 or a later version. Upgrade the server.";
/// The part of the message of the driver about a server that is too old.
const OLD_SERVER_SIGN: &str = "reports wire version";

/// The start of a message about a change that reached only a part of a group of servers.
const UNCONFIRMED: &str = "The primary server saved the change, but the other servers did not \
     confirm it: ";

/// The server does not permit the command for the user.
pub(super) const UNAUTHORIZED: i32 = 13;
const AUTHENTICATION_FAILED: i32 = 18;
/// The server closed a cursor.
pub(super) const CURSOR_NOT_FOUND: i32 = 43;
pub(super) const CURSOR_KILLED: i32 = 237;
/// The server does not know a command.
pub(super) const COMMAND_NOT_FOUND: i32 = 59;
/// Another change of the same document is not complete, so the server ended the transaction.
pub(super) const WRITE_CONFLICT: i32 = 112;
const NOT_PRIMARY: i32 = 10107;
/// The server ended the operation before its end: a time limit, or the request of a user.
const INTERRUPTIONS: [i32; 4] = [50, 202, 262, 11601];
/// The server stops, or it receives another role in its group. The operation did not end.
const LOST_ROLE: [i32; 6] = [91, 189, 11600, 11602, 13435, 13436];

/// An error, and whether the server can have received the command.
#[derive(Clone, Debug)]
pub(super) struct Failure {
    pub error: Error,
    /// The number of the error in MongoDB, or 0.
    pub code: i32,
    /// The number of documents that the command changed before the problem.
    pub changed: u64,
    /// Whether the primary server saved the change, but the other servers did not confirm it.
    pub is_saved: bool,
    /// Whether no change reached the server.
    pub is_unsent: bool,
    /// Whether a second attempt with a new connection can succeed.
    pub can_repeat: bool,
}

/// What the session knows about a command that failed.
#[derive(Clone, Copy, Debug, Default)]
pub(super) struct Progress {
    /// Whether the user canceled the operation.
    pub is_canceled: bool,
    /// Whether the command can change a part of the data before it ends.
    pub has_parts: bool,
    /// Whether an earlier command of the session changed something.
    pub has_changed: bool,
}

impl From<Error> for Failure {
    fn from(error: Error) -> Self {
        Self {
            error,
            code: 0,
            changed: 0,
            is_saved: false,
            is_unsent: true,
            can_repeat: false,
        }
    }
}

impl Failure {
    /// The network connection ended before the answer.
    fn lost(reason: String) -> Self {
        Self {
            is_unsent: false,
            can_repeat: true,
            ..Error::ConnectionLost(reason).into()
        }
    }

    /// Creates the failure of a change that only the primary server is certain to have. The
    /// number of the error describes the other servers, so it does not select the kind.
    fn unconfirmed(code: i32, message: &str, detail: Option<&Bson>) -> Self {
        let error = Error::Server(ServerError {
            code: number(code),
            message: format!("{UNCONFIRMED}{message}"),
            detail: detail.and_then(text_of),
            ..ServerError::default()
        });
        Self {
            code,
            is_saved: true,
            is_unsent: false,
            ..error.into()
        }
    }

    /// Adds the knowledge of the session. A command that ended too early can leave a part
    /// of its changes.
    pub fn refined(mut self, progress: Progress) -> Self {
        self.is_unsent &= !progress.has_changed;
        if self.is_saved {
            return self;
        }
        let is_ended = matches!(self.error, Error::Server(_) | Error::Canceled);
        if progress.is_canceled && is_ended && self.changed == 0 {
            self.error = match progress.has_parts {
                true => Error::Incomplete(Error::Canceled.to_string()),
                false => Error::Canceled,
            };
        } else if progress.has_parts
            && INTERRUPTIONS.contains(&self.code)
            && let Error::Server(error) = &self.error
        {
            self.error = Error::Incomplete(sentence(error.to_string()));
        }
        self
    }

    /// Returns whether the server rejected a password that it accepted before, for example
    /// an old token.
    pub fn needs_sign_in(&self) -> bool {
        self.can_repeat && matches!(self.error, Error::Authentication(_))
    }
}

/// Ends a text with a point. The messages of the server have none.
fn sentence(mut text: String) -> String {
    if !text.ends_with('.') {
        text.push('.');
    }
    text
}

/// Adds a sentence to an error. An error without a text for a reason becomes
/// [`Error::Incomplete`].
pub(super) fn with_sentence(error: Error, addition: &str) -> Error {
    let add = |text: String| format!("{} {addition}", sentence(text));
    match error {
        Error::Server(error) => Error::Server(ServerError {
            message: add(error.message),
            ..error
        }),
        Error::ConnectionLost(reason) => Error::ConnectionLost(add(reason)),
        Error::Connect { address, reason } => Error::Connect {
            address,
            reason: add(reason),
        },
        Error::NotPossible(reason) => Error::NotPossible(add(reason)),
        Error::Incomplete(reason) => Error::Incomplete(add(reason)),
        error => Error::Incomplete(add(error.to_string())),
    }
}

/// Translates an error of the driver.
pub(super) fn from_driver(error: &DriverError) -> Failure {
    let text = |text: &str| text.trim().to_owned();
    let connect = |reason: String| {
        // The connector adds the address.
        let address = String::new();
        Error::Connect { address, reason }
    };
    match &*error.kind {
        ErrorKind::Authentication { message, .. } => Failure {
            can_repeat: true,
            ..Error::Authentication(text(message)).into()
        },
        ErrorKind::Io(error) if tls::is_cause(error) => Error::Tls(error.to_string()).into(),
        ErrorKind::InvalidTlsConfig { message, .. } => Error::Tls(text(message)).into(),
        ErrorKind::Io(error) => Failure::lost(error.to_string()),
        ErrorKind::ConnectionPoolCleared { message, .. } => Failure::lost(text(message)),
        ErrorKind::ServerSelection { message, .. } if message.contains(OLD_SERVER_SIGN) => {
            Error::NotPossible(OLD_SERVER.to_owned()).into()
        }
        ErrorKind::ServerSelection { message, .. }
        | ErrorKind::DnsResolve { message, .. }
        | ErrorKind::ProxyConnect { message, .. } => connect(text(message)).into(),
        ErrorKind::Shutdown => Error::Closed.into(),
        ErrorKind::Command(command) => {
            let answer = error.server_response();
            let answer = answer.map(AsRef::as_ref);
            from_code(command.code, &command.message, answer)
        }
        // The end of a transaction. The primary server saved it.
        ErrorKind::Write(WriteFailure::WriteConcernError(error)) => {
            let detail = error.details.clone().map(Bson::Document);
            Failure::unconfirmed(error.code, &error.message, detail.as_ref())
        }
        ErrorKind::InvalidArgument { message, .. } | ErrorKind::Transaction { message, .. } => {
            Error::NotPossible(text(message)).into()
        }
        _ => from_code(0, &error.to_string(), None),
    }
}

/// Translates the number and the message of the server.
pub(super) fn from_code(code: i32, message: &str, answer: Option<&RawDocument>) -> Failure {
    let error = match code {
        AUTHENTICATION_FAILED => Error::Authentication(message.to_owned()),
        NOT_PRIMARY => Error::NotPossible(
            "The server is not the primary server of its group, so it accepts no changes. Connect \
             to the primary server, or add the name of the group to the options, for example \
             replicaSet=rs0."
                .to_owned(),
        ),
        code if LOST_ROLE.contains(&code) => Error::ConnectionLost(message.to_owned()),
        _ => Error::Server(ServerError {
            code: number(code),
            message: message.to_owned(),
            detail: answer.and_then(detail),
            ..ServerError::default()
        }),
    };
    Failure {
        code,
        is_unsent: false,
        can_repeat: matches!(error, Error::ConnectionLost(_) | Error::Authentication(_)),
        ..error.into()
    }
}

/// Writes the number of an error. The driver gives no number to its own errors.
fn number(code: i32) -> String {
    match code {
        0 => String::new(),
        code => code.to_string(),
    }
}

/// Returns the reason why a document does not fit the rules of a collection.
fn detail(answer: &RawDocument) -> Option<String> {
    let detail = answer.get("errInfo").ok()??;
    Some(values::read_value(detail).ok()?.to_text())
}

fn text_of(value: &Bson) -> Option<String> {
    Some(values::from_bson(value).ok()?.to_text())
}

/// Finds a problem in the successful answer of a command that changes data. The server
/// reports the problem of a document in the answer, not as an error of the command.
pub(super) fn in_answer(answer: &Document) -> Option<Failure> {
    let changed = changed(answer);
    let parts = |problem: &Document| {
        let code = problem.get_i32("code").unwrap_or_default();
        let message = problem.get_str("errmsg").unwrap_or("The change failed.");
        (code, message.to_owned())
    };
    let mut failure = if let Ok(errors) = answer.get_array("writeErrors") {
        let problem = errors.first()?.as_document()?;
        let (code, message) = parts(problem);
        let mut failure = from_code(code, &message, None);
        if let Error::Server(error) = &mut failure.error {
            error.detail = problem.get("errInfo").and_then(text_of);
        }
        if changed > 0 {
            let text = format!("The command changed {changed} other documents.");
            failure.error = with_sentence(failure.error, &text);
        }
        failure
    } else {
        let problem = answer.get_document("writeConcernError").ok()?;
        // The servers have nothing to confirm if no document fits.
        if found(answer) == Some(0) {
            return None;
        }
        let (code, message) = parts(problem);
        Failure::unconfirmed(code, &message, problem.get("errInfo"))
    };
    failure.changed = changed;
    Some(failure)
}

/// Returns the number of documents that fit the condition of a command, or `None` if the
/// answer does not contain it.
fn found(answer: &Document) -> Option<u64> {
    let answer = answer.get_document("lastErrorObject").unwrap_or(answer);
    values::as_count(answer.get("n")?)
}

/// Returns the number of documents that a command changed.
fn changed(answer: &Document) -> u64 {
    let modified = answer.get("nModified").and_then(values::as_count);
    match modified {
        // An update also counts the documents that it did not need to change.
        Some(modified) => {
            let created = answer.get_array("upserted").map_or(0, Vec::len);
            modified + u64::try_from(created).unwrap_or_default()
        }
        None => found(answer).unwrap_or_default(),
    }
}

#[cfg(test)]
mod tests {
    use mongodb::{
        bson::{deserialize_from_document, doc, rawdoc},
        error::WriteConcernError,
    };

    use super::*;

    #[test]
    fn an_answer_can_contain_a_problem() {
        assert!(in_answer(&doc! { "ok": 1.0, "n": 1 }).is_none());
        let details = doc! { "failingDocumentId": 7 };
        let error = doc! { "index": 2, "code": 121, "errmsg": "Wrong.", "errInfo": details };
        let answer = doc! { "ok": 1.0, "n": 2, "writeErrors": [error] };
        let failure = in_answer(&answer).unwrap();
        assert_eq!((failure.code, failure.changed), (121, 2));
        let text = "Wrong. The command changed 2 other documents. (121)\n\
             {\"failingDocumentId\": 7}";
        assert_eq!(failure.error.to_string(), text);

        // An update found three documents, changed one, and created another one.
        let error = doc! { "index": 3, "code": 121, "errmsg": "Wrong." };
        let counts = doc! { "n": 4, "nModified": 1, "upserted": [{ "index": 1, "_id": 7 }] };
        let mut answer = doc! { "writeErrors": [error] };
        answer.extend(counts);
        assert_eq!(in_answer(&answer).unwrap().changed, 2);

        let concern = doc! { "code": 64, "errmsg": "waiting for replication timed out" };
        let failure = in_answer(&doc! { "n": 1, "writeConcernError": concern }).unwrap();
        let text = failure.error.to_string();
        assert!(
            text.starts_with("The primary server saved the change"),
            "{text}"
        );
        assert!(failure.is_saved);
    }

    #[test]
    fn a_change_without_a_document_needs_no_confirmation() {
        let concern = doc! { "code": 100, "errmsg": "Not enough data-bearing nodes" };
        for (part, is_saved) in [
            (doc! { "n": 0 }, false),
            (doc! { "n": 0_i64 }, false),
            (doc! { "n": 2 }, true),
            (doc! { "lastErrorObject": { "n": 0 }, "value": null }, false),
            (doc! { "lastErrorObject": { "n": 1 }, "value": {} }, true),
            // The answer of `drop` or of `createIndexes` counts no documents.
            (doc! { "ok": 1.0 }, true),
        ] {
            let mut answer = part.clone();
            answer.insert("writeConcernError", concern.clone());
            let failure = in_answer(&answer);
            assert_eq!(failure.is_some(), is_saved, "{part}");
            assert!(failure.is_none_or(|failure| failure.is_saved), "{part}");
        }
    }

    #[test]
    fn a_saved_change_stays_saved() {
        for code in [100, 64, 79, 91, 189, 10107, 11600, 11601] {
            let concern = doc! { "code": code, "errmsg": "no confirmation" };
            let error: WriteConcernError = deserialize_from_document(concern.clone()).unwrap();
            // The end of a transaction has no answer, only an error of the driver.
            let error = ErrorKind::Write(WriteFailure::WriteConcernError(error)).into();
            let answer = doc! { "ok": 1.0, "writeConcernError": concern };
            for failure in [from_driver(&error), in_answer(&answer).unwrap()] {
                let expected = format!("{UNCONFIRMED}no confirmation ({code})");
                assert!(failure.is_saved && !failure.can_repeat && !failure.is_unsent);
                assert_eq!(failure.error.to_string(), expected);
                let failure = failure.refined(Progress {
                    is_canceled: true,
                    has_parts: true,
                    has_changed: true,
                });
                assert!(failure.is_saved);
                assert_eq!(failure.error.to_string(), expected);
            }
        }
    }

    #[test]
    fn an_end_can_leave_a_part_of_the_changes() {
        let refined = |code: i32, is_canceled: bool, has_parts: bool| {
            let progress = Progress {
                is_canceled,
                has_parts,
                has_changed: false,
            };
            from_code(code, "ended", None).refined(progress).error
        };
        let incomplete = |text: &str| Error::Incomplete(text.to_owned());
        assert_eq!(refined(11601, true, false), Error::Canceled);
        let canceled = "The operation was canceled.";
        assert_eq!(refined(11601, true, true), incomplete(canceled));
        for code in [50, 202, 262, 11601] {
            let text = format!("ended ({code})");
            assert_eq!(refined(code, false, false).to_string(), text);
            assert_eq!(refined(code, false, true), incomplete(&format!("{text}.")));
        }
        assert!(matches!(refined(2, false, true), Error::Server(_)));
        assert!(matches!(refined(189, true, true), Error::ConnectionLost(_)));
        // The server counted the changes before the problem.
        let error = doc! { "code": 121, "errmsg": "Wrong." };
        let failure = in_answer(&doc! { "n": 2, "writeErrors": [error] }).unwrap();
        let failure = failure.refined(Progress {
            is_canceled: true,
            has_parts: true,
            has_changed: false,
        });
        assert!(matches!(failure.error, Error::Server(_)));
    }

    #[test]
    fn a_change_prevents_a_second_attempt() {
        let progress = |has_changed: bool| Progress {
            has_changed,
            ..Progress::default()
        };
        let failure = Failure::from(Error::Authentication("no".to_owned()));
        assert!(failure.clone().refined(progress(false)).is_unsent);
        assert!(!failure.refined(progress(true)).is_unsent);
    }

    #[test]
    fn a_code_selects_the_kind_of_the_error() {
        let answer = rawdoc! { "ok": 0.0, "errInfo": { "a": 1 } };
        let failure = from_code(11000, "Duplicate key.", Some(&answer));
        assert!(!failure.can_repeat);
        assert_eq!(
            failure.error.to_string(),
            "Duplicate key. (11000)\n{\"a\": 1}"
        );
        let error = from_code(10107, "not primary", None).error;
        assert!(error.to_string().contains("replicaSet"), "{error}");
        assert!(from_code(189, "stepped down", None).can_repeat);
        assert!(from_code(18, "no", None).can_repeat);
    }
}
