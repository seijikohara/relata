//! Runs the requests of the user.
//!
//! 1. [`parse`] translates the text into the message for the server.
//! 2. [`Checked`] examines the message, because the server has no mode that only reads.
//! 3. The server receives the same message, without another change.

mod answer;
mod danger;
mod mask;
mod parse;
mod scan;
mod suggest;
mod words;

use std::{
    ops::Range,
    time::{Duration, Instant},
};

use hyper::Method;

use super::{
    Console, Permit, Place, SearchStore,
    access::{self, split},
    failure, json,
    request::{Checked, Message},
    work::Answer,
};
use crate::{Access, Control, Data, Error, Reply, Suggestions, store};
use parse::{Parsed, parse};

pub(super) use suggest::Known;

/// The parameters of a search that also describe its condition.
const CONDITION_PARAMETERS: [&str; 9] = [
    "allow_no_indices",
    "analyze_wildcard",
    "analyzer",
    "default_operator",
    "df",
    "expand_wildcards",
    "ignore_unavailable",
    "lenient",
    "q",
];

impl Console for SearchStore {
    fn language(&self) -> store::Language {
        store::Language::SearchRequests
    }

    fn plan(&self, text: &str, selection: Range<usize>) -> Vec<store::Command> {
        let ranges = scan::selected(text, selection).into_iter();
        let release = self.api.release();
        let commands = ranges.map(|range| {
            let text = text[range.clone()].to_owned();
            // A request with a mistake counts as a change.
            let (access, danger) = match (parse(&text), &release) {
                (Ok(Parsed { message, .. }), Ok(release)) => {
                    (access::rate(&message, *release), danger::danger(&message))
                }
                _ => (Access::Write, None),
            };
            store::Command {
                range,
                text,
                access,
                danger,
            }
        });
        commands.collect()
    }

    fn run(
        &self,
        command: &store::Command,
        _: Option<&Place>,
        limit: usize,
        permit: Option<Permit>,
        control: &Control,
        on_reply: &mut dyn FnMut(Reply),
    ) -> Result<Duration, Error> {
        // The text decides, because the caller can have changed the other fields.
        let parsed = parse(&command.text).map_err(Error::Syntax)?;
        let request = Checked::new(parsed.message.clone(), self.api.release()?, permit)?;
        let start = Instant::now();
        let answer = self.ask(&request, control)?;
        let time = start.elapsed();
        let replies = answer::replies(request.message(), request.access(), &answer, limit);
        let replies = replies.map_err(|error| locate(error, &command.text, &parsed, &answer))?;
        replies.into_iter().for_each(on_reply);
        Ok(time)
    }

    fn explain(
        &self,
        command: &store::Command,
        _: Option<&Place>,
        control: &Control,
    ) -> Result<Option<Data>, Error> {
        let parsed = parse(&command.text).map_err(Error::Syntax)?;
        let Some(message) = explained(&parsed.message)? else {
            return Ok(None);
        };
        let request = Checked::new(message, self.api.release()?, None)?;
        let answer = self.ask(&request, control)?;
        match answer.status.is_success() {
            true => json::read(&answer.body).map(Some),
            false => Err(failure::explain(answer.status, &answer.body, Access::Read)),
        }
    }

    fn suggest(&self, text: &str, offset: usize, place: Option<&Place>) -> Suggestions {
        self.known.suggest(text, offset, place.map(Place::name))
    }

    fn mask_secrets(&self, text: &str) -> String {
        mask::mask_secrets(text)
    }
}

impl SearchStore {
    fn ask(&self, request: &Checked, control: &Control) -> Result<Answer, Error> {
        self.api.run(control, request.access(), async |work| {
            work.ask(request).await
        })
    }
}

/// Creates the request that describes the condition of a search. The server does not search.
fn explained(message: &Message) -> Result<Option<Message>, Error> {
    let (path, parameters) = split(&message.path);
    let is_known = matches!(message.method, Method::GET | Method::POST);
    let index = ["/_search", "/_count"]
        .iter()
        .find_map(|operation| path.strip_suffix(operation));
    let Some(index) =
        index.filter(|index| is_known && !index.trim_start_matches('/').contains('/'))
    else {
        return Ok(None);
    };
    let body = message.body.as_deref().map(Data::parse).transpose();
    let body = body.map_err(Error::Syntax)?.unwrap_or(Data::Null);
    // The point in time contains the indexes, and the server cannot describe it.
    if body.get("pit").is_some() {
        return Ok(None);
    }
    let mut path = format!("{index}/_validate/query?explain=true&rewrite=true");
    for parameter in parameters.split('&') {
        let name = parameter.split('=').next().unwrap_or_default();
        if CONDITION_PARAMETERS.contains(&name) {
            path.push('&');
            path.push_str(parameter);
        }
    }
    let message = Message::new(Method::POST, path);
    Ok(Some(match body.get("query") {
        Some(query) => message.with(&json::object([("query", query.clone())]))?,
        None => message,
    }))
}

/// Adds the position in the text of the user to an error of the server.
fn locate(error: Error, text: &str, parsed: &Parsed, answer: &Answer) -> Error {
    let Error::Server(mut error) = error else {
        return error;
    };
    let location = failure::location(&answer.body);
    let position = location.and_then(|(line, column)| parsed.position(line, column));
    if let Some(position) = position {
        let before = &text[..text.floor_char_boundary(position)];
        error.position = Some(before.chars().count());
        error.line = Some(before.matches('\n').count());
    }
    Error::Server(error)
}
