//! Redis and Valkey.

mod apply;
mod cancel;
mod changes;
mod check;
mod commands;
mod console;
mod hub;
mod info;
mod read;
mod reply;
mod scan;
mod script;
mod secrets;
mod structure;
mod suggest;
mod wire;
mod words;

use std::sync::{Arc, OnceLock, PoisonError, RwLock};

use redis::Value;

use super::{
    Backend, ChangePlan, ChangeReport, Console, Context, KeyChange, KeyContent, KeyName, KeyPage,
    KeyQuery, Keys, Mark, Permit, Place, PlaceEntry, PlaceKind, Structure,
};
use crate::{Control, Error, ServerInfo, Target};
use changes::marker;
use commands::CommandTable;
use hub::Hub;
use info::Info;
use reply::{integer, text};
use suggest::{Descriptions, SeenKeys};
use wire::{command, field};

pub use changes::{write_changes, write_notes};
pub use words::{escape, quote, split_words};

/// A list of databases with more numbers shows only the ones with keys.
const MAX_LISTED: u32 = 16;

/// Connects to a server.
pub(super) fn open(context: Context, control: &Control) -> Result<Box<dyn Backend>, Error> {
    let first = first_database(&context)?;
    let hub = Hub::new(context);
    let descriptions = Arc::new(OnceLock::new());
    let (table, info, is_cluster, misses_expiry) = hub.run(control, async |token| {
        let wire = hub.shared(first, token).await?;
        let commands = [
            command(["COMMAND"]),
            command(["INFO", "server"]),
            command(["INFO", "cluster"]),
        ];
        let answers = wire.requests(&commands).await?;
        let info = Info::read(answers.iter().skip(1));
        let (product, version) = info.product(wire.greeting.as_ref())?;
        let misses_expiry = info.misses_expiry(wire.greeting.as_ref());
        let server = ServerInfo {
            product,
            version,
            database: Some(first.to_string()),
        };
        tokio::spawn({
            let descriptions = descriptions.clone();
            async move { suggest::describe(&wire, &descriptions).await }
        });
        let table = CommandTable::read(answers.first());
        Ok((table, server, info.is_cluster(), misses_expiry))
    })?;
    Ok(Box::new(RedisStore {
        hub,
        info,
        first,
        is_cluster,
        misses_expiry,
        table,
        descriptions,
        seen: SeenKeys::default(),
        running: RwLock::default(),
    }))
}

/// Returns the number of the database of the profile.
fn first_database(context: &Context) -> Result<u32, Error> {
    let Target::Redis(server) = &context.connector.profile.target else {
        return Err(Error::Closed);
    };
    match server.database.as_deref().map(str::trim) {
        None | Some("") => Ok(0),
        Some(name) => number(name),
    }
}

fn number(name: &str) -> Result<u32, Error> {
    name.parse().map_err(|_| {
        Error::NotPossible(format!(
            "“{name}” is not the number of a database. Use a number from 0."
        ))
    })
}

/// A server of the Redis family.
#[derive(Debug)]
struct RedisStore {
    hub: Hub,
    info: ServerInfo,
    /// The database of the profile.
    first: u32,
    is_cluster: bool,
    /// Whether a transaction ignores the end of a key that it watches.
    misses_expiry: bool,
    table: CommandTable,
    /// What the commands do. The server supplies the texts in the background.
    descriptions: Arc<OnceLock<Descriptions>>,
    seen: SeenKeys,
    /// Every command that a cancellation has to end holds a lock for reading. The end of
    /// the store waits for these commands.
    running: RwLock<()>,
}

impl RedisStore {
    /// Returns the number of the database of a place.
    fn database(&self, place: Option<&Place>) -> Result<u32, Error> {
        match place {
            None => Ok(self.first),
            Some(place) if place.kind == PlaceKind::KeySpace => number(place.name()),
            Some(place) => Err(Error::NotPossible(format!(
                "“{}” is not a database of Redis.",
                place.name()
            ))),
        }
    }
}

impl Backend for RedisStore {
    fn info(&self) -> ServerInfo {
        self.info.clone()
    }

    fn places(&self, parent: Option<&Place>, control: &Control) -> Result<Vec<PlaceEntry>, Error> {
        if parent.is_some() {
            return Ok(Vec::new());
        }
        // Only Valkey has more than one database in a cluster.
        let setting = if self.is_cluster {
            "cluster-databases"
        } else {
            "databases"
        };
        let commands = [
            command(["INFO", "keyspace"]),
            command(["CONFIG", "GET", setting]),
        ];
        let answers = self.hub.run(control, async |token| {
            let work = async |wire: &wire::Wire| wire.requests(&commands).await;
            self.hub.read(self.first, token, work).await
        })?;
        let info = Info::read(answers.first());
        let limit = answers.get(1).and_then(|answer| field(answer, setting));
        let limit = limit
            .and_then(integer)
            .and_then(|limit| limit.try_into().ok());
        let has_counts = answers.first().and_then(text).is_some();
        Ok(list(&info, limit, self.first, has_counts))
    }

