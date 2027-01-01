//! Explains the failures of the driver and of the server.

use std::error::Error as StdError;

use scylla::errors::{
    BrokenConnectionError, BrokenConnectionErrorKind, ConnectionError, ConnectionPoolError,
    ConnectionSetupRequestErrorKind, DbError, ExecutionError, MetadataError, NewSessionError,
    RequestAttemptError, UseKeyspaceError,
};

use crate::{Access, Error, ServerError, connection::Connector, tls};

/// The code of the server for a statement with a mistake in its text.
pub(super) const SYNTAX: &str = "2000";
/// The codes for a change with an unknown result that the driver does not know:
/// `CDC_WRITE_FAILURE` and `CAS_WRITE_UNKNOWN`.
const UNKNOWN_RESULTS: [i32; 2] = [0x1600, 0x1700];
const NO_SIGN_IN: &str = "The server needs a user name and a password.";
const NO_ANSWER: &str = "The server did not answer in time.";
/// What the user can do if a part of the cluster does not answer.
const MISSING_SERVERS: &str = "Check the servers of the cluster, or run the operation again later.";
const TOO_MUCH_WORK: &str = "Run the operation again later.";
const SLOW_READ: &str = "Use a narrower condition, or run the operation again later.";

/// Why a request has no answer.
#[derive(Debug)]
pub(super) enum Fault {
    /// No connection exists, so the server did not receive the request.
    NotSent(String),
    /// The connection ended before the answer. The server can have performed the request.
    Lost(String),
    /// The server answered, but the driver cannot read the answer.
    Unreadable(String),
    /// The server rejected the request.
    Rejected(DbError, String),
}

impl Fault {
    pub fn unreadable(error: impl ToString) -> Self {
        Self::Unreadable(error.to_string())
    }

    /// Creates the error for the user. After a change, an unknown result is a case of its own.
    pub fn into_error(self, access: Access) -> Error {
        let is_change = access == Access::Write;
        match self {
            Self::NotSent(reason) => Error::ConnectionLost(reason),
            Self::Lost(reason) if is_change => {
                Error::Incomplete(format!("The connection to the server was lost: {reason}"))
            }
            Self::Lost(reason) => Error::ConnectionLost(reason),
            Self::Unreadable(reason) if is_change => Error::Incomplete(sentence(&reason)),
            Self::Unreadable(reason) => Error::NotPossible(format!(
                "Yorozu cannot read the answer of the server: {}",
                sentence(&reason)
            )),
            // Another part of the cluster can have performed the statement.
            Self::Rejected(DbError::TruncateError | DbError::ServerError, reason) if is_change => {
                Error::Incomplete(sentence(&reason))
            }
            Self::Rejected(error, reason) => rejection(&error, reason),
        }
    }
}

/// Finds out what happened to a request.
pub(super) fn classify(error: ExecutionError) -> Fault {
    match error {
        ExecutionError::LastAttemptError(error) => match error {
            RequestAttemptError::DbError(error, reason) => Fault::Rejected(error, reason),
            RequestAttemptError::BrokenConnectionError(error) => Fault::Lost(broken(&error)),
            RequestAttemptError::UnableToAllocStreamId
            | RequestAttemptError::SerializationError(_)
            | RequestAttemptError::CqlRequestSerialization(_) => {
                Fault::NotSent(sentence(&error.to_string()))
            }
            error => Fault::unreadable(error),
        },
        ExecutionError::ConnectionPoolError(ConnectionPoolError::Broken {
            last_connection_error,
        }) => Fault::NotSent(sentence(&last_connection_error.to_string())),
        // The driver has no connection to the server.
        error => Fault::NotSent(sentence(&error.to_string())),
    }
}

/// Explains why the server rejected a request.
fn rejection(error: &DbError, reason: String) -> Error {
    let detail = match error {
        DbError::AuthenticationError => return Error::Authentication(sentence(&reason)),
        DbError::WriteTimeout { .. } | DbError::WriteFailure { .. } => {
            return Error::Incomplete(sentence(&reason));
        }
        DbError::Other(code) if UNKNOWN_RESULTS.contains(code) => {
            return Error::Incomplete(sentence(&reason));
        }
        DbError::Unavailable {
            required, alive, ..
        } => Some(format!(
            "The request needs the answer of {required} replicas, and {alive} are available. \
             {MISSING_SERVERS}"
        )),
        DbError::Overloaded | DbError::IsBootstrapping => Some(TOO_MUCH_WORK.to_owned()),
        DbError::ReadTimeout { .. } | DbError::ReadFailure { .. } => Some(SLOW_READ.to_owned()),
        _ => None,
    };
    Error::Server(ServerError {
        code: code(error).map_or_else(String::new, |code| format!("{code:04X}")),
        message: match reason.is_empty() {
            true => sentence(&error.to_string()),
            false => reason,
        },
        detail,
        ..ServerError::default()
    })
}

/// Returns the number of an error in the protocol of Cassandra.
fn code(error: &DbError) -> Option<i32> {
    // Only ScyllaDB has the error, and the connection negotiates its number.
    let has_code = !matches!(error, DbError::RateLimitReached { .. });
    has_code.then(|| error.code(&Default::default()))
}

