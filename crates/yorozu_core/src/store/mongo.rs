//! MongoDB.

use super::{Backend, Context};
use crate::{Control, Error};

/// Connects to a server.
pub(super) fn open(_: Context, _: &Control) -> Result<Box<dyn Backend>, Error> {
    Err(Error::NotPossible(
        "Yorozu cannot open MongoDB yet.".to_owned(),
    ))
}
