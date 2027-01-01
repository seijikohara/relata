//! Sends the requests of one operation of the user.

use std::{sync::Arc, time::Duration};

use bytes::Bytes;
use hyper::Method;
use jiff::Timestamp;
use serde_json::Value;
use tokio::{select, time::sleep};
use tokio_util::sync::CancellationToken;

use super::{
    access,
    api::Api,
    failure::Rejection,
    request::{Message, Read, Write},
    sign::{self, Credentials},
    table::Table,
};
use crate::{Access, Error, connection::lock, http::Request};

/// The pause before the first repetition. Each later pause is twice as long.
const FIRST_PAUSE: Duration = Duration::from_millis(50);
/// The largest number of repetitions for a server with too much work.
const MAX_REPETITIONS: u32 = 5;

/// One operation of the user.
#[derive(Debug)]
pub(super) struct Work<'a> {
    pub api: &'a Api,
    /// Prevents new requests.
    pub token: CancellationToken,
}

impl Work<'_> {
    /// Sends a request that only reads.
    pub async fn read(&self, request: &Read) -> Result<Value, Error> {
        let answer = self.send(request.message()).await?;
        answer.map_err(|rejection| rejection.explain(Access::Read))
    }

    /// Sends a request that can change something. The result contains the answer with an error,
    /// because its reasons belong to the changes of the request.
    pub async fn write(&self, request: &Write) -> Result<Result<Value, Rejection>, Error> {
        self.send(request.message()).await
    }

    /// Describes a table, and keeps the description.
    pub async fn describe(&self, name: &str) -> Result<(Arc<Table>, Value), Error> {
        let mut answer = self.read(&Read::table(name)).await?;
        let description = answer["Table"].take();
        Ok((self.api.learn(Table::read(&description)), description))
    }

    /// Sends a request. If the server does not accept an old access key, the request starts one
    /// more time with the current one.
    async fn send(&self, message: &Message) -> Result<Result<Value, Rejection>, Error> {
        let credentials = lock(&self.api.credentials).clone().ok_or(Error::Closed)?;
        let answer = self.deliver(message, &credentials).await?;
        match &answer {
            Err(rejection) if rejection.is_sign_in() && !rejection.is_wrong_time() => {}
            _ => return Ok(answer),
        }
        self.sign_in(Some(&credentials)).await?;
        let credentials = lock(&self.api.credentials).clone().ok_or(Error::Closed)?;
        self.deliver(message, &credentials).await
    }

    /// Signs in with the current password of the profile. `old` is the access key that the
    /// server did not accept.
    pub async fn sign_in(&self, old: Option<&Arc<Credentials>>) -> Result<(), Error> {
        let _turn = self.api.sign_in.lock().await;
        let current = lock(&self.api.credentials).clone();
        if let (Some(old), Some(current)) = (old, current)
            && !Arc::ptr_eq(old, &current)
        {
            // Another request got a new access key in the meantime.
            return Ok(());
        }
        let connector = &self.api.context.connector;
        let user = connector.profile.server().map_or("", |server| &server.user);
        let credentials = connector
            .sign_in_with(&self.token, async |password| {
                let credentials = access::credentials(user, password, Timestamp::now())?;
                let request = Read::tables(1, None);
                match self.deliver(request.message(), &credentials).await? {
                    // The server knows the user, who can use other operations.
                    Err(rejection) if rejection.is_denied() => Ok(credentials),
                    Err(rejection) => Err(rejection.explain(Access::Read)),
                    Ok(_) => Ok(credentials),
                }
            })
            .await?;
        *lock(&self.api.credentials) = Some(Arc::new(credentials));
        Ok(())
    }

    /// Sends a request until the server accepts or refuses it. After the loss of the connection,
    /// the request starts one more time. A server with too much work gets pauses.
    async fn deliver(
        &self,
        message: &Message,
        credentials: &Credentials,
    ) -> Result<Result<Value, Rejection>, Error> {
        let mut was_lost = false;
        let mut repetitions = 0;
        // Why the server can have performed an earlier copy of a change.
        let mut open = None;
        let is_change = message.access == Access::Write;
        loop {
            let error = match self.exchange(message, credentials).await {
                Ok(Ok(value)) => return Ok(Ok(value)),
                Ok(Err(rejection)) => {
                    let is_temporary = rejection.is_temporary();
                    if is_change && rejection.is_open() {
                        open = Some(rejection.sentence());
                    }
                    if !is_temporary || !message.is_repeatable || repetitions == MAX_REPETITIONS {
                        return match open {
                            Some(reason) if is_temporary || rejection.is_sign_in() => {
                                Err(Error::ConnectionLost(reason))
                            }
                            _ => Ok(Err(rejection)),
                        };
                    }
                    repetitions += 1;
                    match self.pause(repetitions - 1).await {
                        Ok(()) => continue,
                        Err(error) => error,
                    }
                }
                Err(Error::ConnectionLost(reason)) if !was_lost && message.is_repeatable => {
                    was_lost = true;
                    if is_change {
                        open = Some(reason);
                    }
                    continue;
                }
                Err(error) => error,
            };
            return Err(open.map_or(error, Error::ConnectionLost));
        }
    }

    /// Waits before the next copy or the next part of a request. The pause is longer after more
    /// repetitions.
    pub async fn pause(&self, repetitions: u32) -> Result<(), Error> {
        let pause = FIRST_PAUSE * 2_u32.pow(repetitions.min(MAX_REPETITIONS));
        select! {
            biased;
            () = self.token.cancelled() => Err(Error::Canceled),
            () = sleep(pause) => Ok(()),
        }
    }

    /// Sends a request once.
    async fn exchange(
        &self,
        message: &Message,
        credentials: &Credentials,
    ) -> Result<Result<Value, Rejection>, Error> {
        if self.token.is_cancelled() {
            return Err(Error::Canceled);
        }
        let client = &self.api.client;
        let request = Request {
            method: Method::POST,
            path: "/".to_owned(),
            headers: sign::headers(
                credentials,
                &self.api.region,
                client.host(),
                &message.operation,
                message.body.as_bytes(),
                Timestamp::now(),
            )?,
            authorization: None,
            body: Bytes::from(message.body.clone()),
        };
        let response = client.send(&request, &self.token).await?;
        let status = response.status;
        let body = response.body.bytes().await?;
        if !status.is_success() {
            return Ok(Err(Rejection::read(status, &body)));
        }
        serde_json::from_slice(&body).map(Ok).map_err(|error| {
            let text = format!("Yorozu cannot read the answer of the server: {error}.");
            match message.access {
                Access::Read => Error::NotPossible(text),
                Access::Write => Error::Incomplete(text),
            }
        })
    }
}
