//! Runs commands in the style of the MongoDB shell.
//!
//! The module translates each command into the commands of the server, and it runs no
//! JavaScript. The rules for a protected connection examine the translated commands, so
//! the shell and `runCommand` follow the same rules.

mod answer;
mod collection;
mod database;
mod mask;
mod operators;
mod parse;
mod request;
mod scan;
mod suggest;
mod write;

use std::{
    ops::Range,
    time::{Duration, Instant},
};

use answer::Sink;
use request::Request;

use super::Mongo;
use crate::{
    Access, Control, Data, Error, Suggestions,
    store::{Command, Console, Language, Permit, Place, Reply},
};

const NO_DATABASE: &str = "The command needs a database. Select one, or start with \
     db.getSiblingDB(\"name\").";

impl Console for Mongo {
    fn language(&self) -> Language {
        Language::MongoShell
    }

    fn plan(&self, text: &str, selection: Range<usize>) -> Vec<Command> {
        plan(text, selection)
    }

    fn run(
        &self,
        command: &Command,
        place: Option<&Place>,
        limit: usize,
        permit: Option<Permit>,
        control: &Control,
        on_reply: &mut dyn FnMut(Reply),
    ) -> Result<Duration, Error> {
        let request = request(command, place)?;
        self.send(request, limit, permit, control, on_reply)
    }

    fn explain(
        &self,
        command: &Command,
        place: Option<&Place>,
        control: &Control,
    ) -> Result<Option<Data>, Error> {
        let Some(request) = request(command, place)?.explained() else {
            return Ok(None);
        };
        let mut plan = None;
        let on_reply = &mut |reply| {
            if let Reply::Value(value) = reply {
                plan = Some(value);
            }
        };
        self.send(request, 1, None, control, on_reply)?;
        Ok(plan)
    }

    fn suggest(&self, text: &str, offset: usize, place: Option<&Place>) -> Suggestions {
        suggest::suggest(text, offset, place.map(Place::root), &self.hub.known)
    }

    fn mask_secrets(&self, text: &str) -> String {
        mask::mask_secrets(text)
    }
}

impl Mongo {
    /// Runs a request, and returns the time without the work of the caller.
    fn send(
        &self,
        request: Request,
        limit: usize,
        permit: Option<Permit>,
        control: &Control,
        on_reply: &mut dyn FnMut(Reply),
    ) -> Result<Duration, Error> {
        let database = request.database.clone();
        let database = database.ok_or_else(|| Error::NotPossible(NO_DATABASE.to_owned()))?;
        let start = Instant::now();
        let mut elapsed_in_caller = Duration::ZERO;
        let on_reply = &mut |reply| {
            let start = Instant::now();
            on_reply(reply);
            elapsed_in_caller += start.elapsed();
        };
        if request.access() == Access::Read {
            let work = |channel, parts| {
                let sink = Sink::Parts(parts);
                answer::perform(channel, database.clone(), request.clone(), limit, sink)
            };
            self.hub.read_parts(control, work, on_reply)?;
        } else {
            let permit = permit.ok_or(Error::Protected)?;
            let replies = self.hub.change(permit, control, |channel| {
                let sink = Sink::Kept(Vec::new());
                answer::perform(channel, database.clone(), request.clone(), limit, sink)
            })?;
            replies.into_iter().for_each(on_reply);
        }
        Ok(start.elapsed().saturating_sub(elapsed_in_caller))
    }
}

/// Translates a command for the server.
fn request(command: &Command, place: Option<&Place>) -> Result<Request, Error> {
    request::request(&command.text, place.map(Place::root)).map_err(Error::Syntax)
}

/// Finds the commands for a selection. A command with a mistake counts as a change.
fn plan(text: &str, selection: Range<usize>) -> Vec<Command> {
    let ranges = match selection.is_empty() {
        true => scan::command_at(text, selection.start)
            .into_iter()
            .collect(),
        false => {
            let selected = text.get(selection.clone()).unwrap_or_default();
            let ranges = scan::commands(selected).into_iter();
            let start = selection.start;
            ranges
                .map(|range| range.start + start..range.end + start)
                .collect::<Vec<_>>()
        }
    };
    let commands = ranges.into_iter().map(|range| {
        let text = text[range.clone()].to_owned();
        let request = request::request(&text, None);
        let (access, danger) = match &request {
            Ok(request) => (request.access(), request.danger()),
            Err(_) => (Access::Write, None),
        };
        Command {
            range,
            text,
            access,
            danger,
        }
    });
    commands.collect()
}

#[cfg(test)]
mod tests;
