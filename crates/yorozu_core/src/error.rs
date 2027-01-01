//! The errors of this crate.

use std::path::PathBuf;

use yorozu_sql::{Dialect, mask_message};

use crate::{ImportProblem, Side, SyntaxProblem};

/// Explains why an operation failed. The text is ready for the user.
///
/// No error contains a password, the command that prints it, or the output of
/// this command. A server can repeat a statement in its explanation, so the crate also
/// hides the passwords of the statement there.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum Error {
    /// The user canceled the operation, and the server stopped its work.
    #[error("The operation was canceled.")]
    Canceled,
    /// The user canceled the operation, but the server did not confirm.
    #[error(
        "Yorozu could not stop the statement on the server: {0} \
         The statement can continue to run. Yorozu closed the connection."
    )]
    CancelFailed(String),
    /// The operation ended before its end, and the server keeps the changes until then.
    #[error(
        "{0} The server can have performed a part of the changes. Check the data before you run \
         the command again."
    )]
    Incomplete(String),
    /// The answer to a change is missing. The server performs the change completely or not at
    /// all.
    #[error("{0} Yorozu does not know whether the server performed the change.")]
    Unclear(String),
    /// The connection does not accept changes.
    #[error("This connection is protected. Allow changes before you run this statement.")]
    Protected,
    /// The server does not accept the user name or the password.
    #[error("The server rejected the sign-in: {0}")]
    Authentication(String),
    /// The server asks for the password itself, and Yorozu cannot be certain that
    /// it is the server of the user.
    #[error(
        "The server asks for the password as plain text. Yorozu did not send it, because it does \
         not check the certificate, so another computer could receive the password. Select “Check \
         the certificate” in the settings of this connection, and connect again."
    )]
    PlainPassword,
    /// The server did not answer, or it closed the new connection.
    #[error("Cannot connect to {address}: {reason}")]
    Connect {
        /// The host and the port, or the path of the file.
        address: String,
        /// The explanation of the operating system or of the server.
        reason: String,
    },
    /// The encryption or the certificate of the server caused a problem.
    #[error("Cannot encrypt the connection: {0}")]
    Tls(String),
    /// The SSH tunnel did not start, or it ended.
    #[error("The SSH tunnel failed: {0}")]
    Tunnel(String),
    /// The command that prints the password or the secret access key failed.
    #[error(
        "The command for the sign-in failed: {0} Run the command in a terminal to see the details."
    )]
    PasswordCommand(String),
    /// A statement of the connection settings failed.
    #[error("The startup SQL failed: {0}")]
    Startup(Box<Error>),
    /// The connection ended while the statement changed data.
    #[error(
        "The connection to the server was lost: {0} \
         If the statement changes data, check the data before you run the statement again."
    )]
    ConnectionLost(String),
    /// The connection ended while a transaction was open.
    #[error(
        "The connection to the server was lost. The server discards the changes of the open \
         transaction. Start the transaction again."
    )]
    TransactionLost,
    /// The connection ended while the server ended a transaction. The result is
    /// unknown.
    #[error(
        "The connection to the server was lost at the end of the transaction. The server can have \
         saved the changes, or it can have discarded them. Check the data before you run the \
         statements again."
    )]
    CommitUnknown,
    /// The connection ended between two statements of the user. A new connection
    /// replaced it, and the statement did not run.
    #[error(
        "The connection to the server was lost, and Yorozu connected again. The settings and the \
         temporary tables of the old session are gone, for example the result of USE or SET. \
         Yorozu did not run the statement. Restore the settings that you need, and run the \
         statement again."
    )]
    SettingsLost,
    /// The server closed the result, so it has no more rows.
    #[error("The result is closed. Run the statement again to read more rows.")]
    ResultClosed,
    /// The session or its connection is closed.
    #[error("The connection is closed. Connect again.")]
    Closed,
    /// The server rejected a statement.
    #[error("{0}")]
    Server(ServerError),
    /// Yorozu cannot read a condition or a command, so the server did not receive it.
    #[error("{0}")]
    Syntax(SyntaxProblem),
    /// Another user changed the data after Yorozu read it.
    #[error("Another user changed {0} after you read it. Yorozu did not change it. Read it again.")]
    Conflict(String),
    /// A change affected another number of rows than expected, so the server
    /// discarded all changes.
    #[error(
        "Change {} affects {actual} rows instead of {expected}. Yorozu discarded all changes. \
         Read the rows again, because another user can have changed them.",
        index + 1
    )]
    UnexpectedRowCount {
        /// The position of the change, starting at 0.
        index: usize,
        /// The number of rows that the caller expected.
        expected: u64,
        /// The number of rows that the server reported.
        actual: u64,
    },
    /// The key of a comparison does not identify the rows of a result.
    #[error(
        "The {side} result has more than one row with the key {key}. Choose columns that \
         identify each row."
    )]
    DuplicateKey {
        /// The result with the rows.
        side: Side,
        /// The start of the values of the key.
        key: String,
    },
    /// The app cannot read or write a file.
    #[error("Cannot use the file {}: {reason}", path.display())]
    File {
        /// The path of the file.
        path: PathBuf,
        /// The explanation of the operating system, or the problem in the file.
        reason: String,
    },
    /// A row of a file does not fit the table.
    #[error("{0} Yorozu imported nothing.")]
    InvalidRow(ImportProblem),
    /// The state of the session or the kind of the database prevents the
    /// operation.
    #[error("{0}")]
    NotPossible(String),
}

