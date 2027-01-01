//! Amazon DynamoDB, with its HTTP API.

mod access;
mod api;
mod apply;
mod changes;
mod compare;
mod condition;
mod console;
mod documents;
mod failure;
mod partiql;
mod places;
mod request;
mod sign;
mod structure;
mod table;
mod value;
mod work;

use super::{
    Backend, ChangePlan, ChangeReport, Console, Context, Document, DocumentChange, DocumentPage,
    DocumentQuery, Documents, Mark, Permit, Place, PlaceEntry, PlaceKind, Structure,
};
use crate::{Control, Error, ServerInfo};
pub use access::{host_of_region, region_of_host};
use api::Api;

pub use condition::write_condition;

/// The version of the API. The service has no other version.
const VERSION: &str = "2012-08-10";

/// Connects to a region of the service.
pub(super) fn open(context: Context, control: &Control) -> Result<Box<dyn Backend>, Error> {
    let api = Api::open(context, control)?;
    Ok(Box::new(DynamoStore {
        api,
        known: console::Known::default(),
    }))
}

/// A region of DynamoDB.
#[derive(Debug)]
struct DynamoStore {
    api: Api,
    /// The names for the suggestions of the console.
    known: console::Known,
}

impl Backend for DynamoStore {
    fn info(&self) -> ServerInfo {
        ServerInfo {
            product: "DynamoDB".to_owned(),
            version: VERSION.to_owned(),
            database: Some(self.api.region.clone()),
        }
    }

    fn places(&self, parent: Option<&Place>, control: &Control) -> Result<Vec<PlaceEntry>, Error> {
        match parent {
            None => self
                .tables(control)
                .inspect(|entries| self.known.learn_places(entries)),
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
