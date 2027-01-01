//! Runs the statements and the operations of the user.
//!
//! 1. [`parse`] translates the text into an operation of the API, without the comments.
//! 2. [`Read`] accepts the operation if it certainly only reads. [`Write`] needs a permission for
//!    each other one.
//! 3. The server receives the same operation.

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

use super::{
    DynamoStore, Permit, Place, failure,
    request::{Read, Write},
};
use crate::{Access, Command, Console, Control, Error, Language, Reply, Suggestions};
use parse::{Parsed, parse};
use words::OPERATIONS;

pub(super) use scan::is_selection;
pub(super) use suggest::Known;

/// The operations that change the list of the tables and their indexes.
const NAMING: [&str; 6] = [
    "CreateTable",
    "DeleteTable",
    "ImportTable",
    "RestoreTableFromBackup",
    "RestoreTableToPointInTime",
    "UpdateTable",
];

impl Console for DynamoStore {
    fn language(&self) -> Language {
        Language::PartiQl
    }

    fn plan(&self, text: &str, selection: Range<usize>) -> Vec<Command> {
        let ranges = scan::selected(text, selection).into_iter();
        let commands = ranges.map(|range| {
            let text = text[range.clone()].to_owned();
            // A command with a mistake counts as a change.
            let (access, danger) = match parse(&text) {
                Ok(parsed) => (
                    Read::rate(&parsed.operation, &parsed.body),
                    danger::danger(&parsed),
                ),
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

    fn run(
        &self,
        command: &Command,
        _: Option<&Place>,
        limit: usize,
        permit: Option<Permit>,
        control: &Control,
        on_reply: &mut dyn FnMut(Reply),
    ) -> Result<Duration, Error> {
        // The text decides, because the caller can have changed the other fields.
        let parsed = parse(&command.text).map_err(Error::Syntax)?;
        let (operation, body) = (&parsed.operation, &parsed.body);
        let start = Instant::now();
        let result = match Read::rate(operation, body) {
            Access::Read => self.api.run(control, Access::Read, async |work| {
                work.ask(&parsed, &self.known, limit, on_reply).await
            }),
            Access::Write => {
                let permit = permit.ok_or(Error::Protected)?;
                let request = Write::operation(operation, body, permit);
                self.api.run(control, Access::Write, async |work| {
                    work.change(&parsed, &request, &self.known, on_reply).await
                })
            }
        };
        result.map_err(|error| locate(error, &command.text, &parsed))?;
        Ok(start.elapsed())
    }

    fn changes_names(&self, command: &Command) -> bool {
        changes_names(&command.text)
    }

    fn suggest(&self, text: &str, offset: usize, place: Option<&Place>) -> Suggestions {
        let keys = |table: &str| {
            let table = self.api.known(table);
            table.map_or_else(Vec::new, |table| table.key_names())
        };
        let selected = place.map(Place::root);
        self.known.suggest(text, offset, selected, &keys)
    }

    fn mask_secrets(&self, text: &str) -> String {
        mask::mask_secrets(text)
    }
}

/// Returns whether a command can change the list of the tables and their indexes. A statement
/// of PartiQL changes only items. A text with a mistake and an unknown operation count.
fn changes_names(text: &str) -> bool {
    let Ok(parsed) = parse(text) else {
        return true;
    };
    let operation = parsed.operation.as_str();
    NAMING.contains(&operation) || !OPERATIONS.contains(&operation)
}

/// Adds the position in the text of the user to an error of the server.
fn locate(error: Error, text: &str, parsed: &Parsed) -> Error {
    let Error::Server(mut error) = error else {
        return error;
    };
    let location = failure::location(&error.message);
    let position = location.and_then(|(line, column)| parsed.position(line, column));
    if let Some(position) = position {
        let before = &text[..text.floor_char_boundary(position)];
        error.position = Some(before.chars().count());
        error.line = Some(before.matches('\n').count());
    }
    Error::Server(error)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_an_operation_on_a_table_changes_the_names() {
        for text in [
            r#"CreateTable {"TableName": "orders"}"#,
            r#"updatetable {"TableName": "orders"}"#,
            r#"DeleteTable {"TableName": "orders"}"#,
            "ImportTable {}",
            "RestoreTableFromBackup {}",
            "RestoreTableToPointInTime {}",
            // The server can know a newer operation.
            "RenameTable {}",
            // Nobody knows what a text with a mistake does.
            "CreateTable {",
            "INSERT INTO \"orders",
            "",
        ] {
            assert!(changes_names(text), "{text}");
        }
        for text in [
            "SELECT * FROM \"orders\"",
            "INSERT INTO \"orders\" VALUE {'id': 'CreateTable'}",
            "UPDATE \"orders\" SET a = 1 WHERE id = 'a'",
            "DELETE FROM \"orders\" WHERE id = 'a'",
            r#"ExecuteStatement {"Statement": "DELETE FROM \"orders\" WHERE id = 'a'"}"#,
            r#"PutItem {"TableName": "orders"}"#,
            r#"BatchWriteItem {"RequestItems": {}}"#,
            r#"UpdateTimeToLive {"TableName": "orders"}"#,
            "CreateBackup {}",
            "ListTables",
        ] {
            assert!(!changes_names(text), "{text}");
        }
    }
}
