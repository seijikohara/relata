//! A sign-in at a server or at a group of servers.

use std::{sync::Arc, time::Duration};

use mongodb::{
    Client,
    bson::{Bson, Document, doc},
    event::EventHandler,
    options::{RunCommandOptions, SelectionCriteria},
};
use secrecy::SecretString;
use tempfile::NamedTempFile;
use tokio::{select, task::JoinSet};

use super::{failure, health::Health, settings};
use crate::{Cluster, Error, ServerInfo};

/// The database with the commands for the whole server.
pub(super) const ADMIN: &str = "admin";
/// The reason if all servers answer, but the driver selects none of them.
const NO_SERVER: &str = "The servers answer, but none of them can perform the operation. The \
     group has no primary server now, or an option of the connection excludes all servers.";

/// A client of the driver. The client owns the network connections, and it opens a new
/// one if the old one ended.
pub(super) struct Link {
    pub client: Client,
    /// The local port of the SSH tunnel that the client uses.
    pub proxy: Option<u16>,
    pub info: ServerInfo,
    /// Whether the server can perform more than one change together.
    pub has_transactions: bool,
    /// The servers that a read can use, as the options of the connection say.
    pub readers: Option<SelectionCriteria>,
    /// The guarantees for a read and for a change, as the options of the connection say.
    pub read_concern: Option<Bson>,
    pub write_concern: Option<Bson>,
    pub health: Arc<Health>,
    /// The driver reads the file for each new network connection.
    _authorities: Option<NamedTempFile>,
}

impl Link {
    /// Signs in. The caller limits the time.
    pub async fn connect(
        cluster: &Cluster,
        password: Option<&SecretString>,
        proxy: Option<u16>,
        limit: Duration,
    ) -> Result<Self, Error> {
        let settings::Settings {
            mut options,
            authorities,
        } = settings::create(cluster, password, proxy, limit).await?;
        let health = Arc::new(Health::default());
        options.sdam_event_handler = Some(EventHandler::Callback(Arc::new({
            let health = health.clone();
            move |event| health.receive(event)
        })));
        let seeds = options.hosts.clone();
        // The driver would also use the rule for the changes in a transaction, and only the
        // primary server accepts them.
        let readers = options.selection_criteria.take();
        let concern = |concern: Option<Bson>| concern.filter(|value| value != &Bson::from(doc! {}));
        let read_concern = options.read_concern.as_ref();
        let read_concern = read_concern.and_then(to_bson);
        let write_concern = options.write_concern.as_ref();
        let write_concern = write_concern.and_then(to_bson);
        let client = Client::with_options(options).map_err(|error| driver_error(&error))?;
        let greeting = select! {
            biased;
            greeting = greet(&client, cluster, readers.as_ref()) => greeting,
            // The driver continues to search until its time limit ends.
            error = health.unreachable(&seeds) => Err(error),
        };
        let Greeting {
            version,
            has_transactions,
        } = greeting.map_err(|error| explain(&health, error))?;
        Ok(Self {
            client,
            proxy,
            info: ServerInfo {
                product: "MongoDB".to_owned(),
                version,
                database: cluster.server.database.clone(),
            },
            has_transactions,
            readers,
            read_concern: concern(read_concern),
            write_concern: concern(write_concern),
            health,
            _authorities: authorities,
        })
    }

    /// Asks all servers to end the operations and the cursors of a session.
    pub async fn kill(&self, session: &Document) {
        let mut requests = JoinSet::new();
        for address in self.health.reachable() {
            let client = self.client.clone();
            let command = doc! { "killSessions": [session.clone()] };
            requests.spawn(async move {
                let is_same = move |server: &mongodb::ServerInfo<'_>| server.address() == &address;
                let mut options = RunCommandOptions::default();
                options.selection_criteria = Some(SelectionCriteria::Predicate(Arc::new(is_same)));
                let database = client.database(ADMIN);
                let request = database.run_command(command).with_options(options);
                if let Err(error) = request.await {
                    log::warn!("Cannot end an operation: {error}");
                }
            });
        }
        while requests.join_next().await.is_some() {}
    }

    /// Explains why the driver found no server.
    pub fn explain(&self, error: Error) -> Error {
        explain(&self.health, error)
    }

    /// Ends the sessions and the network connections. No operation runs, and no cursor is
    /// open.
    pub async fn close(&self) {
        self.client.clone().shutdown().await;
    }
}

/// Replaces the text of the driver, which describes the state of all servers.
fn explain(health: &Health, error: Error) -> Error {
    match error {
        Error::Connect { address, .. } => match health.problem() {
            Some(Error::ConnectionLost(reason)) => Error::Connect { address, reason },
            Some(problem) => problem,
            None => Error::Connect {
                address,
                reason: NO_SERVER.to_owned(),
            },
        },
        error => error,
    }
}

fn to_bson(value: &impl serde::Serialize) -> Option<Bson> {
    mongodb::bson::serialize_to_bson(value).ok()
}

fn driver_error(error: &mongodb::error::Error) -> Error {
    failure::from_driver(error).error
}

/// What the server tells about itself.
struct Greeting {
    version: String,
    has_transactions: bool,
}

/// Asks the server for its version, and checks that the user can read something.
async fn greet(
    client: &Client,
    cluster: &Cluster,
    readers: Option<&SelectionCriteria>,
) -> Result<Greeting, Error> {
    let run = async |command: Document| {
        let mut options = RunCommandOptions::default();
        options.selection_criteria = readers.cloned();
        let database = client.database(ADMIN);
        database.run_command(command).with_options(options).await
    };
    let hello = match run(doc! { "hello": 1 }).await {
        // The first versions of MongoDB 4.4 know only the old name.
        Err(error) if failure::from_driver(&error).code == failure::COMMAND_NOT_FOUND => {
            run(doc! { "isMaster": 1 }).await
        }
        result => result,
    };
    let hello = hello.map_err(|error| driver_error(&error))?;
    if cluster.server.user.is_empty() {
        // A server with a sign-in answers the first command also without a user.
        let command = doc! { "listDatabases": 1, "nameOnly": true };
        if let Err(error) = run(command).await {
            let failure = failure::from_driver(&error);
            return Err(match failure.error {
                Error::Server(error) if failure.code == failure::UNAUTHORIZED => {
                    Error::Authentication(format!(
                        "{}. Enter the user name and the password.",
                        error.message.trim_end_matches('.')
                    ))
                }
                error => error,
            });
        }
    }
    let build = run(doc! { "buildInfo": 1 }).await;
    let version = build
        .ok()
        .and_then(|build| build.get_str("version").map(str::to_owned).ok());
    let is_router = hello.get_str("msg").is_ok_and(|name| name == "isdbgrid");
    Ok(Greeting {
        version: version.unwrap_or_default(),
        has_transactions: is_router || hello.contains_key("setName"),
    })
}
