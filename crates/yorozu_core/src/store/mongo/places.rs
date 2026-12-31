//! The databases and the collections.

use mongodb::bson::{Document, doc};

use super::{
    channel::Channel,
    failure::{self, Failure},
    hub::Hub,
    link::ADMIN,
    values,
};
use crate::{
    Control, Error,
    store::{Place, PlaceEntry, PlaceKind},
};

/// The databases of the server itself.
const SYSTEM_DATABASES: [&str; 3] = [ADMIN, "config", "local"];
/// The database that `mongosh` uses if neither the user nor the server names one.
const FALLBACK_DATABASE: &str = "test";
/// The start of the names of the collections that belong to the server.
const SYSTEM_PREFIX: &str = "system.";
/// The number of collections that one request counts. A pipeline can have 1,000 stages.
const COUNTED_TOGETHER: usize = 500;
/// The time for the counts of a request, in milliseconds. The user waits for the list, so
/// the list has no counts if the server needs more time.
const COUNT_TIME: i64 = 500;
/// The number of names in each answer of the server.
const BATCH: u32 = 1_000;

impl Hub {
    /// Returns the databases, or the collections of a database.
    pub fn places(
        &self,
        parent: Option<&Place>,
        control: &Control,
    ) -> Result<Vec<PlaceEntry>, Error> {
        match parent {
            None => {
                let first = self.cluster.server.database.clone();
                self.read(control, |channel| databases(channel, first.clone()))
            }
            Some(database) => {
                let database = database.root().to_owned();
                let entries =
                    self.read(control, |channel| collections(channel, database.clone()))?;
                let names = entries.iter().map(|entry| entry.place.name().to_owned());
                self.known.learn_collections(&database, names);
                Ok(entries)
            }
        }
    }
}

async fn databases(
    mut channel: Channel,
    first: Option<String>,
) -> Result<Vec<PlaceEntry>, Failure> {
    // The server omits the databases that the user must not read.
    let answer = channel
        .run(ADMIN, doc! { "listDatabases": 1, "nameOnly": true })
        .await;
    match (answer, first) {
        (Ok(answer), first) => {
            let databases = answer.get_array("databases").map(Vec::as_slice);
            let databases = databases.unwrap_or_default().iter();
            let names =
                databases.filter_map(|database| database.as_document()?.get_str("name").ok());
            Ok(entries(names, first.as_deref()))
        }
        // The server does not tell whether the database exists.
        (Err(failure), Some(first)) if failure.code == failure::UNAUTHORIZED => {
            Ok(vec![database(&first)])
        }
        (Err(failure), _) => Err(failure),
    }
}

/// Creates the list of the databases. `first` is the database in the settings of the
/// connection. The server creates a database with its first document, so its answer can
/// omit the database that the user wants to fill.
fn entries<'a>(names: impl Iterator<Item = &'a str>, first: Option<&str>) -> Vec<PlaceEntry> {
    let mut entries: Vec<PlaceEntry> = names.map(database).collect();
    let is_known = |name: &str| entries.iter().any(|entry| entry.place.name() == name);
    let missing = match first {
        Some(first) => Some(first).filter(|first| !is_known(first)),
        None => entries
            .iter()
            .all(|entry| entry.is_system)
            .then_some(FALLBACK_DATABASE),
    };
    entries.extend(missing.map(|name| PlaceEntry {
        count: Some(0),
        ..database(name)
    }));
    entries.sort_by(|a, b| a.place.path.cmp(&b.place.path));
    entries
}

fn database(name: &str) -> PlaceEntry {
    PlaceEntry {
        is_system: SYSTEM_DATABASES.contains(&name),
        place: Place::new(PlaceKind::Database, [name]),
        count: None,
    }
}

