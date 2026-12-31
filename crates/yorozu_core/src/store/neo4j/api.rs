//! Signs in to a server, runs the work of the user, and ends it after a cancellation.

use std::{
    cell::Cell,
    collections::HashMap,
    process,
    sync::{
        Mutex, OnceLock, PoisonError, RwLock,
        atomic::{AtomicU64, Ordering},
    },
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use tokio::{select, time::sleep};
use tokio_util::sync::CancellationToken;

use super::{
    message::{Reply, Statement, Version},
    work::Work,
};
use crate::{
    Access, Control, Data, Error, ServerInfo,
    connection::lock,
    http::{Authorization, Client},
    link::CANCEL_TIMEOUT,
    store::Context,
};

/// The database with the settings of the server. Every server has it.
pub(super) const SYSTEM: &str = "system";
/// The database of a new installation.
const DEFAULT_DATABASE: &str = "neo4j";
/// The user of a new installation, for a profile with only a password.
const DEFAULT_USER: &str = "neo4j";
/// The oldest version with the Query API in its default configuration.
const OLDEST_VERSION: Version = Version(5, 25);
/// The time between two attempts to end the transactions of an operation. A request can
/// start its transaction shortly after the first attempt.
const STOP_INTERVAL: Duration = Duration::from_millis(100);
/// The first component is the database itself. Another one is the language.
const COMPONENTS: &str = "CALL dbms.components() YIELD name, versions";

/// The access to one server.
#[derive(Debug)]
pub(super) struct Api {
    context: Context,
    pub client: Client,
    pub authorization: Mutex<Option<Authorization>>,
    /// Missing until the first sign-in.
    pub version: OnceLock<Version>,
    /// The last change of each database. A server of a cluster waits for it before it
    /// reads.
    pub bookmarks: Mutex<HashMap<String, Vec<String>>>,
    /// The start of the names for the operations. No other app uses it.
    tag: String,
    count: AtomicU64,
    /// Every operation holds a lock for reading. The end of the store waits for the
    /// cancellation of the operations.
    running: RwLock<()>,
}

impl Api {
    /// Signs in, and describes the server.
    pub fn open(context: Context, control: &Control) -> Result<(Self, ServerInfo), Error> {
        let time = SystemTime::now().duration_since(UNIX_EPOCH);
        let time = time.unwrap_or_default().as_nanos();
        let api = Self {
            client: Client::new(context.connector.clone())?,
            context,
            authorization: Mutex::default(),
            version: OnceLock::new(),
            bookmarks: Mutex::default(),
            tag: format!("yorozu-{:x}-{time:x}", process::id()),
            count: AtomicU64::default(),
            running: RwLock::default(),
        };
        let info = api.run(control, Access::Read, async |work| {
            let info = work.sign_in().await?;
            let database = match api.database_of_profile() {
                Some(name) => name.to_owned(),
                None => home(work).await,
            };
            Ok(ServerInfo {
                database: Some(database),
                ..info
            })
        })?;
        Ok((api, info))
    }

    /// Returns the name of the database in the profile.
    pub fn database_of_profile(&self) -> Option<&str> {
        let server = self.context.connector.profile.server()?;
        let name = server.database.as_deref()?.trim();
        (!name.is_empty()).then_some(name)
    }

    /// Runs work in the thread of the caller. After a cancellation, the server ends the
    /// transactions of the work.
    ///
    /// A change that ended before the cancellation is done, so its result is not an error.
    pub fn run<T>(
        &self,
        control: &Control,
        access: Access,
        work: impl AsyncFnOnce(&Work<'_>) -> Result<T, Error>,
    ) -> Result<T, Error> {
        let _running = self.running.read().unwrap_or_else(PoisonError::into_inner);
        let token = self.context.connector.shutdown.child_token();
        let count = self.count.fetch_add(1, Ordering::Relaxed);
        let handle = Work {
            api: self,
            // The sign at the end separates the numbers 1 and 12.
            tag: format!("{}-{count}.", self.tag),
            token: token.clone(),
        };
        let is_running = Cell::new(false);
        let mut running = Box::pin(async {
            is_running.set(true);
            let result = work(&handle).await;
            is_running.set(false);
            result
        });
        let result = self.context.executor.run(control, async {
            // The token also stops the password command and the start of the SSH tunnel,
            // because they block the thread.
            let watch = tokio::spawn({
                let (control, token) = (control.clone(), token.clone());
                async move {
                    control.canceled().await;
                    token.cancel();
                }
            });
            let result = (&mut running).await;
            watch.abort();
            result
        });
        let Err(reason @ (Error::Canceled | Error::Closed)) = result else {
            return result;
        };
        // The store can be closed before the work starts, and the work can end with this
        // reason by itself.
        if !is_running.get() {
            return Err(reason);
        }
        token.cancel();
        let mut end = None;
        let mut failure = None;
        self.context.executor.finish(CANCEL_TIMEOUT, async {
            select! {
                biased;
                result = &mut running => end = Some(result),
                error = self.stop(&handle.tag) => failure = Some(error),
            }
        });
        match end {
            Some(Ok(value)) if access == Access::Write => Ok(value),
            // The server can have performed the change.
            Some(Err(error @ (Error::ConnectionLost(_) | Error::CommitUnknown)))
                if access == Access::Write =>
            {
                Err(error)
            }
            Some(_) => Err(reason),
            None => Err(Error::CancelFailed(failure.map_or_else(
                || "The server did not end the statement in time.".to_owned(),
                |error| error.to_string(),
            ))),
        }
    }

    /// Ends the transactions of an operation again and again. Returns only a failure.
    async fn stop(&self, tag: &str) -> Error {
        let work = self.background();
        loop {
            sleep(STOP_INTERVAL).await;
            if let Err(error) = work.terminate(tag).await {
                return error;
            }
        }
    }

    /// Creates a handle that a cancellation does not stop.
    pub fn background(&self) -> Work<'_> {
        Work {
            api: self,
            tag: format!("{}-end.", self.tag),
            token: CancellationToken::new(),
        }
    }

    /// Waits for the end of the operations, and closes the connections.
    pub fn close(&self) {
        drop(self.running.write().unwrap_or_else(PoisonError::into_inner));
        self.client.close();
    }
}

impl Work<'_> {
    /// Signs in with the current password of the profile.
    pub async fn sign_in(&self) -> Result<ServerInfo, Error> {
        let api = self.api;
        let connector = &api.context.connector;
        let user = connector.profile.server().map_or("", |server| &server.user);
        let database = api.database_of_profile().unwrap_or(SYSTEM);
        let statement = Statement::read(COMPONENTS);
        let (authorization, reply) = connector
            .sign_in_with(&self.token, async |password| {
                let authorization = match (user, password) {
                    ("", None) => None,
                    ("", Some(password)) => Some(Authorization::basic(DEFAULT_USER, password)),
                    (user, password) => {
                        let password = password.cloned().unwrap_or_default();
                        Some(Authorization::basic(user, &password))
                    }
                };
                let request = self.request(database, &statement);
                let reply = self.collect(&request, authorization.clone()).await?;
                Ok((authorization, reply))
            })
            .await?;
        let info = describe(&reply)?;
        let version = Version::read(&info.version);
        if version < OLDEST_VERSION {
            return Err(Error::NotPossible(format!(
                "Yorozu needs Neo4j 5.25 or later. The version of the server is {}.",
                info.version
            )));
        }
        let _ = api.version.set(version);
        *lock(&api.authorization) = authorization;
        Ok(info)
    }

    /// Asks the server to end the running transactions with a tag.
    pub async fn terminate(&self, tag: &str) -> Result<(), Error> {
        let condition = match self.version().has_metadata() {
            true => "metaData.yorozu = $tag",
            false => "currentQuery CONTAINS $tag",
        };
        // The statement contains the tag only as a parameter, so it does not find itself.
        let text = format!(
            "SHOW TRANSACTIONS YIELD transactionId, metaData, currentQuery WHERE {condition} \
             RETURN transactionId"
        );
        let statement = Statement::read(&text).with("tag", tag);
        for row in self.rows(SYSTEM, &statement).await? {
            if let Some(id) = row.first().and_then(|id| id.as_text()) {
                let statement = Statement::read("TERMINATE TRANSACTIONS $id").with("id", id);
                self.rows(SYSTEM, &statement).await?;
            }
        }
        Ok(())
    }
}

/// Finds the database of a user who did not choose one.
async fn home(work: &Work<'_>) -> String {
    let statement = Statement::read("SHOW HOME DATABASE YIELD name");
    let rows = work.rows(SYSTEM, &statement).await.unwrap_or_default();
    let name = rows.first().and_then(|row| row.first()?.as_text());
    name.unwrap_or(DEFAULT_DATABASE).to_owned()
}

fn describe(reply: &Reply) -> Result<ServerInfo, Error> {
    let component = reply.rows.iter().find_map(|row| {
        let [name, versions] = row.as_slice() else {
            return None;
        };
        let Data::Array(versions) = versions else {
            return None;
        };
        let is_database = name.as_text()?.starts_with("Neo4j");
        let version = versions.first()?.as_text()?;
        is_database.then(|| version.to_owned())
    });
    let version = component.ok_or_else(|| {
        Error::NotPossible("The server is not Neo4j. Yorozu supports only Neo4j.".to_owned())
    })?;
    Ok(ServerInfo {
        product: "Neo4j".to_owned(),
        version,
        database: None,
    })
}
