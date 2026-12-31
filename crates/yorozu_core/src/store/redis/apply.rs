//! Performs changes in one transaction.

mod check;
mod draft;
mod state;

use redis::Value;

use super::{
    ChangeReport, KeyChange, KeyName,
    commands::CommandTable,
    hub::Hub,
    reply::{items, text},
    wire::{Wire, command, convert},
};
use crate::{Control, Error, link::CANCEL_TIMEOUT};
use draft::{Draft, Undo};

/// Why Yorozu does not know whether the changes happened.
const NO_ANSWER: &str = "The server did not confirm the end of the transaction in time.";

/// Performs all changes or none.
///
/// The server watches the keys while Yorozu compares them with the values that the user
/// saw. The transaction then runs only if nobody changed a key in the meantime.
pub(super) fn apply(
    hub: &Hub,
    table: &CommandTable,
    database: u32,
    changes: &[KeyChange],
    control: &Control,
) -> Result<ChangeReport<KeyChange>, Error> {
    if changes.is_empty() {
        return Ok(ChangeReport {
            applied: 0,
            failure: None,
            undo: Vec::new(),
        });
    }
    let (wire, draft) = hub.run(control, async |token| {
        let wire = hub.open(database, token).await?;
        wire.send(&watch(changes)).await?;
        let reader = hub.shared(database, token).await?;
        let mut draft = Draft::new(&wire, reader, table);
        for change in changes {
            draft.add(change).await?;
        }
        let draft = draft.finish();
        Ok((wire, draft))
    })?;
    let answers = run(hub, &wire, &draft, control)?;
    let mut answers = answers.into_iter();
    answers.next();
    let queued: Vec<Value> = answers.by_ref().take(draft.commands.len()).collect();
    let result = answers.next().unwrap_or_default();
    // A command that the server does not accept ends the transaction. The explanation of
    // the command is better than the one of the transaction.
    if let Some(error) = queued.iter().find_map(server_error) {
        return Err(error);
    }
    match result {
        Value::Nil => Err(Error::Conflict(describe(changes))),
        Value::ServerError(error) => Err(convert(&error)),
        result => Ok(report(changes, draft, &items(result))),
    }
}

/// The commands of all changes, and how to undo them.
#[derive(Debug)]
struct Prepared {
    commands: Vec<Vec<Vec<u8>>>,
    /// The number of commands until the end of each change.
    ends: Vec<usize>,
    undo: Vec<Undo>,
}

/// Sends the transaction. The server performs it completely or not at all, so a
/// cancellation after this moment waits for the answer.
fn run(hub: &Hub, wire: &Wire, draft: &Prepared, control: &Control) -> Result<Vec<Value>, Error> {
    let mut commands = vec![command(["MULTI"])];
    commands.extend(draft.commands.iter().map(command));
    commands.push(command(["EXEC"]));
    let mut answers = Box::pin(wire.requests(&commands));
    let mut is_sent = false;
    let result = hub.run(control, async |_| {
        is_sent = true;
        (&mut answers).await
    });
    match result {
        Err(Error::Canceled | Error::Closed) if is_sent => {
            let mut late = None;
            hub.finish(CANCEL_TIMEOUT, async { late = Some(answers.await) });
            late.unwrap_or_else(|| Err(Error::CancelFailed(NO_ANSWER.to_owned())))
        }
        result => result,
    }
}

/// Reads the answers of the commands in the transaction.
fn report(changes: &[KeyChange], draft: Prepared, answers: &[Value]) -> ChangeReport<KeyChange> {
    // The other commands of a transaction also run after an error.
    let failure = answers
        .iter()
        .enumerate()
        .find_map(|(index, answer)| Some((index, server_error(answer)?)));
    if let Some((index, error)) = failure {
        return ChangeReport {
            applied: draft.ends.iter().filter(|end| **end <= index).count(),
            failure: Some(error),
            undo: Vec::new(),
        };
    }
    let undo = draft.undo.into_iter().rev().map(|undo| match undo {
        Undo::Change(change) => Some(change),
        Undo::Entry { name, command } => Some(KeyChange::RemoveEntry {
            name,
            id: text(answers.get(command)?)?,
        }),
        Undo::Impossible => None,
    });
    ChangeReport {
        applied: changes.len(),
        failure: None,
        // A list with a gap would restore a state that never existed.
        undo: undo.collect::<Option<Vec<_>>>().unwrap_or_default(),
    }
}

