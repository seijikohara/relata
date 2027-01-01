//! Explains the errors of the server.

use std::ops::Range;

use hyper::StatusCode;
use secrecy::ExposeSecret as _;
use serde_json::Value;

use super::{
    sign::Credentials,
    table::{list_at, text_at},
};
use crate::{Access, Error, ServerError, store::mask::MASK};

/// The codes for an access key that the server does not accept.
const SIGN_IN: [&str; 7] = [
    "ExpiredTokenException",
    "IncompleteSignatureException",
    "InvalidClientTokenId",
    "InvalidSignatureException",
    "MissingAuthenticationTokenException",
    "SignatureDoesNotMatch",
    "UnrecognizedClientException",
];
/// The codes for a missing permission.
const DENIED: [&str; 2] = ["AccessDeniedException", "AccessDenied"];
/// The codes for a server with too much work. The reasons of a transaction have names of
/// their own.
const TEMPORARY: [&str; 9] = [
    "ProvisionedThroughputExceeded",
    "ProvisionedThroughputExceededException",
    "ReplicatedWriteConflictException",
    "RequestLimitExceeded",
    "ThrottlingError",
    "ThrottlingException",
    "TransactionConflict",
    "TransactionConflictException",
    "TransactionInProgressException",
];
/// The codes for an item that does not have the expected content.
const CONFLICT: [&str; 4] = [
    "ConditionalCheckFailed",
    "ConditionalCheckFailedException",
    "DuplicateItem",
    "DuplicateItemException",
];
const TRANSACTION: &str = "TransactionCanceledException";
/// The code of a change that did not cause the failure of its transaction.
const NO_REASON: &str = "None";
/// The parts of the explanations for a wrong time.
const WRONG_TIME: [&str; 2] = ["Signature expired", "Signature not yet current"];
/// The start of the text that the server signed. It repeats the headers of the request with the
/// token, and it does not help the user.
const SIGNED_TEXT: &str = "The Canonical String for this request should have been";
/// The smallest length of a secret that Yorozu removes from an explanation. AWS creates longer
/// ones. A short secret, such as `test` for a local server, can also be a part of a name.
const SHORTEST_SECRET: usize = 16;

/// An answer with an error.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Rejection {
    pub status: StatusCode,
    /// The code without its namespace. The text is empty for an answer of another server.
    pub code: String,
    pub message: String,
    /// The reasons of a transaction, in the order of its changes.
    pub reasons: Vec<Reason>,
}

/// Why a change of a transaction failed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Reason {
    pub code: String,
    pub message: String,
}

impl Reason {
    pub fn is_conflict(&self) -> bool {
        CONFLICT.contains(&self.code.as_str())
    }

    /// Returns whether the change caused the failure of the transaction.
    pub fn is_cause(&self) -> bool {
        !self.code.is_empty() && self.code != NO_REASON
    }

    fn is_temporary(&self) -> bool {
        TEMPORARY.contains(&self.code.as_str())
    }
}

impl Rejection {
    pub fn read(status: StatusCode, body: &[u8]) -> Self {
        let text = String::from_utf8_lossy(body);
        let Ok(answer) = serde_json::from_str::<Value>(&text) else {
            // Another service of AWS answers with XML.
            let part = |name: &str| {
                let (_, rest) = text.split_once(&format!("<{name}>"))?;
                Some(rest.split_once(&format!("</{name}>"))?.0.to_owned())
            };
            return Self {
                status,
                code: part("Code").unwrap_or_default(),
                message: part("Message").unwrap_or_default(),
                reasons: Vec::new(),
            };
        };
        let code = text_at(&answer, "__type");
        let message = ["message", "Message"].map(|name| text_at(&answer, name));
        let reasons = list_at(&answer, "CancellationReasons").iter();
        Self {
            status,
            code: code.rsplit('#').next().unwrap_or_default().to_owned(),
            message: message.concat(),
            reasons: reasons
                .map(|reason| Reason {
                    code: text_at(reason, "Code").to_owned(),
                    message: text_at(reason, "Message").to_owned(),
                })
                .collect(),
        }
    }

