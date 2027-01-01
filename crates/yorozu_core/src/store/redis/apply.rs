//! Performs changes in one transaction.

mod draft;
#[cfg(test)]
mod sent;
mod state;
mod undo;

use redis::{Cmd, Value};

use super::{
    ChangeReport, KeyChange, KeyName,
    commands::CommandTable,
    hub::Hub,
    reply::items,
    wire::{Wire, command, convert},
};
use crate::{Control, Error, link::CANCEL_TIMEOUT};
use draft::Draft;
use undo::Undo;

/// Why Yorozu does not know whether the changes happened.
const NO_ANSWER: &str = "The server did not confirm the end of the transaction in time.";

/// Performs all changes or none.
///
/// The server watches the keys while Yorozu compares them with the values that the user
/// saw. The transaction then runs only if nobody changed a key in the meantime.
pub(super) fn apply(
    hub: &Hub,
    table: &CommandTable,
    misses_expiry: bool,
    database: u32,
    changes: &[KeyChange],
    control: &Control,
) -> Result<ChangeReport<KeyChange>, Error> {
    if changes.is_empty() {
        return Ok(ChangeReport {
            applied: 0,
            failure: None,
            refused: None,
            undo: Vec::new(),
        });
    }
    let (wire, draft) = hub.run(control, async |token| {
        let wire = hub.open(database, token).await?;
        wire.send(&watch(changes)).await?;
        let reader = hub.shared(database, token).await?;
        let mut draft = Draft::new(&wire, reader, table, misses_expiry);
        for change in changes {
            draft.add(change).await?;
        }
        let draft = draft.finish();
        Ok((wire, draft))
    })?;
    let answers = run(hub, &wire, &draft, control)?;
    let mut answers = answers.into_iter();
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
        result => report(changes, draft, &items(result)),
    }
}

/// The commands of all changes, and how to undo them.
#[derive(Debug)]
struct Prepared {
    commands: Vec<Vec<Vec<u8>>>,
    undo: Vec<Undo>,
}

/// Sends the transaction, and returns the answers after the one of `MULTI`. The server
/// performs the commands together, so a cancellation after this moment waits for the answer.
fn run(hub: &Hub, wire: &Wire, draft: &Prepared, control: &Control) -> Result<Vec<Value>, Error> {
    let mut commands: Vec<Cmd> = draft.commands.iter().map(command).collect();
    commands.push(command(["EXEC"]));
    let mut answers = Box::pin(wire.requests(&commands));
    let mut is_sent = false;
    let result = hub.run(control, async |_| {
        wire.start_transaction().await?;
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
fn report(
    changes: &[KeyChange],
    draft: Prepared,
    answers: &[Value],
) -> Result<ChangeReport<KeyChange>, Error> {
    // The server also performs the commands after an error, so a report with the number of
    // the changes before the error would be wrong.
    if let Some(error) = answers.iter().find_map(server_error) {
        return Err(Error::Incomplete(format!("{error}.")));
    }
    let undo = draft.undo.into_iter().rev();
    let undo = undo.map(|undo| undo.change(answers));
    Ok(ChangeReport {
        applied: changes.len(),
        failure: None,
        refused: None,
        // A list with a gap would restore a state that never existed.
        undo: undo.collect::<Option<Vec<_>>>().unwrap_or_default(),
    })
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
    use super::{undo::Document, *};
    use crate::Data;

    fn change(name: &str) -> KeyChange {
        KeyChange::Delete {
            name: KeyName::new(name),
        }
    }

    fn prepared(undo: Vec<Undo>) -> Prepared {
        Prepared {
            commands: vec![Vec::new(); 3],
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
        let report = report(&changes, prepared(undo), &answers).unwrap();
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
        let report = report(&[change("a"), change("b")], prepared(undo), &[]).unwrap();
        assert_eq!((report.applied, report.undo.len()), (2, 0));
    }

    #[test]
    fn a_failed_command_warns_about_the_other_ones() {
        let error = redis::parse_redis_value(b"-OOM no memory\r\n").unwrap();
        let answers = [Value::Int(1), Value::Int(1), error];
        let changes = [change("a"), change("b")];
        let error = report(&changes, prepared(Vec::new()), &answers).unwrap_err();
        assert_eq!(error, Error::Incomplete("no memory (OOM).".to_owned()));
        let text = error.to_string();
        assert!(
            text.starts_with("no memory (OOM). The server can"),
            "{text}"
        );
    }

    #[test]
    fn the_undo_of_a_document_expects_the_text_of_the_server() {
        let answer = |text: &str| Value::BulkString(text.into());
        let answers = [
            Value::Okay,
            answer("[1000.0]"),
            Value::Okay,
            answer("[1.5]"),
        ];
        let undo = |before, after| Undo::Document {
            name: KeyName::new("a"),
            before,
            after,
        };
        let first = Data::parse("[0]").unwrap();
        let undo = vec![
            undo(1, Document::Known(first.clone())),
            undo(3, Document::Stored(1)),
        ];
        let changes = [change("a"), change("a")];
        let report = report(&changes, prepared(undo), &answers).unwrap();
        let set = |before: &str, after: &str| KeyChange::SetJson {
            name: KeyName::new("a"),
            before: Data::parse(before).unwrap(),
            after: Data::parse(after).unwrap(),
        };
        assert_eq!(
            report.undo,
            [set("[1.5]", "[1000.0]"), set("[1000.0]", "[0]")]
        );
    }

    #[test]
    fn a_conflict_names_the_key() {
        assert_eq!(describe(&[change("a"), change("a")]), "the key a");
        assert_eq!(describe(&[change("a"), change("b")]), "one of the keys");
    }
}
