//! Runs the commands of the console.

use std::{ops::Range, time::Duration};

use super::{DynamoStore, Permit, Place};
use crate::{Command, Console, Control, Error, Language, Reply, Suggestions};

impl Console for DynamoStore {
    fn language(&self) -> Language {
        Language::PartiQl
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
            "Yorozu cannot run commands for DynamoDB yet.".to_owned(),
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
