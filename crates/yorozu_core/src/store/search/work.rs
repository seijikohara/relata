//! Sends the requests of one operation of the user.

use std::cell::Cell;

use bytes::Bytes;
use hyper::{
    HeaderMap, StatusCode,
    header::{self, HeaderName, HeaderValue},
};
use secrecy::SecretString;
use tokio_util::sync::CancellationToken;

use super::{
    access,
    api::Api,
    failure, json,
    product::{self, Release},
    request::{Checked, Message, Read, Write},
};
use crate::{
    Access, Data, Error, ServerInfo,
    connection::lock,
    http::{Authorization, Request},
};

/// The header that connects a request with its operation in the list of the server.
const OPERATION: HeaderName = HeaderName::from_static("x-opaque-id");
const JSON: HeaderValue = HeaderValue::from_static("application/json");
/// One value of JSON in each line.
const JSON_LINES: HeaderValue = HeaderValue::from_static("application/x-ndjson");

/// One operation of the user. All its requests have the same tag.
#[derive(Debug)]
pub(super) struct Work<'a> {
    pub api: &'a Api,
    pub tag: String,
    /// Prevents new requests.
    pub token: CancellationToken,
    /// Whether a request has no complete answer yet.
    pub is_waiting: Cell<bool>,
    /// Whether the last request runs a statement with SQL or PPL.
    pub is_statement: Cell<bool>,
}

/// The complete answer to a request.
#[derive(Debug)]
pub(super) struct Answer {
    pub status: StatusCode,
    pub headers: HeaderMap,
    pub body: Vec<u8>,
}

impl Work<'_> {
    /// Returns the product. Before the sign-in, the version is unknown.
    pub fn release(&self) -> Result<Release, Error> {
        self.api.release()
    }

    /// Sends a request that only reads, and returns the JSON of the answer.
    pub async fn read(&self, request: &Read) -> Result<Data, Error> {
        json::read(&self.fetch(request).await?.body)
    }

    /// Sends a request that only reads. After the loss of the connection, the request starts
    /// one more time.
    pub async fn fetch(&self, request: &Read) -> Result<Answer, Error> {
        match self.send(request.message(), Access::Read).await {
            Err(Error::ConnectionLost(_)) => self.send(request.message(), Access::Read).await,
            result => result,
        }
    }

    /// Reads one document. Returns `None` if the index does not contain it.
    pub async fn find(&self, request: &Read) -> Result<Option<Data>, Error> {
        let answer = match self.attempt(request.message()).await {
            Err(Error::ConnectionLost(_)) => self.attempt(request.message()).await,
            result => result,
        }?;
        if answer.status.is_success() {
            return json::read(&answer.body).map(Some);
        }
        let is_missing = json::read(&answer.body)
            .is_ok_and(|description| json::is(description.get("found"), false));
        match is_missing {
            true => Ok(None),
            false => Err(failure::explain(answer.status, &answer.body, Access::Read)),
        }
    }

    /// Sends a request that can change something, and returns the JSON of the answer.
    pub async fn write(&self, request: &Write) -> Result<Data, Error> {
        let answer = self.send(request.message(), Access::Write).await?;
        json::read(&answer.body).map_err(|error| Error::Incomplete(error.to_string()))
    }

    /// Sends a request of the user, and returns the answer with any status. After the loss of
    /// the connection, a request that only reads starts one more time.
    pub async fn ask(&self, request: &Checked) -> Result<Answer, Error> {
        match self.attempt(request.message()).await {
            Err(Error::ConnectionLost(_)) if request.is_repeatable() => {
                self.attempt(request.message()).await
            }
            result => result,
        }
    }

    async fn send(&self, message: &Message, access: Access) -> Result<Answer, Error> {
        let answer = self.attempt(message).await?;
        match answer.status.is_success() {
            true => Ok(answer),
            false => Err(failure::explain(answer.status, &answer.body, access)),
        }
    }

    /// Sends a request, and returns the answer with any status. If the server rejects an old
    /// password, the request starts one more time with the current one.
    async fn attempt(&self, message: &Message) -> Result<Answer, Error> {
        let authorization = lock(&self.api.authorization).clone();
        let mut answer = self.exchange(message, authorization).await?;
        if answer.status == StatusCode::UNAUTHORIZED {
            self.sign_in().await?;
            let authorization = lock(&self.api.authorization).clone();
            answer = self.exchange(message, authorization).await?;
        }
        Ok(answer)
    }

    /// Sends a request once, and returns the answer with any status.
    async fn exchange(
        &self,
        message: &Message,
        authorization: Option<Authorization>,
    ) -> Result<Answer, Error> {
        if self.token.is_cancelled() {
            return Err(Error::Canceled);
        }
        let tag = HeaderValue::from_str(&self.tag).map_err(|_| Error::Closed)?;
        let mut headers = vec![(header::ACCEPT, JSON), (OPERATION, tag)];
        if message.body.is_some() {
            let kind = if message.is_lines { JSON_LINES } else { JSON };
            headers.push((header::CONTENT_TYPE, kind));
        }
        let request = Request {
            method: message.method.clone(),
            path: message.path.clone(),
            headers,
            authorization,
            body: Bytes::from(message.body.clone().unwrap_or_default()),
        };
        self.is_statement.set(access::is_statement(message));
        self.is_waiting.set(true);
        let result = async {
            let response = self.api.client.send(&request, &self.token).await?;
            Ok(Answer {
                status: response.status,
                headers: response.headers,
                body: response.body.bytes().await?,
            })
        };
        let result = result.await;
        // The server can continue the request after the loss of the connection.
        let is_lost = matches!(result, Err(Error::ConnectionLost(_)));
        self.is_waiting.set(is_lost);
        result
    }

    /// Signs in with the current password of the profile.
    pub async fn sign_in(&self) -> Result<ServerInfo, Error> {
        let api = self.api;
        let connector = &api.context.connector;
        let user = connector.profile.server().map_or("", |server| &server.user);
        let (authorization, release, info) = connector
            .sign_in_with(&self.token, async |password| {
                let authorization = authorization(user, password)?;
                let request = Read::info();
                let answer = self.exchange(request.message(), authorization.clone());
                let answer = answer.await?;
                let (release, info) =
                    product::describe(answer.status, &answer.headers, &answer.body)?;
                Ok((authorization, release, info))
            })
            .await?;
        let _ = api.release.set(release);
        *lock(&api.authorization) = authorization;
        Ok(info)
    }

    /// Asks the server to end the operations with a tag. Returns the number of the
    /// operations that still run.
    pub async fn terminate(&self, tag: &str) -> Result<usize, Error> {
        let answer = self.read(&Read::tasks()).await?;
        if !json::list_at(&answer, &["node_failures"]).is_empty() {
            return Err(Error::NotPossible(
                "A node of the cluster did not list its operations.".to_owned(),
            ));
        }
        let tasks = Task::of(&answer, tag);
        for task in tasks.iter().filter(|task| task.can_end) {
            match self.read(&Read::cancel_task(&task.id)).await {
                // The operation can end before the request arrives.
                Err(Error::Server(error)) if error.code == "resource_not_found_exception" => {}
                result => {
                    result?;
                }
            }
        }
        Ok(tasks.len())
    }
}

