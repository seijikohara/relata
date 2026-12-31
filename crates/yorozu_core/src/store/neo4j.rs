//! Neo4j, with the Query API over HTTP.

mod answer;
mod api;
mod apply;
mod changes;
mod console;
mod documents;
mod message;
mod places;
mod script;
mod secrets;
mod structure;
mod suggest;
mod transaction;
mod value;
mod words;
mod work;

use super::{
    Backend, ChangePlan, ChangeReport, Console, Context, Document, DocumentChange, DocumentPage,
    DocumentQuery, Documents, Mark, Permit, Place, PlaceEntry, PlaceKind, Structure,
};
use crate::{Control, Error, ServerInfo};
use api::Api;
use suggest::Names;

pub use changes::write_changes;
pub use value::write_condition;

/// Connects to a server.
pub(super) fn open(context: Context, control: &Control) -> Result<Box<dyn Backend>, Error> {
    let (api, info) = Api::open(context, control)?;
    Ok(Box::new(Neo4jStore {
        api,
        home: info.database.clone().unwrap_or_default(),
        info,
        names: Names::default(),
    }))
}

/// A server with Neo4j.
#[derive(Debug)]
struct Neo4jStore {
    api: Api,
    info: ServerInfo,
    /// The database for a statement without a place.
    home: String,
    /// The names for the suggestions.
    names: Names,
}

impl Neo4jStore {
    /// Returns the name of the database of a place.
    fn database<'a>(&'a self, place: Option<&'a Place>) -> &'a str {
        match place.map(Place::root) {
            None | Some("") => &self.home,
            Some(name) => name,
        }
    }
}

impl Backend for Neo4jStore {
    fn info(&self) -> ServerInfo {
        self.info.clone()
    }

    fn places(&self, parent: Option<&Place>, control: &Control) -> Result<Vec<PlaceEntry>, Error> {
        match parent {
            None => self.databases(control),
            Some(place) if place.kind == PlaceKind::Database => {
                self.names_of(place.root(), control)
            }
            Some(_) => Ok(Vec::new()),
        }
    }

    fn structure(&self, place: &Place, control: &Control) -> Result<Structure, Error> {
        self.describe(place, control)
    }

    fn documents(&self) -> Option<&dyn Documents> {
        Some(self)
    }

    fn console(&self) -> &dyn Console {
        self
    }

    fn close(&self) {
        self.api.close();
    }
}

#[cfg(test)]
mod tests;
