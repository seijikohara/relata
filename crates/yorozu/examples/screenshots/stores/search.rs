//! An OpenSearch server with the indexes of the shop.

#[path = "search/answers.rs"]
mod answers;
#[path = "search/cluster.rs"]
mod cluster;
#[path = "search/content.rs"]
mod content;
#[path = "search/query.rs"]
mod query;

use yorozu_core::{Data, Password, Target};

use super::{
    Sample,
    host::{Answer, Message, Service},
    remote::Remote,
};
use cluster::Cluster;

/// The methods that change something in each test.
const CHANGING: [&str; 2] = ["PUT", "DELETE"];
/// The end of the paths that release the memory of the server after a list.
const POINT_IN_TIME: &str = "/_search/point_in_time";

/// The server, and the connection to it.
pub type SearchEngine = Remote<Cluster>;

impl Service for Cluster {
    fn answer(&mut self, message: Message<'_>) -> Answer {
        self.answer(message.method, message.path, message.body)
    }

    fn change(message: Message<'_>) -> Option<String> {
        let Message { method, path, .. } = message;
        let is_change = CHANGING.contains(&method) && path != POINT_IN_TIME;
        is_change.then(|| format!("{method} {path}"))
    }
}

fn start(cluster: Cluster) -> SearchEngine {
    Remote::start(cluster, Password::none(), Target::Search)
}

impl Sample<SearchEngine> {
    pub fn new() -> Self {
        Self::with(start(content::create()))
    }

    /// Creates a server without an index of the user.
    pub fn empty() -> Self {
        Self::with(start(content::create_empty()))
    }

    /// Sends a request like another user, and returns the status and the JSON of the answer.
    pub fn send(&self, method: &str, path: &str, body: &str) -> (u16, Data) {
        self.data().host.send(Message {
            method,
            path,
            operation: "",
            body,
        })
    }

    /// Returns the method and the path of each request that changed something.
    pub fn changes(&self) -> Vec<String> {
        self.data().host.changes()
    }
}
