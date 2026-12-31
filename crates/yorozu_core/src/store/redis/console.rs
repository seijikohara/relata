//! Runs the commands of the user.

use std::{
    ops::Range,
    sync::PoisonError,
    time::{Duration, Instant},
};

use redis::{Cmd, Value};

use super::{
    Console, Permit, Place, RedisStore,
    cancel::{End, Kind, Running, Task, stop},
    commands::Rating,
    reply::{ERROR, data, error_text, items, replies, table},
    script::{Script, selected},
    secrets::{hide, mask},
    suggest::suggest,
    wire::{Wire, command, convert},
    words::Word,
};
use crate::{Access, Control, Data, Error, Reply, ServerError, Suggestions, store};

/// The commands that change their connection. The next command gets a new one.
const CONNECTION_COMMANDS: [&str; 5] = ["client", "readonly", "readwrite", "asking", "debug"];
/// The names of the columns for the answers of a transaction.
const ANSWERS: [&str; 2] = ["Command", "Result"];

impl RedisStore {
    /// Rates all commands of a text. The parts of a transaction count together.
    fn rate(&self, script: &Script) -> Rating {
        let mut all = Rating {
            access: Access::Read,
            danger: None,
            refusal: None,
        };
        for words in script.commands() {
            let rating = self.table.rate(words);
            if rating.access == Access::Write {
                all.access = Access::Write;
            }
            all.danger = all.danger.or(rating.danger);
            all.refusal = all.refusal.or(rating.refusal);
        }
        all
    }

    /// Sends the commands, and ends them on the server after a cancellation.
    fn send(
        &self,
        script: &Script,
        access: Access,
        database: u32,
        control: &Control,
    ) -> Result<Vec<Value>, Error> {
        // The transaction starts with a request of its own.
        let lines = script
            .lines
            .iter()
            .skip(usize::from(script.is_transaction()));
        let commands: Vec<Cmd> = lines
            .map(|words| command(words.iter().map(|word| &word.bytes)))
            .collect();
        let mut is_retry = false;
        loop {
            let wire = self.hub.run(control, async |token| {
                if is_retry {
                    // The server closed the other connections at the same time.
                    self.hub.open(database, token).await
                } else {
                    self.hub.lease(database, token).await
                }
            })?;
            match self.send_with(&wire, &commands, script, control) {
                // The server can have performed a change before the connection ended.
                Err(Error::ConnectionLost(_)) if (access == Access::Read || !is_retry) && !is_retry => {
                    is_retry = true;
                }
                Ok(answers) => {
                    let keeps_state = script.commands().iter().all(|words| {
                        !CONNECTION_COMMANDS
                            .iter()
                            .any(|name| is_command(words, name))
                    });
                    if keeps_state {
                        self.hub.give_back(database, wire);
                    }
                    return Ok(answers);
                }
                Err(error) => return Err(error),
            }
        }
    }

    fn send_with(
        &self,
        wire: &Wire,
        commands: &[Cmd],
        script: &Script,
        control: &Control,
    ) -> Result<Vec<Value>, Error> {
        if script.is_transaction() {
            self.hub
                .run(control, async |_| wire.start_transaction().await)?;
        }
        let mut running: Running<'_> = Box::pin(wire.requests(commands));
        let mut is_sent = false;
        let result = self.hub.run(control, async |_| {
            is_sent = true;
            (&mut running).await
        });
        match result {
            Err(reason @ (Error::Canceled | Error::Closed)) if is_sent => {
                let kinds = script.commands().iter();
                let kind = kinds
                    .filter_map(|words| words.first())
                    .map(|name| Kind::of(&name.bytes))
                    .find(|kind| *kind != Kind::Waiting)
                    .unwrap_or(Kind::Waiting);
                let task = Task {
                    kind,
                    is_reading: self.rate(script).access == Access::Read,
                    is_transaction: script.is_transaction(),
                };
                match stop(&self.hub, wire, task, running)? {
                    // The command ended before the cancellation.
                    End::Answered(answers) => Ok(answers),
                    End::Stopped => Err(reason),
                }
            }
            result => result,
        }
    }
}

impl Console for RedisStore {
    fn language(&self) -> store::Language {
        store::Language::RedisCommands
    }

    fn plan(&self, text: &str, selection: Range<usize>) -> Vec<store::Command> {
        let ranges = selected(text, selection).into_iter();
        ranges
            .map(|range| {
                let text = &text[range.clone()];
                // The command explains the problem in its text when it runs.
                let rating = Script::read(text).map(|script| self.rate(&script));
                let (access, danger) = match rating {
                    Ok(rating) if rating.refusal.is_some() => (Access::Read, None),
                    Ok(rating) => (rating.access, rating.danger),
                    Err(_) => (Access::Read, None),
                };
                store::Command {
                    range,
                    text: text.to_owned(),
                    access,
                    danger: danger.map(str::to_owned),
                }
            })
            .collect()
    }

