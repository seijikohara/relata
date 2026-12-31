//! The errors of the driver and of the server.

use mongodb::{
    bson::{Bson, Document, RawDocument},
    error::{Error as DriverError, ErrorKind},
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
/// The server stops, or it receives another role in its group. The operation did not end.
const LOST_ROLE: [i32; 6] = [91, 189, 11600, 11602, 13435, 13436];

/// An error, and whether the server can have received the command.
#[derive(Clone, Debug)]
pub(super) struct Failure {
    pub error: Error,
    /// The number of the error in MongoDB, or 0.
    pub code: i32,
    /// The number of documents that the command changed before the problem.
    pub changed: i32,
    /// Whether no change reached the server.
    pub is_unsent: bool,
    /// Whether a second attempt with a new connection can succeed.
    pub can_repeat: bool,
}

impl From<Error> for Failure {
    fn from(error: Error) -> Self {
        Self {
            error,
            code: 0,
            changed: 0,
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

    /// Returns whether the server rejected a password that it accepted before, for example
    /// an old token.
    pub fn needs_sign_in(&self) -> bool {
        self.can_repeat && matches!(self.error, Error::Authentication(_))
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
            code: match code {
                0 => String::new(),
                code => code.to_string(),
            },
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

/// Returns the reason why a document does not fit the rules of a collection.
fn detail(answer: &RawDocument) -> Option<String> {
    let detail = answer.get("errInfo").ok()??;
    Some(values::read_value(detail).ok()?.to_text())
}

/// Finds a problem in the successful answer of a command that changes data. The server
/// reports the problem of a document in the answer, not as an error of the command.
pub(super) fn in_answer(answer: &Document) -> Option<Failure> {
    let (problem, prefix) = match answer.get("writeErrors") {
        Some(Bson::Array(errors)) => (errors.first()?.as_document()?, ""),
        _ => (answer.get_document("writeConcernError").ok()?, UNCONFIRMED),
    };
    let code = problem.get_i32("code").unwrap_or_default();
    let message = problem.get_str("errmsg").unwrap_or("The change failed.");
    let mut failure = from_code(code, &format!("{prefix}{message}"), None);
    failure.changed = answer.get_i32("n").unwrap_or_default();
    if let Error::Server(error) = &mut failure.error {
        let detail = problem.get("errInfo");
        error.detail = detail
            .and_then(|detail| values::from_bson(detail).ok())
            .map(|detail| detail.to_text());
        if prefix.is_empty() && failure.changed > 0 {
            let count = failure.changed;
            error.message += &format!(" The command changed {count} documents before the problem.");
        }
    }
    Some(failure)
}

#[cfg(test)]
mod tests {
    use mongodb::bson::{doc, rawdoc};

    use super::*;

    #[test]
    fn an_answer_can_contain_a_problem() {
        assert!(in_answer(&doc! { "ok": 1.0, "n": 1 }).is_none());
        let details = doc! { "failingDocumentId": 7 };
        let error = doc! { "index": 2, "code": 121, "errmsg": "Wrong.", "errInfo": details };
        let answer = doc! { "ok": 1.0, "n": 2, "writeErrors": [error] };
        let failure = in_answer(&answer).unwrap();
        assert_eq!((failure.code, failure.changed), (121, 2));
        let text = "Wrong. The command changed 2 documents before the problem. (121)\n\
             {\"failingDocumentId\": 7}";
        assert_eq!(failure.error.to_string(), text);

        let concern = doc! { "code": 64, "errmsg": "waiting for replication timed out" };
        let failure = in_answer(&doc! { "n": 1, "writeConcernError": concern }).unwrap();
        let text = failure.error.to_string();
        assert!(
            text.starts_with("The primary server saved the change"),
            "{text}"
        );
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