    /// Removes the secrets of the request from the explanations.
    pub fn without_secrets(mut self, credentials: &Credentials) -> Self {
        // The token can contain the secret key.
        let secrets = [credentials.token.as_ref(), Some(&credentials.secret)];
        let secrets = secrets.into_iter().flatten();
        let secrets: Vec<&str> = secrets
            .map(|secret| secret.expose_secret())
            .filter(|secret| secret.len() >= SHORTEST_SECRET)
            .collect();
        let reasons = self.reasons.iter_mut().map(|reason| &mut reason.message);
        for text in reasons.chain([&mut self.message]) {
            if let Some(start) = text.find(SIGNED_TEXT) {
                text.truncate(start);
            }
            for secret in &secrets {
                *text = text.replace(secret, MASK);
            }
        }
        self
    }

    /// Returns whether the server does not accept the access key.
    pub fn is_sign_in(&self) -> bool {
        SIGN_IN.contains(&self.code.as_str())
    }

    /// Returns whether the clock of the Mac is wrong. Another access key does not help then.
    pub fn is_wrong_time(&self) -> bool {
        WRONG_TIME.iter().any(|part| self.message.contains(part))
    }

    /// Returns whether the user does not have the permission for an operation.
    pub fn is_denied(&self) -> bool {
        DENIED.contains(&self.code.as_str())
    }

    /// Returns whether the same request can succeed after a pause.
    pub fn is_temporary(&self) -> bool {
        if self.code == TRANSACTION {
            let mut causes = self.reasons.iter().filter(|reason| reason.is_cause());
            return causes.clone().next().is_some() && causes.all(Reason::is_temporary);
        }
        self.status.is_server_error() || TEMPORARY.contains(&self.code.as_str())
    }

    /// Returns whether the server can have performed the request.
    pub fn is_open(&self) -> bool {
        self.status.is_server_error()
    }

    /// Returns whether the server examined the content of the request. The other answers tell
    /// nothing about an earlier copy.
    pub fn is_decision(&self) -> bool {
        let is_general = self.is_temporary() || self.is_sign_in() || self.is_denied();
        // Another server, such as a proxy, sends no code.
        !is_general && !self.code.is_empty()
    }

    /// Creates the error for a change that Yorozu made from the values that the user saw.
    pub fn explain(self, access: Access) -> Error {
        let is_conflict = CONFLICT.contains(&self.code.as_str())
            || (self.code == TRANSACTION && self.reasons.iter().any(Reason::is_conflict));
        match is_conflict {
            true => Error::Conflict("the item".to_owned()),
            false => self.report(access),
        }
    }

    /// Creates the error for a command of the user, with the text of the server.
    pub fn report(self, access: Access) -> Error {
        if self.is_sign_in() {
            return Error::Authentication(match self.is_wrong_time() {
                true => format!(
                    "{} Check the date and the time of your Mac.",
                    self.sentence()
                ),
                false => self.sentence(),
            });
        }
        if access == Access::Write && self.is_open() {
            return Error::ConnectionLost(self.sentence());
        }
        if self.code.is_empty() {
            return Error::NotPossible(self.sentence());
        }
        let reasons = self.reasons.iter().enumerate();
        let reasons = reasons.filter(|(_, reason)| reason.is_cause());
        let reasons = reasons.map(|(index, reason)| {
            let text = format!("Change {}: {} ({})", index + 1, reason.message, reason.code);
            text.replace("  ", " ")
        });
        let detail = reasons.collect::<Vec<_>>().join("\n");
        Error::Server(ServerError {
            message: self.sentence(),
            code: self.code,
            detail: (!detail.is_empty()).then_some(detail),
            ..ServerError::default()
        })
    }

