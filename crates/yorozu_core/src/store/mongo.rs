//! MongoDB, and databases with its protocol.

mod access;
mod channel;
mod dates;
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

use hub::Hub;

use super::{Backend, Console, Context, Place, PlaceEntry, Structure};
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
    Ok(Box::new(Mongo { hub }))
}

/// A database of MongoDB that the user connected to.
#[derive(Debug)]
struct Mongo {
    hub: Hub,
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

    fn console(&self) -> &dyn Console {
        unimplemented!()
    }

    fn close(&self) {
        self.hub.close();
    }
}