/// Explains why the sign-in failed.
pub(super) fn sign_in(connector: &Connector, error: NewSessionError) -> Error {
    match error {
        NewSessionError::MetadataError(MetadataError::ConnectionPoolError(
            ConnectionPoolError::Broken {
                last_connection_error,
            },
        )) => connection(connector, last_connection_error),
        NewSessionError::UseKeyspaceError(error) => keyspace(connector, error),
        error => connector.unreachable(sentence(&error.to_string())),
    }
}

/// Explains why the driver cannot select the keyspace for tables without a keyspace.
fn keyspace(connector: &Connector, error: UseKeyspaceError) -> Error {
    match error {
        UseKeyspaceError::RequestError(RequestAttemptError::DbError(error, reason)) => {
            rejection(&error, reason)
        }
        UseKeyspaceError::BadKeyspaceName(error) => Error::NotPossible(format!(
            "Yorozu cannot select the keyspace: {} Write the keyspace before each table.",
            sentence(&error.to_string())
        )),
        error => connector.unreachable(sentence(&error.to_string())),
    }
}

fn connection(connector: &Connector, error: ConnectionError) -> Error {
    match error {
        ConnectionError::ConnectTimeout => connector.unreachable(NO_ANSWER.to_owned()),
        ConnectionError::IoError(error) if tls::is_cause(&error) => {
            Error::Tls(sentence(&error.to_string()))
        }
        ConnectionError::BrokenConnection(error) => connector.unreachable(broken(&error)),
        ConnectionError::ConnectionSetupRequestError(error) => match error.error {
            ConnectionSetupRequestErrorKind::DbError(error, reason) => rejection(&error, reason),
            ConnectionSetupRequestErrorKind::MissingAuthentication => {
                Error::Authentication(NO_SIGN_IN.to_owned())
            }
            ConnectionSetupRequestErrorKind::BrokenConnection(error) => {
                connector.unreachable(broken(&error))
            }
            error => connector.unreachable(sentence(&error.to_string())),
        },
        error => connector.unreachable(sentence(&error.to_string())),
    }
}

/// Explains the end of a connection. The driver describes its own state, so the cause of the
/// operating system comes first.
fn broken(error: &BrokenConnectionError) -> String {
    let Some(kind) = error.downcast_ref::<BrokenConnectionErrorKind>() else {
        return sentence(&error.to_string());
    };
    if matches!(kind, BrokenConnectionErrorKind::KeepaliveTimeout(_)) {
        return NO_ANSWER.to_owned();
    }
    let mut cause: Option<&(dyn StdError + 'static)> = Some(kind);
    while let Some(error) = cause {
        if let Some(error) = error.downcast_ref::<std::io::Error>() {
            return match error.kind() {
                std::io::ErrorKind::UnexpectedEof => "The server closed the connection.".to_owned(),
                _ => sentence(&error.to_string()),
            };
        }
        cause = error.source();
    }
    sentence(&kind.to_string())
}

/// Adds the full stop that most explanations do not have.
fn sentence(text: &str) -> String {
    format!("{}.", text.trim_end().trim_end_matches('.'))
}

#[cfg(test)]
mod tests {
    use scylla::{errors::WriteType, statement::Consistency};

    use super::*;

    fn rejected(error: DbError, access: Access) -> Error {
        Fault::Rejected(error, "reason".to_owned()).into_error(access)
    }

    #[test]
    fn an_unknown_result_of_a_change_is_not_a_rejection() {
        let timeout = || DbError::WriteTimeout {
            consistency: Consistency::LocalQuorum,
            received: 0,
            required: 1,
            write_type: WriteType::Cas,
        };
        for error in [timeout(), DbError::Other(0x1700), DbError::Other(0x1600)] {
            let error = rejected(error, Access::Write);
            assert_eq!(error, Error::Incomplete("reason.".to_owned()));
        }
        for error in [DbError::TruncateError, DbError::ServerError] {
            let error = |access| rejected(error.clone(), access);
            let of_change = Error::Incomplete("reason.".to_owned());
            assert_eq!(error(Access::Write), of_change);
            assert!(matches!(error(Access::Read), Error::Server(_)));
        }
        for fault in [
            Fault::Lost("x".to_owned()),
            Fault::Unreadable("x".to_owned()),
        ] {
            let error = fault.into_error(Access::Write);
            assert!(matches!(error, Error::Incomplete(_)), "{error:?}");
        }
        // Nothing reached the server.
        let error = Fault::NotSent("x".to_owned()).into_error(Access::Write);
        assert!(matches!(error, Error::ConnectionLost(_)), "{error:?}");
    }

    #[test]
    fn a_rejection_has_the_code_and_a_proposal() {
        let unavailable = DbError::Unavailable {
            consistency: Consistency::LocalQuorum,
            required: 2,
            alive: 1,
        };
        for (error, code, detail) in [
            (DbError::SyntaxError, SYNTAX, None),
            (DbError::Invalid, "2200", None),
            (unavailable, "1000", Some("needs the answer of 2 replicas")),
            (DbError::Overloaded, "1001", Some("later")),
        ] {
            let Error::Server(error) = rejected(error, Access::Read) else {
                panic!("the server rejected the statement");
            };
            assert_eq!(
                (error.code.as_str(), error.message.as_str()),
                (code, "reason")
            );
            match detail {
                Some(part) => assert!(error.detail.unwrap().contains(part)),
                None => assert_eq!(error.detail, None),
            }
        }
        let error = rejected(DbError::AuthenticationError, Access::Read);
        assert_eq!(error, Error::Authentication("reason.".to_owned()));
    }
}