    /// Returns the explanation of the server with a sign at its end.
    pub fn sentence(&self) -> String {
        let text = self.message.trim();
        if text.is_empty() {
            return format!(
                "The server did not accept the request. Its status is {}.",
                self.status
            );
        }
        match text.ends_with(['.', '!', '?', ')', ']']) {
            true => text.to_owned(),
            false => format!("{text}."),
        }
    }
}

/// Returns whether an error is about a missing permission.
pub(super) fn is_denied(error: &Error) -> bool {
    matches!(error, Error::Server(error) if DENIED.contains(&error.code.as_str()))
}

/// Finds the line and the column in an explanation such as `Unexpected word at line 1, column 8`.
/// Most explanations have no position.
pub(super) fn location(message: &str) -> Option<(usize, usize)> {
    find_location(message).map(|(location, _)| location)
}

/// Returns an explanation without its line and its column.
pub(super) fn without_location(message: &str) -> String {
    let Some((_, range)) = find_location(message) else {
        return message.to_owned();
    };
    let before = message[..range.start].trim_end();
    let before = before.strip_suffix(" at").unwrap_or(before);
    let before = before.trim_end_matches([' ', ',', ':']);
    format!("{before}{}", &message[range.end..])
}

/// Returns also the part of the explanation with the line and the column.
fn find_location(message: &str) -> Option<((usize, usize), Range<usize>)> {
    let message = message.to_ascii_lowercase();
    message.match_indices("line").find_map(|(index, word)| {
        let (line, rest) = number(&message[index + word.len()..])?;
        let rest = rest.trim_start_matches(|character| " ,:;".contains(character));
        let (column, rest) = number(rest.strip_prefix("column")?)?;
        Some(((line, column), index..message.len() - rest.len()))
    })
}

/// Returns the byte of a statement at a line and a column. Both numbers start at 1, and a column
/// is a character.
pub(super) fn offset(statement: &str, line: usize, column: usize) -> usize {
    let mut lines = statement.split_inclusive('\n');
    let skipped = lines.by_ref().take(line.saturating_sub(1));
    let start: usize = skipped.map(str::len).sum();
    let line = lines.next().unwrap_or_default().trim_end();
    let mut characters = line.char_indices().skip(column.saturating_sub(1));
    let end = characters.next().map_or(line.len(), |(offset, _)| offset);
    start + end
}

