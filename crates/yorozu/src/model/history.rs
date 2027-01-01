//! The statements that ran before.

use std::{collections::VecDeque, time::Duration};

use gpui_kit::SharedString;
use serde::{Deserialize, Serialize};
use yorozu_core::Place;

use super::ConnectionId;
use crate::store::Store;

/// The number of statements that the app remembers.
pub const HISTORY_LIMIT: usize = 1_000;
/// Longer statements are imports or dumps. They would make the file large.
const TEXT_LIMIT: usize = 64 * 1024;
const FILE: &str = "history.json";

/// A statement that ran.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Run {
    pub sql: SharedString,
    pub connection: ConnectionId,
    /// The name at that time. The user can have deleted the connection.
    pub connection_name: SharedString,
    /// The start in seconds since 1970.
    pub time: i64,
    pub duration: Duration,
    /// The number of rows that the statement returned or changed.
    pub rows: Option<u64>,
    /// Whether the server rejected the statement.
    pub has_failed: bool,
    /// The database of a command without SQL. An earlier version did not write it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub place: Option<Place>,
}

/// The statements that ran before. The newest one is the first.
#[derive(Debug)]
pub struct History {
    store: Store,
    runs: VecDeque<Run>,
}

impl History {
    /// Reads the file. The second value explains a damaged file.
    pub fn load(store: Store) -> (Self, Option<String>) {
        let loaded = store.read::<VecDeque<Run>>(FILE);
        let history = Self {
            store,
            runs: loaded.content,
        };
        (history, loaded.problem)
    }

    /// Returns the statements. The newest one is the first.
    pub fn runs(&self) -> &VecDeque<Run> {
        &self.runs
    }

    /// Adds a statement. A repeated statement replaces the previous one.
    pub fn add(&mut self, run: Run) {
        if run.sql.len() > TEXT_LIMIT {
            return;
        }
        let is_same = |last: &Run| {
            last.sql == run.sql && last.connection == run.connection && last.place == run.place
        };
        if self.runs.front().is_some_and(is_same) {
            self.runs.pop_front();
        }
        self.runs.push_front(run);
        self.runs.truncate(HISTORY_LIMIT);
        self.save();
    }

    /// Forgets all statements.
    pub fn clear(&mut self) {
        self.runs.clear();
        self.save();
    }

    fn save(&self) {
        if let Err(error) = self.store.write(FILE, &self.runs) {
            log::error!("The history is not saved: {error}");
        }
    }
}

#[cfg(test)]
mod tests {
    use yorozu_core::PlaceKind;

    use super::*;

    fn run(sql: &str) -> Run {
        Run {
            sql: sql.to_owned().into(),
            connection: "1".into(),
            connection_name: "Shop".into(),
            time: 0,
            duration: Duration::from_millis(2),
            rows: Some(1),
            has_failed: false,
            place: None,
        }
    }

    #[test]
    fn a_statement_keeps_its_database() {
        let folder = tempfile::tempdir().unwrap();
        let store = Store::in_folder(folder.path());
        // An earlier version wrote no database.
        let old = r#"[{ "sql": "GET a", "connection": "1", "connection_name": "Shop",
                        "time": 0, "duration": { "secs": 0, "nanos": 1 }, "rows": 1,
                        "has_failed": false }]"#;
        std::fs::write(folder.path().join(FILE), old).unwrap();
        let (mut history, problem) = History::load(store.clone());
        assert_eq!(problem, None);
        assert_eq!(history.runs()[0].place, None);
        let in_database = |number: &str| Run {
            place: Some(Place::new(PlaceKind::KeySpace, [number])),
            ..run("GET a")
        };
        // The same text in another database is another command.
        for number in ["3", "3", "4"] {
            history.add(in_database(number));
        }
        let (history, _) = History::load(store);
        let places: Vec<Option<&str>> = history
            .runs()
            .iter()
            .map(|run| run.place.as_ref().map(Place::name))
            .collect();
        assert_eq!(places, [Some("4"), Some("3"), None]);
    }

    #[test]
    fn the_places_of_dynamodb_and_cassandra_survive_a_restart() {
        let places = [
            Place::new(PlaceKind::Namespace, ["shop"]),
            Place::new(PlaceKind::Table, ["shop", "orders"]),
            Place::new(PlaceKind::SecondaryIndex, ["orders", "by-day"]),
        ];
        let folder = tempfile::tempdir().unwrap();
        let store = Store::in_folder(folder.path());
        let (mut history, _) = History::load(store.clone());
        for place in places.iter().rev() {
            let place = Some(place.clone());
            history.add(Run {
                place,
                ..run("SELECT * FROM orders")
            });
        }
        let (history, problem) = History::load(store);
        assert_eq!(problem, None);
        let runs = history.runs().iter();
        let read: Vec<Place> = runs.filter_map(|run| run.place.clone()).collect();
        assert_eq!(read, places);
    }

    #[test]
    fn the_history_has_a_limit_and_survives_a_restart() {
        let folder = tempfile::tempdir().unwrap();
        let store = Store::in_folder(folder.path());
        let (mut history, _) = History::load(store.clone());
        history.runs = (0..HISTORY_LIMIT)
            .rev()
            .map(|number| run(&format!("SELECT {number}")))
            .collect();
        for _ in 0..2 {
            history.add(run("SELECT 1000"));
        }
        assert_eq!(history.runs().len(), HISTORY_LIMIT);
        let (mut history, problem) = History::load(store.clone());
        assert_eq!(problem, None);
        assert_eq!(history.runs()[0].sql, "SELECT 1000");
        assert_eq!(history.runs()[1].sql, "SELECT 999");
        history.add(run(&"x".repeat(TEXT_LIMIT + 1)));
        assert_eq!(history.runs()[0].sql, "SELECT 1000");
        history.clear();
        assert!(History::load(store).0.runs().is_empty());
    }
}
