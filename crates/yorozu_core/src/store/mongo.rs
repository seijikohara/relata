//! MongoDB, and databases with its protocol.

mod access;
mod apply;
mod changes;
mod channel;
mod console;
mod cursors;
mod dates;
mod documents;
mod failure;
mod fields;
mod health;
mod hub;
mod known;
mod link;
mod names;
mod places;
mod settings;
mod structure;
mod values;

use cursors::Cursors;
use hub::Hub;

pub use changes::write_changes;

use super::{Backend, Console, Context, Documents, Place, PlaceEntry, Structure};
use crate::{Control, Error, ServerInfo, Target};

/// Connects to a server or to a group of servers.
pub(super) fn open(context: Context, control: &Control) -> Result<Box<dyn Backend>, Error> {
    let Target::MongoDb(cluster) = &context.connector.profile.target else {
        return Err(Error::NotPossible(
            "The profile is not for MongoDB.".to_owned(),
        ));
    };
    let cluster = cluster.clone();
    let hub = Hub::open(context, cluster, control)?;
    Ok(Box::new(Mongo {
        hub,
        cursors: Cursors::default(),
    }))
}

/// A database of MongoDB that the user connected to.
#[derive(Debug)]
struct Mongo {
    hub: Hub,
    cursors: Cursors,
}

impl Backend for Mongo {
    fn info(&self) -> ServerInfo {
        self.hub.info()
    }

    fn places(&self, parent: Option<&Place>, control: &Control) -> Result<Vec<PlaceEntry>, Error> {
        self.hub.places(parent, control)
    }

    fn structure(&self, place: &Place, control: &Control) -> Result<Structure, Error> {
        self.hub.structure(place, control)
    }

    fn documents(&self) -> Option<&dyn Documents> {
        Some(self)
    }

    fn console(&self) -> &dyn Console {
        self
    }

    fn close(&self) {
        self.cursors.clear();
        self.hub.close();
    }
}
