//! The reports of the driver about the servers.

use std::{
    collections::HashMap,
    sync::{
        Mutex,
        atomic::{AtomicU64, Ordering},
    },
};

use mongodb::{event::sdam::SdamEvent, options::ServerAddress};
use tokio::sync::Notify;

use super::failure;
use crate::{Error, connection::lock};

/// The state of all servers that the driver watches in the background.
///
/// The driver repeats a failed contact until a time limit ends, and it does not tell the
/// reason meanwhile. The reports contain the reason of each attempt.
#[derive(Debug, Default)]
pub(super) struct Health {
    /// The problem of the last contact, or `None` for a server that answered.
    servers: Mutex<HashMap<ServerAddress, Option<Error>>>,
    /// The number of servers that answered, and then stopped to answer.
    losses: AtomicU64,
    change: Notify,
}

impl Health {
    /// Remembers a report of the driver.
    pub fn receive(&self, event: SdamEvent) {
        let mut servers = lock(&self.servers);
        match event {
            SdamEvent::ServerHeartbeatSucceeded(event) => {
                servers.insert(event.server_address, None);
            }
            SdamEvent::ServerHeartbeatFailed(event) => {
                let problem = failure::from_driver(&event.failure).error;
                let previous = servers.insert(event.server_address, Some(problem));
                if previous == Some(None) {
                    self.losses.fetch_add(1, Ordering::Release);
                }
            }
            SdamEvent::ServerClosed(event) => {
                servers.remove(&event.address);
            }
            _ => return,
        }
        drop(servers);
        self.change.notify_one();
    }

    /// Waits until the first contact of every server failed, and returns the reason.
    pub async fn unreachable(&self, seeds: &[ServerAddress]) -> Error {
        loop {
            let problem = {
                let servers = lock(&self.servers);
                let problems = seeds
                    .iter()
                    .map(|seed| servers.get(seed).cloned().flatten());
                problems.collect::<Option<Vec<_>>>()
            };
            if let Some(problem) = problem.and_then(|mut problems| problems.pop()) {
                return problem;
            }
            self.change.notified().await;
        }
    }

    /// Returns the reason why a server does not answer now.
    pub fn problem(&self) -> Option<Error> {
        lock(&self.servers).values().flatten().next().cloned()
    }

    /// Returns a number that changes after the loss of a server. A cursor from an earlier
    /// time can belong to the lost server, and the driver would wait for this server.
    pub fn losses(&self) -> u64 {
        self.losses.load(Ordering::Acquire)
    }

    /// Returns the servers that answered the last contact.
    pub fn reachable(&self) -> Vec<ServerAddress> {
        let servers = lock(&self.servers);
        let answered = servers.iter().filter(|(_, problem)| problem.is_none());
        answered.map(|(address, _)| address.clone()).collect()
    }
}