/// The explanation of a server.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ServerError {
    /// The code of the server, such as `42P01` or `1146`.
    pub code: String,
    /// What happened.
    pub message: String,
    /// More information, or a proposal of the server.
    pub detail: Option<String>,
    /// The character of the statement that caused the error, starting at 0.
    pub position: Option<usize>,
    /// The line of the statement that caused the error, starting at 0.
    pub line: Option<usize>,
}

impl std::fmt::Display for ServerError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(&self.message)?;
        if !self.code.is_empty() {
            write!(formatter, " ({})", self.code)?;
        }
        if let Some(detail) = &self.detail {
            write!(formatter, "\n{detail}")?;
        }
        Ok(())
    }
}

impl Error {
    /// Returns whether the connection is not usable after this error.
    pub(crate) fn is_connection_lost(&self) -> bool {
        matches!(self, Self::ConnectionLost(_) | Self::CancelFailed(_))
    }

    /// Hides the passwords of a statement in the explanation of the server.
    pub(crate) fn without_secrets(self, dialect: Dialect, sql: &str) -> Self {
        let mask = |text: String| mask_message(dialect, sql, &text);
        match self {
            Self::Server(error) => Self::Server(ServerError {
                message: mask(error.message),
                detail: error.detail.map(mask),
                ..error
            }),
            Self::ConnectionLost(reason) => Self::ConnectionLost(mask(reason)),
            Self::CancelFailed(reason) => Self::CancelFailed(mask(reason)),
            Self::NotPossible(reason) => Self::NotPossible(mask(reason)),
            error => error,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_explanation_of_the_server_has_no_password() {
        let sql = "UPDATE users SET password = 'pw', name = NULL";
        let error = Error::Server(ServerError {
            code: "23502".to_owned(),
            message: "syntax error at or near \"'pw'\"".to_owned(),
            detail: Some("Failing row contains (7, null, pw).".to_owned()),
            position: Some(28),
            line: None,
        });
        let masked = error.without_secrets(Dialect::Postgres, sql);
        assert_eq!(
            masked.to_string(),
            "syntax error at or near \"<hidden>\" (23502)\n\
             Failing row contains (7, null, <hidden>)."
        );
        let Error::Server(masked) = masked else {
            panic!("the kind of the error stays");
        };
        assert_eq!(masked.position, Some(28));
        let lost = Error::ConnectionLost("Incorrect syntax near 'pw'.".to_owned());
        assert_eq!(
            lost.without_secrets(Dialect::SqlServer, sql),
            Error::ConnectionLost("Incorrect syntax near '<hidden>'.".to_owned())
        );
    }
}