fn server_error(answer: &Value) -> Option<Error> {
    match answer {
        Value::ServerError(error) => Some(convert(error)),
        _ => None,
    }
}

fn watch(changes: &[KeyChange]) -> redis::Cmd {
    let mut watch = command(["WATCH"]);
    for change in changes {
        watch.arg(&name(change).0);
        if let KeyChange::Rename { to, .. } = change {
            watch.arg(&to.0);
        }
    }
    watch
}

/// Describes the keys of a transaction that another user stopped.
fn describe(changes: &[KeyChange]) -> String {
    let first = name(&changes[0]);
    if changes.iter().all(|change| name(change) == first) {
        format!("the key {first}")
    } else {
        "one of the keys".to_owned()
    }
}

/// Returns the name of the key of a change.
fn name(change: &KeyChange) -> &KeyName {
    match change {
        KeyChange::Create { name, .. }
        | KeyChange::SetText { name, .. }
        | KeyChange::SetField { name, .. }
        | KeyChange::SetItem { name, .. }
        | KeyChange::Push { name, .. }
        | KeyChange::SetMember { name, .. }
        | KeyChange::SetScore { name, .. }
        | KeyChange::AddEntry { name, .. }
        | KeyChange::RemoveEntry { name, .. }
        | KeyChange::SetJson { name, .. }
        | KeyChange::SetExpiry { name, .. }
        | KeyChange::Rename { name, .. }
        | KeyChange::Delete { name }
        | KeyChange::Restore { name, .. } => name,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn change(name: &str) -> KeyChange {
        KeyChange::Delete {
            name: KeyName::new(name),
        }
    }

    fn prepared(undo: Vec<Undo>) -> Prepared {
        Prepared {
            commands: vec![Vec::new(); 3],
            ends: vec![1, 3],
            undo,
        }
    }

    #[test]
    fn the_last_change_is_the_first_one_to_undo() {
        let changes = [change("a"), change("b")];
        let undo = vec![
            Undo::Change(change("c")),
            Undo::Entry {
                name: KeyName::new("s"),
                command: 1,
            },
        ];
        let answers = [
            Value::Int(1),
            Value::BulkString("5-0".into()),
            Value::Int(1),
        ];
        let report = report(&changes, prepared(undo), &answers);
        let entry = KeyChange::RemoveEntry {
            name: KeyName::new("s"),
            id: "5-0".to_owned(),
        };
        assert_eq!(report.applied, 2);
        assert_eq!(report.undo, [entry, change("c")]);
    }

    #[test]
    fn a_change_without_a_way_back_removes_the_undo_of_all() {
        let undo = vec![Undo::Change(change("c")), Undo::Impossible];
        let report = report(&[change("a"), change("b")], prepared(undo), &[]);
        assert_eq!((report.applied, report.undo.len()), (2, 0));
    }

    #[test]
    fn a_failed_command_ends_the_count() {
        let error = redis::parse_redis_value(b"-OOM no memory\r\n").unwrap();
        let answers = [Value::Int(1), Value::Int(1), error];
        let changes = [change("a"), change("b")];
        let report = report(&changes, prepared(Vec::new()), &answers);
        assert_eq!(report.applied, 1);
        assert_eq!(report.failure.unwrap().to_string(), "no memory (OOM)");
    }

    #[test]
    fn a_conflict_names_the_key() {
        assert_eq!(describe(&[change("a"), change("a")]), "the key a");
        assert_eq!(describe(&[change("a"), change("b")]), "one of the keys");
    }
}
