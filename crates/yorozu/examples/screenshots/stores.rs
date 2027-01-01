//! Databases without SQL that live in the memory, so the app needs no server.
//!
//! Each database belongs to the invented shop and has the kind of a real product. A clone
//! is the same server, so a test keeps one to change values like another user.

#[path = "stores/cassandra.rs"]
mod cassandra;
#[path = "stores/condition.rs"]
mod condition;
#[path = "stores/console.rs"]
mod console;
#[path = "stores/cypher.rs"]
mod cypher;
#[path = "stores/documents.rs"]
mod documents;
#[path = "stores/dynamodb.rs"]
mod dynamodb;
#[path = "stores/graph.rs"]
mod graph;
#[path = "stores/host.rs"]
mod host;
#[path = "stores/keys.rs"]
mod keys;
#[path = "stores/remote.rs"]
mod remote;
#[path = "stores/search.rs"]
mod search;
#[path = "stores/shop.rs"]
mod shop;

use std::{
    fmt,
    sync::{Arc, Mutex, MutexGuard, PoisonError},
    time::{Duration, Instant},
};

use yorozu::model::SavedConnection;
use yorozu_core::{Cluster, Control, Error, Listing, Server, Target};

use super::{connection, server};

/// The identifiers of the connections.
pub const CATALOG: &str = "catalog";
pub const RECOMMENDATIONS: &str = "recommendations";
pub const SESSIONS: &str = "sessions";
pub const SEARCH: &str = "search";
pub const ARCHIVE: &str = "archive";
pub const TIMELINE: &str = "timeline";

/// The time that every answer reports. A fixed value keeps the pictures equal.
const ELAPSED: Duration = Duration::from_millis(4);
/// The time between two checks for a cancellation.
const CHECK_INTERVAL: Duration = Duration::from_millis(5);
/// A test that forgets the cancellation fails after this time.
const MAX_WAIT: Duration = Duration::from_secs(10);

/// A MongoDB server with the products, the customers, and the orders.
pub type DocumentServer = Sample<documents::Collections>;
/// A Neo4j server with the purchases.
pub type GraphServer = Sample<graph::Graph>;
/// A Redis server with the sessions and the carts.
pub type KeyServer = Sample<keys::Databases>;
/// An account of DynamoDB with the orders and the customers.
pub type ArchiveServer = Sample<dynamodb::Archive>;
/// A Cassandra server with the orders and the customers.
pub type TimelineServer = Sample<cassandra::Keyspaces>;
/// An OpenSearch server with the products, the orders, and the visits.
pub type SearchServer = Sample<search::SearchEngine>;

/// Returns the connections to the servers.
pub fn connections() -> [SavedConnection; 6] {
    let cluster = Cluster {
        server: server("catalog.example.com", 27017, documents::DATABASE),
        is_seed_list: false,
        options: String::new(),
    };
    let search = Server {
        database: None,
        ..server("search.example.com", 9200, "")
    };
    let archive = Server {
        user: dynamodb::ACCESS_KEY.to_owned(),
        tunnel: None,
        ..server(
            "dynamodb.ap-northeast-1.amazonaws.com",
            443,
            dynamodb::REGION,
        )
    };
    [
        connection(CATALOG, "Shop catalog", 2, Target::MongoDb(cluster)),
        connection(
            RECOMMENDATIONS,
            "Recommendations",
            5,
            Target::Neo4j(server("graph.example.com", 7474, graph::DATABASE)),
        ),
        connection(
            SESSIONS,
            "Sessions",
            0,
            Target::Redis(server("sessions.example.com", 6379, "0")),
        ),
        connection(SEARCH, "Shop search", 3, Target::Search(search)),
        connection(ARCHIVE, "Order archive", 1, Target::DynamoDb(archive)),
        connection(
            TIMELINE,
            "Order timeline",
            4,
            Target::Cassandra(server("timeline.example.com", 9042, cassandra::KEYSPACE)),
        ),
    ]
}

/// The kind of a request to a server.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Request {
    /// The list of the places.
    Places,
    /// The description of a place.
    Structure,
    /// A page of documents or of keys, or the value of a key.
    Read,
    /// The number of documents.
    Count,
    /// The changes of the user.
    Apply,
    /// A command of the console, or its plan.
    Run,
}

/// A server whose data is a value of the type.
pub struct Sample<T> {
    data: Arc<Mutex<T>>,
    faults: Arc<Mutex<Vec<(Request, Fault)>>>,
    /// The kinds of all requests so far.
    requests: Arc<Mutex<Vec<Request>>>,
}

/// What happens to the next request of a kind.
#[derive(Clone, Debug)]
enum Fault {
    Fail(Error),
    Hang,
}

impl<T> Sample<T> {
    fn with(data: T) -> Self {
        Self {
            data: Arc::new(Mutex::new(data)),
            faults: Arc::default(),
            requests: Arc::default(),
        }
    }

    /// Lets the next request of the kind fail.
    pub fn fail_next(&self, request: Request, error: Error) {
        lock(&self.faults).push((request, Fault::Fail(error)));
    }

    /// Lets the next request of the kind wait until its cancellation.
    ///
    /// The request blocks its thread. The scheduler of a window test runs all work in one
    /// thread, so a window test uses `Desk::begin` instead.
    pub fn hang_next(&self, request: Request) {
        lock(&self.faults).push((request, Fault::Hang));
    }

    /// Returns how many requests of the kind the app sent.
    pub fn count_of(&self, request: Request) -> usize {
        let requests = lock(&self.requests);
        requests.iter().filter(|kind| **kind == request).count()
    }

    /// Answers a request.
    fn request<R>(
        &self,
        request: Request,
        control: &Control,
        work: impl FnOnce(&mut T) -> Result<R, Error>,
    ) -> Result<R, Error> {
        if control.is_canceled() {
            return Err(Error::Canceled);
        }
        lock(&self.requests).push(request);
        let fault = {
            let mut faults = lock(&self.faults);
            let position = faults.iter().position(|(kind, _)| *kind == request);
            position.map(|position| faults.remove(position).1)
        };
        match fault {
            Some(Fault::Fail(error)) => return Err(error),
            Some(Fault::Hang) => {
                let start = Instant::now();
                while !control.is_canceled() {
                    assert!(start.elapsed() < MAX_WAIT, "nobody canceled the request");
                    std::thread::sleep(CHECK_INTERVAL);
                }
                return Err(Error::Canceled);
            }
            None => {}
        }
        work(&mut self.data())
    }

    fn data(&self) -> MutexGuard<'_, T> {
        lock(&self.data)
    }
}

impl<T> Clone for Sample<T> {
    fn clone(&self) -> Self {
        Self {
            data: self.data.clone(),
            faults: self.faults.clone(),
            requests: self.requests.clone(),
        }
    }
}

impl<T> fmt::Debug for Sample<T> {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.debug_struct("Sample").finish_non_exhaustive()
    }
}

/// A failed assertion in another thread does not damage the data.
fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Creates a table for the description of a place.
fn listing<const N: usize>(
    title: &str,
    columns: [&str; N],
    rows: impl IntoIterator<Item = [String; N]>,
    note: Option<String>,
) -> Listing {
    Listing {
        title: title.to_owned(),
        columns: columns.map(str::to_owned).to_vec(),
        rows: rows.into_iter().map(Vec::from).collect(),
        note,
    }
}
