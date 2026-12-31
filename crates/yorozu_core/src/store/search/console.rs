//! Runs the requests of the user.

use std::{ops::Range, time::Duration};

use super::{Console, Permit, Place, SearchStore};
use crate::{Control, Error, Reply, Suggestions, store};

impl Console for SearchStore {
    fn language(&self) -> store::Language {
        store::Language::SearchRequests
    }

    fn plan(&self, _: &str, _: Range<usize>) -> Vec<store::Command> {
        Vec::new()
    }

    fn run(
        &self,
        _: &store::Command,
        _: Option<&Place>,
        _: usize,
        _: Option<Permit>,
        _: &Control,
        _: &mut dyn FnMut(Reply),
    ) -> Result<Duration, Error> {
        Err(Error::NotPossible(
            "Yorozu cannot run requests for this database yet.".to_owned(),
        ))
    }

    fn suggest(&self, _: &str, offset: usize, _: Option<&Place>) -> Suggestions {
        Suggestions {
            range: offset..offset,
            candidates: Vec::new(),
        }
    }

    fn mask_secrets(&self, text: &str) -> String {
        text.to_owned()
    }
}
