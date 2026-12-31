//! Sends the statements of one operation of the user.

use std::{cell::Cell, ops::ControlFlow, sync::Arc};

use hyper::{Method, StatusCode, header::HeaderValue};
use tokio_util::sync::CancellationToken;

use super::{
    answer::{Splitter, Summary, is_stop},
    api::Api,
    message::{AFFINITY, Effect, Reply, Request, Settings, Statement, Version, path},
};
use crate::{Access, Data, Error, connection::lock, http::Authorization};

/// The parts of the codes for bookmarks that the server does not accept, for example
/// after an administrator restored the database.
const BOOKMARK_CODES: [&str; 2] = ["Bookmark", "bookmark"];
/// The code for a statement that the server cannot read.
const SYNTAX_ERROR: &str = "Neo.ClientError.Statement.SyntaxError";

/// Receives the names of the columns and the next rows. The first call can have no rows.
pub(super) type OnRows<'a> = dyn FnMut(&Arc<[String]>, Vec<Vec<Data>>) -> ControlFlow<()> + 'a;

/// One operation of the user. All its transactions have the same tag.
#[derive(Debug)]
pub(super) struct Work<'a> {
    pub api: &'a Api,
    pub tag: String,
    /// Prevents new requests.
    pub token: CancellationToken,
    /// Whether an answer was missing or had no explanation. The server can still run the
    /// statement of the request.
    pub is_unclear: Cell<bool>,
}

impl Work<'_> {
    pub fn version(&self) -> Version {
        self.api.version.get().copied().unwrap_or_default()
    }

    /// Runs a statement in a transaction of its own, and returns all rows.
    pub async fn rows(
        &self,
        database: &str,
        statement: &Statement,
    ) -> Result<Vec<Vec<Data>>, Error> {
        let mut rows = Vec::new();
        self.run(database, statement, &mut |_, next| {
            rows.extend(next);
            ControlFlow::Continue(())
        })
        .await?;
        Ok(rows)
    }

    /// Runs a statement in a transaction of its own. Returns nothing if `on_rows` stopped
    /// the answer. The server then ends the statement.
    pub async fn run(
        &self,
        database: &str,
        statement: &Statement,
        on_rows: &mut OnRows<'_>,
    ) -> Result<Option<Summary>, Error> {
        let mut can_repeat = true;
        loop {
            let mut has_output = false;
            let request = self.request(database, statement);
            let reply = self
                .send(&request, &mut |columns, rows| {
                    has_output = true;
                    on_rows(columns, rows)
                })
                .await;
            let is_repeatable = match &reply {
                // The server can have performed a change before the connection ended.
                Err(Error::ConnectionLost(_)) => statement.access == Access::Read && !has_output,
                Err(error) => self.forget_bookmarks(database, error),
                Ok(_) => false,
            };
            if can_repeat && is_repeatable {
                can_repeat = false;
                continue;
            }
            let reply = reply.map_err(|error| match statement.effect {
                Effect::Parts => self.incomplete(error),
                _ => error,
            })?;
            if let Some(summary) = &reply.summary {
                self.remember(database, statement.access, summary);
            } else {
                // The server notices the closed connection only when it sends more rows.
                let other = self.api.background();
                let end = Box::pin(other.terminate(&self.tag)).await;
                if let Err(error) = end {
                    log::debug!("The result stays open: {error}");
                }
            }
            return Ok(reply.summary);
        }
    }

    /// Adds to an explanation of the server that a part of the changes can be there.
    fn incomplete(&self, error: Error) -> Error {
        match &error {
            _ if is_stop(&error) && self.token.is_cancelled() => {
                Error::Incomplete(Error::Canceled.to_string())
            }
            // The server reads the complete statement before it starts.
            Error::Server(problem) if problem.code == SYNTAX_ERROR => error,
            Error::Server(problem) => {
                let text = problem.to_string();
                Error::Incomplete(format!("{}.", text.trim_end_matches('.')))
            }
            _ => error,
        }
    }

    /// Creates the request for a statement in a transaction of its own.
    pub fn request(&self, database: &str, statement: &Statement) -> Request {
        let bookmarks = self.bookmarks(database);
        let settings = self.settings(&bookmarks);
        let request = Request::new(Method::POST, path(database), self.version())
            .starting(statement.access, &settings)
            .running(statement, &settings);
        Request {
            effect: statement.effect,
            ..request
        }
    }

    pub fn settings<'b>(&'b self, bookmarks: &'b [String]) -> Settings<'b> {
        Settings {
            version: self.version(),
            tag: &self.tag,
            bookmarks,
        }
    }

    pub fn bookmarks(&self, database: &str) -> Vec<String> {
        let bookmarks = lock(&self.api.bookmarks);
        bookmarks.get(database).cloned().unwrap_or_default()
    }

    /// Keeps the bookmarks of a change. A read can have older ones.
    pub fn remember(&self, database: &str, access: Access, summary: &Summary) {
        if let (Access::Write, Some(bookmarks)) = (access, &summary.bookmarks) {
            lock(&self.api.bookmarks).insert(database.to_owned(), bookmarks.clone());
        }
    }

    /// Removes the bookmarks if they caused an error. Returns whether it removed some.
    pub fn forget_bookmarks(&self, database: &str, error: &Error) -> bool {
        let Error::Server(error) = error else {
            return false;
        };
        let is_cause = BOOKMARK_CODES.iter().any(|part| error.code.contains(part));
        is_cause && lock(&self.api.bookmarks).remove(database).is_some()
    }

    /// Sends a request. If the server rejects an old password, the request starts one more
    /// time with the current one.
    pub async fn send(&self, request: &Request, on_rows: &mut OnRows<'_>) -> Result<Reply, Error> {
        let authorization = lock(&self.api.authorization).clone();
        match self.exchange(request, authorization, on_rows).await {
            Err(Error::Authentication(_)) => {
                self.sign_in().await?;
                let authorization = lock(&self.api.authorization).clone();
                self.exchange(request, authorization, on_rows).await
            }
            result => result,
        }
    }

    /// Sends a request once, and returns the answer with its rows.
    pub async fn collect(
        &self,
        request: &Request,
        authorization: Option<Authorization>,
    ) -> Result<Reply, Error> {
        let mut rows = Vec::new();
        let on_rows = &mut |_: &Arc<[String]>, next| {
            rows.extend(next);
            ControlFlow::Continue(())
        };
        let reply = self.exchange(request, authorization, on_rows).await?;
        Ok(Reply { rows, ..reply })
    }

    async fn exchange(
        &self,
        request: &Request,
        authorization: Option<Authorization>,
        on_rows: &mut OnRows<'_>,
    ) -> Result<Reply, Error> {
        if self.token.is_cancelled() {
            return Err(Error::Canceled);
        }
        let http = request.to_http(authorization);
        let response = self.api.client.send(&http, &self.token).await;
        let response = response.map_err(|error| match error {
            Error::ConnectionLost(_) => self.cut(request, error),
            error => error,
        })?;
        let status = response.status;
        let affinity: Option<HeaderValue> = response.headers.get(AFFINITY).cloned();
        let mut body = response.body;
        if !status.is_success() {
            let body = body.bytes().await;
            let body = body.map_err(|error| self.cut(request, error))?;
            return Err(self.rejection(status, &body, request));
        }
        let mut splitter = Splitter::default();
        let mut reply = Reply {
            affinity,
            ..Reply::default()
        };
        let mut has_columns = false;
        loop {
            let chunk = body.chunk().await;
            let Some(chunk) = chunk.map_err(|error| self.cut(request, error))? else {
                break;
            };
            let rows = splitter.push(&chunk);
            let rows = rows.map_err(|error| self.unreadable(request, error))?;
            let Some(columns) = splitter.fields() else {
                continue;
            };
            if (!has_columns || !rows.is_empty()) && on_rows(&columns, rows).is_break() {
                return Ok(reply);
            }
            has_columns = true;
            reply.columns = columns;
        }
        let summary = splitter.finish();
        let summary = summary.map_err(|error| self.unreadable(request, error))?;
        if let Some(problem) = summary.errors.first() {
            return Err(problem.explain(&request.text, &request.origin));
        }
        reply.summary = Some(summary);
        Ok(reply)
    }

    /// Creates the error for a request without the end of its answer.
    fn cut(&self, request: &Request, error: Error) -> Error {
        self.is_unclear.set(true);
        request.effect.cut(error)
    }

    /// Creates the error for an answer in another format.
    fn unreadable(&self, request: &Request, error: Error) -> Error {
        self.is_unclear.set(true);
        request.effect.unclear(error.to_string(), error)
    }

    /// Creates the error for an answer with the status of a failure.
    fn rejection(&self, status: StatusCode, body: &[u8], request: &Request) -> Error {
        let error = rejection(status, body, request);
        // A server between Yorozu and Neo4j can stop to wait for the answer.
        if status.is_server_error() && matches!(error, Error::NotPossible(_)) {
            self.is_unclear.set(true);
            let status = status.as_u16();
            let reason = format!("The server answered with the status {status}.");
            return request.effect.unclear(reason, error);
        }
        error
    }
}

