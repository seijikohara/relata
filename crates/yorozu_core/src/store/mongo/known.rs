//! The names that the store read before. The suggestions do not wait for the server.

use std::{
    collections::HashMap,
    sync::{Arc, Mutex},
};

use crate::{connection::lock, store::Place};

/// The names of the collections and of their fields.
#[derive(Debug, Default)]
pub(super) struct Known {
    /// The collections of each database.
    collections: Mutex<HashMap<String, Arc<[String]>>>,
    /// The paths of the fields for each database and collection.
    fields: Mutex<HashMap<[String; 2], Arc<[String]>>>,
}

impl Known {
    /// Remembers the collections of a database.
    pub fn learn_collections(&self, database: &str, names: impl Iterator<Item = String>) {
        lock(&self.collections).insert(database.to_owned(), names.collect());
    }

    /// Remembers the fields of a collection, together with the fields that are known.
    pub fn learn_fields<'a>(&self, place: &Place, paths: impl Iterator<Item = &'a str>) {
        let key = [place.root().to_owned(), place.name().to_owned()];
        let mut fields = lock(&self.fields);
        let known = fields.get(&key).cloned().unwrap_or_default();
        let new = paths
            // A condition uses the names without the sign of a list.
            .map(|path| path.replace("[]", ""))
            .filter(|path| !known.contains(path));
        let mut all = known.to_vec();
        for path in new {
            if !all.contains(&path) {
                all.push(path);
            }
        }
        fields.insert(key, all.into());
    }

    /// Returns the collections of a database.
    pub fn collections(&self, database: &str) -> Arc<[String]> {
        lock(&self.collections)
            .get(database)
            .cloned()
            .unwrap_or_default()
    }

    /// Returns the paths of the fields of a collection.
    pub fn fields(&self, database: &str, collection: &str) -> Arc<[String]> {
        let key = [database.to_owned(), collection.to_owned()];
        lock(&self.fields).get(&key).cloned().unwrap_or_default()
    }
}