/// An operation that the server performs.
#[derive(Debug, PartialEq, Eq)]
struct Task {
    id: String,
    /// Whether the server accepts a cancellation. The parts of an operation end together
    /// with it, but a part can also continue after the end of the operation.
    can_end: bool,
}

impl Task {
    /// Finds the operations with a tag in the list of the server.
    fn of(answer: &Data, tag: &str) -> Vec<Self> {
        let tasks = json::list_at(answer, &["tasks"]);
        let ids: Vec<String> = tasks.iter().map(identifier).collect();
        tasks
            .iter()
            .zip(&ids)
            .filter(|(task, _)| json::text_at(task, &["headers", "X-Opaque-Id"]) == Some(tag))
            .map(|(task, id)| {
                let parent = json::text_at(task, &["parent_task_id"]);
                let has_parent = parent.is_some_and(|parent| ids.iter().any(|id| id == parent));
                Self {
                    id: id.clone(),
                    can_end: json::is(task.get("cancellable"), true)
                        && !json::is(task.get("cancelled"), true)
                        && !has_parent,
                }
            })
            .collect()
    }
}

/// Returns the name of an operation in the list of the server.
fn identifier(task: &Data) -> String {
    let node = json::text_at(task, &["node"]).unwrap_or_default();
    let number = task.get("id").map(json::plain).unwrap_or_default();
    format!("{node}:{number}")
}

/// Creates the value for the sign-in. A password without a user name is an API key.
fn authorization(
    user: &str,
    password: Option<&SecretString>,
) -> Result<Option<Authorization>, Error> {
    match (user, password) {
        ("", None) => Ok(None),
        ("", Some(key)) => Authorization::api_key(key).map(Some).ok_or_else(|| {
            Error::Authentication(
                "The API key contains a character that no key contains. Copy the key again. For \
                 a password, add the user name."
                    .to_owned(),
            )
        }),
        (user, password) => {
            let password = password.cloned().unwrap_or_default();
            Ok(Some(Authorization::basic(user, &password)))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_operations_with_the_tag_end() {
        let answer = r#"{"tasks": [
            {"node": "n1", "id": 7, "action": "indices:data/write/update/byquery",
             "cancellable": true, "cancelled": false, "headers": {"X-Opaque-Id": "y-1."}},
            {"node": "n2", "id": 8, "action": "indices:data/read/search", "cancellable": true,
             "parent_task_id": "n1:7", "headers": {"X-Opaque-Id": "y-1."}},
            {"node": "n1", "id": 9, "cancellable": true, "cancelled": true,
             "headers": {"X-Opaque-Id": "y-1."}},
            {"node": "n1", "id": 10, "cancellable": true, "headers": {"X-Opaque-Id": "y-12."}},
            {"node": "n1", "id": 11, "cancellable": true, "headers": {}},
            {"node": "n2", "id": 12, "action": "indices:data/read/search", "cancellable": true,
             "parent_task_id": "n1:6", "headers": {"X-Opaque-Id": "y-1."}}]}"#;
        let tasks = Task::of(&Data::parse(answer).unwrap(), "y-1.");
        let tasks: Vec<(&str, bool)> = tasks
            .iter()
            .map(|task| (task.id.as_str(), task.can_end))
            .collect();
        let expected = [
            ("n1:7", true),
            ("n2:8", false),
            ("n1:9", false),
            // The list does not contain the parent of the operation.
            ("n2:12", true),
        ];
        assert_eq!(tasks, expected);
    }

    #[test]
    fn a_password_without_a_user_is_an_api_key() {
        let secret = SecretString::from("VnVhQ2ZHY0JDZGJrUW0tZTVhT3g6dWkybHAyYXhUTm1z");
        assert_eq!(authorization("", None), Ok(None));
        let key = authorization("", Some(&secret)).unwrap();
        assert_eq!(key, Authorization::api_key(&secret));
        assert_ne!(key, authorization("elastic", Some(&secret)).unwrap());
        assert!(!format!("{key:?}").contains("VnVh"));
        let error = authorization("", Some(&"a\nb".into())).unwrap_err();
        assert!(matches!(error, Error::Authentication(_)), "{error:?}");
        assert!(authorization("elastic", None).unwrap().is_some());
    }
}
