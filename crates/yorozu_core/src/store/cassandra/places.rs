//! Lists the keyspaces, the tables, and the materialized views.

use super::{
    CassandraStore, Place, PlaceEntry, PlaceKind,
    changes::is_system,
    request::Read,
    table::{CALCULATED, STORED},
};
use crate::{Control, Data, Error};

impl CassandraStore {
    /// Returns all keyspaces.
    pub fn keyspaces(&self, control: &Control) -> Result<Vec<PlaceEntry>, Error> {
        let names = |schema| Read::schema(schema, "keyspaces", &["keyspace_name"], &[]);
        let (stored, calculated) = (names(STORED), names(CALCULATED));
        let (stored, calculated) = self.api.run(control, async |work| {
            tokio::try_join!(work.rows(&stored), work.rows(&calculated))
        })?;
        let entry = |name: String, is_system| PlaceEntry {
            place: Place::new(PlaceKind::Namespace, [name]),
            count: None,
            is_system,
        };
        let stored = texts(stored).map(|name| {
            let is_system = is_system(&name);
            entry(name, is_system)
        });
        let calculated = texts(calculated).map(|name| entry(name, true));
        Ok(sorted(stored.chain(calculated)))
    }

    /// Returns the tables and the views of a keyspace.
    pub fn members(&self, keyspace: &Place, control: &Control) -> Result<Vec<PlaceEntry>, Error> {
        let keyspace = keyspace.name();
        let owner = [("keyspace_name", keyspace)];
        let tables = Read::schema(STORED, "tables", &["table_name"], &owner);
        let views = Read::schema(STORED, "views", &["view_name"], &owner);
        let calculated = Read::schema(CALCULATED, "tables", &["table_name"], &owner);
        let (tables, views, calculated) = self.api.run(control, async |work| {
            tokio::try_join!(
                work.rows(&tables),
                work.rows(&views),
                work.rows(&calculated)
            )
        })?;
        let entry = |kind, is_system| {
            move |name: String| PlaceEntry {
                place: Place::new(kind, [keyspace.to_owned(), name]),
                count: None,
                is_system,
            }
        };
        let is_system = is_system(keyspace);
        let tables = texts(tables).map(entry(PlaceKind::Table, is_system));
        let views = texts(views).map(entry(PlaceKind::View, is_system));
        let calculated = texts(calculated).map(entry(PlaceKind::Table, true));
        Ok(sorted(tables.chain(views).chain(calculated)))
    }
}

/// Returns the texts of a result with one column.
fn texts(rows: Vec<Vec<Data>>) -> impl Iterator<Item = String> {
    rows.into_iter().filter_map(|mut row| match row.pop() {
        Some(Data::Text(text)) => Some(text),
        _ => None,
    })
}

fn sorted(entries: impl Iterator<Item = PlaceEntry>) -> Vec<PlaceEntry> {
    let mut entries: Vec<_> = entries.collect();
    entries.sort_by(|a, b| a.place.path.cmp(&b.place.path));
    entries
}