/// Explains an answer with the status of a failure.
fn rejection(status: StatusCode, body: &[u8], request: &Request) -> Error {
    let summary = Summary::read(body).ok();
    if let Some(problem) = summary.and_then(|summary| summary.errors.into_iter().next()) {
        return problem.explain(&request.text, &request.origin);
    }
    // The answer does not come from the Query API.
    let text = match status {
        StatusCode::NOT_FOUND => "The server has no Query API. Yorozu needs Neo4j 5.25 or later. \
                                  Add QUERY_API_ENDPOINTS to the setting \
                                  server.http_enabled_modules, and restart the server."
            .to_owned(),
        StatusCode::UNAUTHORIZED => {
            let text = "The server needs a user name and a password.";
            return Error::Authentication(text.to_owned());
        }
        // The server explains nothing if its certificate does not contain the header `Host`.
        StatusCode::BAD_REQUEST if body.is_empty() => {
            "The server did not accept the request. With encryption, the host of this connection \
             must be a name in the certificate of the server."
                .to_owned()
        }
        status => format!("The server did not accept the request. Its status is {status}."),
    };
    Error::NotPossible(text)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_rejection_has_an_explanation() {
        let explain = |status, body: &str| {
            let request = Request::new(Method::POST, path("neo4j"), Version::default());
            rejection(status, body.as_bytes(), &request)
        };
        let error = explain(StatusCode::NOT_FOUND, "");
        assert!(error.to_string().contains("QUERY_API_ENDPOINTS"), "{error}");
        let error = explain(StatusCode::BAD_REQUEST, "");
        assert!(error.to_string().contains("certificate"), "{error}");
        let error = explain(StatusCode::BAD_GATEWAY, "<html>");
        assert!(error.to_string().contains("502 Bad Gateway"), "{error}");
        let body = r#"{"errors":[{"code":"a.b","message":"No."}]}"#;
        let error = explain(StatusCode::BAD_REQUEST, body);
        assert_eq!(error.to_string(), "No. (a.b)");
        let error = explain(StatusCode::UNAUTHORIZED, "");
        assert!(matches!(error, Error::Authentication(_)));
    }
}