    fn structure(&self, place: &Place, control: &Control) -> Result<Structure, Error> {
        let database = self.database(Some(place))?;
        self.hub.run(control, async |token| {
            let work = async |wire: &wire::Wire| structure::describe_database(wire, database).await;
            self.hub.read(database, token, work).await
        })
    }

    fn keys(&self) -> Option<&dyn Keys> {
        Some(self)
    }

    fn console(&self) -> &dyn Console {
        self
    }

    fn close(&self) {
        // A canceled command can still need the runtime to end the work of the server.
        drop(self.running.write().unwrap_or_else(PoisonError::into_inner));
        self.hub.close();
    }
}

/// Lists the databases. `limit` is the number of databases, if the server tells it.
fn list(info: &Info, limit: Option<u32>, first: u32, has_counts: bool) -> Vec<PlaceEntry> {
    let counts = info.databases();
    let mut numbers: Vec<u32> = match limit {
        Some(limit) if limit <= MAX_LISTED => (0..limit).collect(),
        _ => Vec::new(),
    };
    numbers.extend(counts.iter().map(|(number, _)| *number));
    numbers.push(first);
    numbers.sort_unstable();
    numbers.dedup();
    let count = |number: u32| {
        let count = counts.iter().find(|(database, _)| *database == number);
        count.map_or(0, |(_, count)| count.keys)
    };
    numbers
        .into_iter()
        .map(|number| PlaceEntry {
            place: Place::new(PlaceKind::KeySpace, [number.to_string()]),
            count: has_counts.then(|| count(number)),
            is_system: false,
        })
        .collect()
}

impl Keys for RedisStore {
    fn scan(
        &self,
        place: &Place,
        query: &KeyQuery,
        after: Option<&Mark>,
        control: &Control,
    ) -> Result<KeyPage, Error> {
        let database = self.database(Some(place))?;
        let page = self.hub.run(control, async |token| {
            let work = async |wire: &wire::Wire| scan::page(wire, query, after).await;
            self.hub.read(database, token, work).await
        })?;
        let names = page.entries.iter().map(|entry| &entry.name);
        self.seen.add(database, names);
        Ok(page)
    }

    fn read(
        &self,
        place: &Place,
        name: &KeyName,
        after: Option<&Mark>,
        control: &Control,
    ) -> Result<Option<KeyContent>, Error> {
        let database = self.database(Some(place))?;
        let content = self.hub.run(control, async |token| {
            let work = async |wire: &wire::Wire| read::content(wire, name, after).await;
            self.hub.read(database, token, work).await
        })?;
        if content.is_some() {
            self.seen.add(database, [name]);
        }
        Ok(content)
    }

    fn plan(&self, changes: &[KeyChange]) -> ChangePlan {
        ChangePlan {
            commands: write_changes(changes, marker()),
            notes: write_notes(changes),
            is_atomic: true,
        }
    }

    fn apply(
        &self,
        place: &Place,
        changes: &[KeyChange],
        _: Permit,
        control: &Control,
    ) -> Result<ChangeReport<KeyChange>, Error> {
        let database = self.database(Some(place))?;
        let _running = self.running.read().unwrap_or_else(PoisonError::into_inner);
        let table = &self.table;
        apply::apply(
            &self.hub,
            table,
            self.misses_expiry,
            database,
            changes,
            control,
        )
    }
}

/// Returns whether an answer is an error with this code.
fn has_code(answer: &Value, code: &str) -> bool {
    matches!(answer, Value::ServerError(error) if error.code() == code)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn numbers(keyspace: &str, limit: Option<u32>, first: u32) -> Vec<(String, Option<u64>)> {
        let info = Info::read([&Value::BulkString(keyspace.into())]);
        list(&info, limit, first, true)
            .into_iter()
            .map(|entry| (entry.place.name().to_owned(), entry.count))
            .collect()
    }

    #[test]
    fn a_small_server_shows_all_databases() {
        let databases = numbers("db1:keys=7,expires=0,avg_ttl=0", Some(3), 0);
        let expected = [("0", 0), ("1", 7), ("2", 0)];
        assert_eq!(
            databases,
            expected.map(|(name, count)| (name.to_owned(), Some(count)))
        );
    }

    #[test]
    fn a_large_or_silent_server_shows_the_databases_with_keys() {
        for limit in [Some(1000), None] {
            let databases = numbers("db40:keys=1\r\ndb5:keys=2", limit, 7);
            let names: Vec<&str> = databases.iter().map(|(name, _)| name.as_str()).collect();
            assert_eq!(names, ["5", "7", "40"]);
        }
        let entries = list(&Info::default(), None, 0, false);
        assert_eq!(entries[0].count, None);
    }

    #[test]
    fn a_database_has_a_number() {
        assert_eq!(number("12"), Ok(12));
        for name in ["-1", "shop", "1.5", ""] {
            assert!(number(name).is_err(), "{name}");
        }
    }
}
