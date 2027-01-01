//! Runs the statements of the user.

use std::{ops::Range, time::Duration};

use super::{CassandraStore, Console, Permit, Place};
use crate::{
    Control, Error, Reply, Suggestions,
    store::{Command, Language, mask::MASK},
};

impl Console for CassandraStore {
    fn language(&self) -> Language {
        Language::Cql
    }

    fn plan(&self, _: &str, _: Range<usize>) -> Vec<Command> {
        Vec::new()
    }

    fn run(
        &self,
        _: &Command,
        _: Option<&Place>,
        _: usize,
        _: Option<Permit>,
        _: &Control,
        _: &mut dyn FnMut(Reply),
    ) -> Result<Duration, Error> {
        Err(Error::NotPossible(
            "Yorozu cannot run statements for Cassandra yet.".to_owned(),
        ))
    }

    fn suggest(&self, _: &str, offset: usize, _: Option<&Place>) -> Suggestions {
        Suggestions {
            range: offset..offset,
            candidates: Vec::new(),
        }
    }

    /// Hides the complete text, because nothing finds the passwords in it yet.
    fn mask_secrets(&self, _: &str) -> String {
        MASK.to_owned()
    }
}
