//! Neo4j.

mod answer;
mod script;
mod value;
mod words;

use super::{Backend, Context};
use crate::{Control, Error};

/// Connects to a server.
pub(super) fn open(_: Context, _: &Control) -> Result<Box<dyn Backend>, Error> {
    Err(Error::NotPossible(
        "Yorozu cannot open Neo4j yet.".to_owned(),
    ))
}