    fn run(
        &self,
        command: &store::Command,
        place: Option<&Place>,
        limit: usize,
        permit: Option<Permit>,
        control: &Control,
        on_reply: &mut dyn FnMut(Reply),
    ) -> Result<Duration, Error> {
        let script = Script::read(&command.text)?;
        // The text decides, because the caller can have changed the other fields.
        let rating = self.rate(&script);
        if let Some(refusal) = rating.refusal {
            return Err(Error::NotPossible(refusal.to_owned()));
        }
        if permit.is_none() && rating.access == Access::Write {
            return Err(Error::Protected);
        }
        let database = self.database(place)?;
        let _running = self.running.read().unwrap_or_else(PoisonError::into_inner);
        let start = Instant::now();
        let result = self.send(&script, rating.access, database, control);
        let time = start.elapsed();
        let answers = match result {
            // The server closes all connections instead of an answer.
            Err(Error::ConnectionLost(_)) if is_command(&script.lines[0], "shutdown") => {
                on_reply(Reply::Message("The server stopped.".to_owned()));
                return Ok(time);
            }
            result => result.map_err(|error| hide_in(error, &script))?,
        };
        for reply in results(&script, &command.text, answers, limit)? {
            on_reply(reply);
        }
        Ok(time)
    }

    fn suggest(&self, text: &str, offset: usize, place: Option<&Place>) -> Suggestions {
        let database = self.database(place).unwrap_or(self.first);
        let descriptions = self.descriptions.get();
        suggest(
            text,
            offset,
            &self.table,
            descriptions,
            &self.seen,
            database,
        )
    }

    fn mask_secrets(&self, text: &str) -> String {
        mask(text)
    }
}

fn is_command(words: &[Word], name: &str) -> bool {
    words.first().is_some_and(|word| word.is(name))
}

/// Hides the passwords of the commands in an error. Some servers repeat the arguments.
fn hide_in(error: Error, script: &Script) -> Error {
    let hide = |text: &str| hide(text, script.lines.iter().map(Vec::as_slice));
    match error {
        Error::Server(error) => Error::Server(ServerError {
            message: hide(&error.message),
            ..error
        }),
        Error::CancelFailed(reason) => Error::CancelFailed(hide(&reason)),
        error => error,
    }
}

/// Converts the answers of a command, or of the lines of a transaction after `MULTI`.
fn results(
    script: &Script,
    text: &str,
    answers: Vec<Value>,
    limit: usize,
) -> Result<Vec<Reply>, Error> {
    // The commands before the last one answer only that they wait for `EXEC`.
    for (index, answer) in answers.iter().enumerate() {
        if let Value::ServerError(error) = answer {
            let error = match convert(error) {
                Error::Server(error) if script.is_transaction() => Error::Server(ServerError {
                    line: script.line_number(text, index + 1),
                    ..error
                }),
                error => error,
            };
            return Err(hide_in(error, script));
        }
    }
    let answer = answers.into_iter().next_back().unwrap_or_default();
    if !script.is_transaction() || !matches!(answer, Value::Array(_)) {
        return Ok(replies(answer, &script.lines[0], limit));
    }
    let commands = script.commands().iter().zip(items(answer));
    let rows = commands.map(|(words, answer)| {
        let text = super::words::join(words.iter().map(|word| word.bytes.as_slice()));
        let answer = match answer {
            Value::ServerError(error) => {
                let text = hide(&error_text(&error), [words.as_slice()]);
                Data::typed(ERROR, [Data::Text(text)])
            }
            answer => data(answer),
        };
        vec![Data::Text(mask(&text)), answer]
    });
    Ok(table(ANSWERS, rows, limit))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn error() -> Value {
        redis::parse_redis_value(b"-ERR wrong 'pw'\r\n").unwrap()
    }

    #[test]
    fn a_transaction_has_one_table() {
        let text = "MULTI\nINCR a\nAUTH pw\nEXEC";
        let script = Script::read(text).unwrap();
        let queued = || Value::SimpleString("QUEUED".to_owned());
        let result = Value::Array(vec![Value::Int(2), error()]);
        let answers = vec![queued(), queued(), result];
        let replies = results(&script, text, answers, 10).unwrap();
        let [Reply::Rows { columns, rows }] = replies.as_slice() else {
            panic!("{replies:?} is not a table");
        };
        assert_eq!(**columns, ANSWERS);
        assert_eq!(rows[0], [Data::text("INCR a"), Data::integer(2)]);
        assert_eq!(rows[1][0], Data::text("AUTH ***"));
        let hidden = Data::typed(ERROR, [Data::text("ERR wrong '***'")]);
        assert_eq!(rows[1][1], hidden);
    }

    #[test]
    fn a_rejected_line_has_its_number() {
        let text = "MULTI\r\nINCR a\n\n# comment\n  AUTH pw\nEXEC";
        let script = Script::read(text).unwrap();
        let queued = Value::SimpleString("QUEUED".to_owned());
        let answers = vec![queued, error(), Value::Nil];
        let Err(Error::Server(problem)) = results(&script, text, answers, 10) else {
            panic!("the transaction has an error");
        };
        assert_eq!(problem.line, Some(4));
        assert_eq!(problem.message, "wrong '***'");
    }
}
