//! Runs several statements in one transaction.

use std::ops::ControlFlow;

use hyper::{
    Method,
    header::{HeaderName, HeaderValue},
};

use super::{
    message::{AFFINITY, Request, Statement, path},
    work::Work,
};
use crate::{Access, Data, Error};

/// An open transaction for changes. The server discards the changes if nobody commits them
/// within its time limit.
#[derive(Debug)]
pub(super) struct Transaction<'a> {
    work: &'a Work<'a>,
    pub database: &'a str,
    path: String,
    /// Sends the next requests to the same server of a cluster.
    affinity: Option<(HeaderName, HeaderValue)>,
}

impl<'a> Transaction<'a> {
    pub async fn begin(work: &'a Work<'a>, database: &'a str) -> Result<Self, Error> {
        let base = format!("{}/tx", path(database));
        let start = async || {
            let bookmarks = work.bookmarks(database);
            let request = Request::new(Method::POST, base.clone(), work.version())
                .starting(Access::Write, &work.settings(&bookmarks));
            work.send(&request, &mut |_, _| ControlFlow::Continue(()))
                .await
        };
        let reply = match start().await {
            Err(error) if work.forget_bookmarks(database, &error) => start().await?,
            reply => reply?,
        };
        let transaction = reply.summary.and_then(|summary| summary.transaction);
        let id = transaction.ok_or_else(|| {
            Error::NotPossible("The server did not start a transaction.".to_owned())
        })?;
        Ok(Self {
            work,
            database,
            path: format!("{base}/{}", id.id),
            affinity: reply.affinity.map(|value| (AFFINITY, value)),
        })
    }

    fn request(&self, method: Method, part: &str) -> Request {
        let path = format!("{}{part}", self.path);
        let mut request = Request::new(method, path, self.work.version());
        request.headers.extend(self.affinity.clone());
        request
    }

    /// Runs a statement, and returns its rows.
    pub async fn rows(&self, statement: &Statement) -> Result<Vec<Vec<Data>>, Error> {
        let request = self
            .request(Method::POST, "")
            .running(statement, &self.work.settings(&[]));
        let mut rows = Vec::new();
        self.work
            .send(&request, &mut |_, next| {
                rows.extend(next);
                ControlFlow::Continue(())
            })
            .await?;
        Ok(rows)
    }

    /// Saves the changes. A cancellation does not stop a request that started.
    pub async fn commit(self) -> Result<(), Error> {
        if self.work.token.is_cancelled() {
            self.roll_back().await;
            return Err(Error::Canceled);
        }
        let request = self.request(Method::POST, "/commit");
        let work = self.work.api.background();
        let reply = work
            .send(&request, &mut |_, _| ControlFlow::Continue(()))
            .await
            .map_err(|error| match error {
                Error::ConnectionLost(_) => Error::CommitUnknown,
                error => error,
            })?;
        if let Some(summary) = &reply.summary {
            self.work.remember(self.database, Access::Write, summary);
        }
        Ok(())
    }

    /// Discards the changes. After a failure, the server discards them by itself later.
    pub async fn roll_back(self) {
        let request = self.request(Method::DELETE, "");
        let work = self.work.api.background();
        let result = work
            .send(&request, &mut |_, _| ControlFlow::Continue(()))
            .await;
        if let Err(error) = result {
            log::debug!("The transaction is already over: {error}");
        }
    }
}
