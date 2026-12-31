//! Elasticsearch and OpenSearch, with their REST API.

mod access;
mod api;
mod apply;
mod changes;
mod console;
mod documents;
mod failure;
mod filter;
mod json;
mod mapping;
mod places;
mod product;
mod request;
mod structure;
mod work;

use super::{
    Backend, ChangePlan, ChangeReport, Console, Context, Document, DocumentChange, DocumentPage,
    DocumentQuery, Documents, Mark, Permit, Place, PlaceEntry, PlaceKind, Structure,
};
use crate::{Control, Error, ServerInfo};
use api::Api;
use console::Known;

pub use changes::write_changes;

/// Connects to a server.
pub(super) fn open(context: Context, control: &Control) -> Result<Box<dyn Backend>, Error> {
    let (api, info) = Api::open(context, control)?;
    Ok(Box::new(SearchStore {
        api,
        info,
        known: Known::default(),
    }))
}

/// A server with Elasticsearch or OpenSearch.
#[derive(Debug)]
struct SearchStore {
    api: Api,
    info: ServerInfo,
    /// The names for the suggestions.
    known: Known,
}

impl Backend for SearchStore {
    fn info(&self) -> ServerInfo {
        self.info.clone()
    }

    fn places(&self, parent: Option<&Place>, control: &Control) -> Result<Vec<PlaceEntry>, Error> {
        match parent {
            None => {
                let names = self.names(control)?;
                self.known.learn_places(&names);
                Ok(names)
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