/// Reads a number after a space or a colon. Returns also the rest of the text.
fn number(text: &str) -> Option<(usize, &str)> {
    let text = text.trim_start_matches([' ', ':']);
    let end = text.find(|character: char| !character.is_ascii_digit());
    let (number, rest) = text.split_at(end.unwrap_or(text.len()));
    Some((number.parse().ok()?, rest))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read(status: u16, body: &str) -> Rejection {
        Rejection::read(StatusCode::from_u16(status).unwrap(), body.as_bytes())
    }

    fn explain(status: u16, body: &str, access: Access) -> Error {
        read(status, body).explain(access)
    }

    /// The example of the documentation.
    const MISSING: &str = r#"{"__type":"com.amazonaws.dynamodb.v20120810#ResourceNotFoundException",
        "message":"Requested resource not found: Table: tablename not found"}"#;
    const CANCELED: &str = r#"{
        "__type": "com.amazonaws.dynamodb.v20120810#TransactionCanceledException",
        "CancellationReasons": [{"Code": "None"}, {"Code": "ConditionalCheckFailed",
            "Message": "The conditional request failed"}],
        "Message": "Transaction cancelled, please refer cancellation reasons"}"#;

    #[test]
    fn an_error_has_the_code_without_its_namespace() {
        assert_eq!(
            explain(400, MISSING, Access::Read).to_string(),
            "Requested resource not found: Table: tablename not found. (ResourceNotFoundException)"
        );
    }

    #[test]
    fn a_wrong_key_is_a_problem_of_the_sign_in() {
        for code in SIGN_IN {
            let body =
                format!(r#"{{"__type": "com.amazon.coral.service#{code}", "message": "No"}}"#);
            let error = explain(400, &body, Access::Write);
            assert_eq!(error, Error::Authentication("No.".to_owned()));
        }
        let body = r#"{"__type": "com.amazon.coral.service#InvalidSignatureException",
            "message": "Signature expired: 20261231T000000Z is now earlier than 20261231T010000Z"}"#;
        let error = explain(400, body, Access::Read).to_string();
        assert!(
            error.ends_with("Check the date and the time of your Mac."),
            "{error}"
        );
    }

    #[test]
    fn a_failed_condition_is_a_conflict() {
        let error = explain(400, CANCELED, Access::Write);
        assert!(matches!(error, Error::Conflict(_)), "{error:?}");
        let rejection = read(400, CANCELED);
        assert!(!rejection.is_temporary());
        let causes: Vec<bool> = rejection.reasons.iter().map(Reason::is_cause).collect();
        assert_eq!(causes, [false, true]);
    }

    #[test]
    fn a_command_has_the_reasons_of_the_server() {
        let Error::Server(error) = read(400, CANCELED).report(Access::Write) else {
            panic!("the error has another kind");
        };
        assert_eq!(error.code, TRANSACTION);
        assert_eq!(
            error.detail.as_deref(),
            Some("Change 2: The conditional request failed (ConditionalCheckFailed)")
        );
    }

    #[test]
    fn a_position_needs_a_line_and_a_column() {
        for (message, expected) in [
            ("Expected a name at line 1, column 15", Some((1, 15))),
            ("An online check: Line 2: Column: 3.", Some((2, 3))),
            ("Unexpected word at line 2", None),
            (
                "Statement wasn't well formed, can't be processed: Unexpected from source",
                None,
            ),
            ("line column 1", None),
        ] {
            assert_eq!(location(message), expected, "{message}");
        }
    }

    #[test]
    fn an_explanation_is_complete_without_its_position() {
        for (message, expected) in [
            (
                "Can't be processed: Unexpected word at line 1, column 15.",
                "Can't be processed: Unexpected word.",
            ),
            ("An online check: Line 2: Column: 3.", "An online check."),
            (
                "Unexpected \"注文\" at Line 1, Column 3: read the guide",
                "Unexpected \"注文\": read the guide",
            ),
            ("Unexpected word at line 2", "Unexpected word at line 2"),
        ] {
            assert_eq!(without_location(message), expected);
        }
    }

    #[test]
    fn a_pause_helps_only_against_temporary_reasons() {
        let conflict = CANCELED.replace("\"ConditionalCheckFailed\"", "\"TransactionConflict\"");
        assert!(read(400, &conflict).is_temporary());
        let mixed = CANCELED.replace("\"None\"", "\"ThrottlingError\"");
        assert!(!read(400, &mixed).is_temporary());
        let throttled = r#"{"__type": "a#ProvisionedThroughputExceededException"}"#;
        assert!(read(400, throttled).is_temporary());
        assert!(!read(400, throttled).is_open());
        assert!(read(503, "<html>").is_temporary());
        assert!(!read(400, MISSING).is_temporary());
    }

    #[test]
    fn other_answers_have_an_explanation() {
        let error = explain(500, r#"{"__type": "a#InternalServerError"}"#, Access::Write);
        assert!(matches!(error, Error::ConnectionLost(_)), "{error:?}");
        let error = explain(404, "<html>", Access::Write);
        assert!(error.to_string().contains("404"), "{error}");
        let body = "<ErrorResponse><Error><Code>SignatureDoesNotMatch</Code>\
                    <Message>No</Message></Error></ErrorResponse>";
        let error = explain(403, body, Access::Read);
        assert_eq!(error, Error::Authentication("No.".to_owned()));
        let error = explain(
            400,
            r#"{"__type": "a#AccessDeniedException"}"#,
            Access::Read,
        );
        assert!(is_denied(&error), "{error:?}");
    }
}