async fn collections(mut channel: Channel, database: String) -> Result<Vec<PlaceEntry>, Failure> {
    // The two options together also work for a user who can read only some collections.
    let command = doc! {
        "listCollections": 1,
        "nameOnly": true,
        "authorizedCollections": true,
    };
    let mut entries = Vec::new();
    for collection in channel.all(&database, command, BATCH).await? {
        let Ok(name) = collection.get_str("name") else {
            continue;
        };
        let kind = kind(collection.get_str("type").unwrap_or_default());
        entries.push(PlaceEntry {
            place: Place::new(kind, [database.as_str(), name]),
            count: None,
            is_system: name.starts_with(SYSTEM_PREFIX),
        });
    }
    entries.sort_by(|a, b| a.place.path.cmp(&b.place.path));
    for entries in entries.chunks_mut(COUNTED_TOGETHER) {
        if let Err(failure) = count(&mut channel, &database, entries).await {
            if failure.error == Error::Canceled {
                return Err(failure);
            }
            // The list is useful without the counts, for example after a collection ended.
            log::info!("Cannot count the documents: {}", failure.error);
            break;
        }
    }
    Ok(entries)
}

/// Returns the kind for the type of the server.
pub(super) fn kind(text: &str) -> PlaceKind {
    match text {
        "view" => PlaceKind::View,
        "timeseries" => PlaceKind::TimeSeries,
        _ => PlaceKind::Collection,
    }
}

/// Adds the estimated number of documents to the collections with one request.
async fn count(
    channel: &mut Channel,
    database: &str,
    entries: &mut [PlaceEntry],
) -> Result<(), Failure> {
    let is_counted =
        |entry: &PlaceEntry| entry.place.kind == PlaceKind::Collection && !entry.is_system;
    let names: Vec<String> = entries
        .iter()
        .filter(|entry| is_counted(entry))
        .map(|entry| entry.place.name().to_owned())
        .collect();
    let Some((first, rest)) = names.split_first() else {
        return Ok(());
    };
    let counts = channel
        .all(database, count_command(first, rest), BATCH)
        .await?;
    for entry in entries.iter_mut().filter(|entry| is_counted(entry)) {
        let name = format!("{database}.{}", entry.place.name());
        // A sharded cluster has a count for each shard.
        let parts = counts
            .iter()
            .filter(|count| count.get_str("ns").is_ok_and(|ns| ns == name));
        let mut total = None;
        for part in parts {
            let part = part
                .get("count")
                .and_then(values::as_count)
                .unwrap_or_default();
            total = Some(total.unwrap_or(0) + part);
        }
        entry.count = total;
    }
    Ok(())
}

fn count_command(first: &str, rest: &[String]) -> Document {
    let count = doc! { "$collStats": { "count": {} } };
    let fields = doc! { "$project": { "ns": 1, "count": 1 } };
    let mut stages = vec![count.clone(), fields.clone()];
    stages.extend(rest.iter().map(|name| {
        let pipeline = [count.clone(), fields.clone()].to_vec();
        doc! { "$unionWith": { "coll": name.as_str(), "pipeline": pipeline } }
    }));
    doc! { "aggregate": first, "pipeline": stages, "cursor": {}, "maxTimeMS": COUNT_TIME }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Returns the names of the databases, and whether the server has not created them.
    fn listed(names: &[&str], first: Option<&str>) -> Vec<(String, bool)> {
        let entries = entries(names.iter().copied(), first).into_iter();
        entries
            .map(|entry| (entry.place.name().to_owned(), entry.is_missing()))
            .collect()
    }

    fn expected<const N: usize>(entries: [(&str, bool); N]) -> Vec<(String, bool)> {
        entries
            .map(|(name, is_missing)| (name.to_owned(), is_missing))
            .to_vec()
    }

    #[test]
    fn the_list_contains_the_database_of_the_connection() {
        assert_eq!(
            listed(&["admin", "crm"], Some("shop")),
            expected([("admin", false), ("crm", false), ("shop", true)])
        );
        assert_eq!(
            listed(&["crm", "shop"], Some("shop")),
            expected([("crm", false), ("shop", false)])
        );
        assert_eq!(
            listed(&["admin", "local"], Some("admin")),
            expected([("admin", false), ("local", false)])
        );
    }

    #[test]
    fn a_new_server_offers_the_database_of_the_shell() {
        assert_eq!(
            listed(&["admin", "config", "local"], None),
            expected([
                ("admin", false),
                ("config", false),
                ("local", false),
                ("test", true)
            ])
        );
        assert_eq!(
            listed(&["admin", "crm"], None),
            expected([("admin", false), ("crm", false)])
        );
    }
}
