//! Sends the changes one after the other.

use std::cell::{Cell, RefCell};

use super::{
    CassandraStore, ChangeReport, DocumentChange, Permit,
    changes::{Draft, Step},
    request::Write,
    work::{Answer, Work},
};
use crate::{Control, Data, Error};

const CANCELED: &str = "You canceled the change after Yorozu sent it.";
const CLOSED: &str = "The connection was closed before the server answered.";

/// What the server performed. The value stays after a cancellation of the work.
#[derive(Default)]
struct Progress {
    /// The number of complete changes.
    applied: Cell<usize>,
    /// The reversal of each change that the server performed. `None` if the previous state is
    /// unknown.
    undo: RefCell<Vec<Option<DocumentChange>>>,
    /// Whether a statement waits for its answer.
    is_waiting: Cell<bool>,
}

impl CassandraStore {
    /// Performs the changes, and stops at the first failure.
    pub fn perform(
        &self,
        drafts: &[Option<Draft>],
        permit: Permit,
        control: &Control,
    ) -> Result<ChangeReport<DocumentChange>, Error> {
        let progress = Progress::default();
        let result = match drafts.iter().any(Option::is_some) {
            true => self.api.run(control, async |work| {
                for draft in drafts {
                    if let Some(draft) = draft {
                        send(work, draft, permit, &progress).await?;
                    }
                    progress.applied.update(|applied| applied + 1);
                }
                Ok(())
            }),
            false => {
                progress.applied.set(drafts.len());
                Ok(())
            }
        };
        let failure = result.err().map(|error| match error {
            // Cassandra cannot stop a statement, so its result is unknown.
            Error::Canceled if progress.is_waiting.get() => Error::Incomplete(CANCELED.to_owned()),
            Error::Closed if progress.is_waiting.get() => Error::Incomplete(CLOSED.to_owned()),
            error => error,
        });
        let undo = progress.undo.into_inner();
        match failure {
            Some(error) if undo.is_empty() => Err(error),
            failure => Ok(ChangeReport {
                applied: progress.applied.get(),
                refused: failure.is_some().then(|| progress.applied.get()),
                failure,
                // A list with a gap could create a state that did not exist.
                undo: undo
                    .into_iter()
                    .rev()
                    .collect::<Option<_>>()
                    .unwrap_or_default(),
            }),
        }
    }
}

/// Sends the statements of a change.
async fn send(
    work: &Work<'_>,
    draft: &Draft,
    permit: Permit,
    progress: &Progress,
) -> Result<(), Error> {
    for (index, step) in draft.steps.iter().enumerate() {
        progress.is_waiting.set(true);
        let result = work.write(&Write::new(&step.text, permit)).await;
        progress.is_waiting.set(false);
        let result = result.and_then(|answer| check(&answer, draft));
        if let Err(error) = result {
            return Err(match index {
                0 => error,
                _ => half(draft, step, &error),
            });
        }
        let mut undo = progress.undo.borrow_mut();
        // The reversal of the last statement also reverses the other ones.
        if index > 0 {
            undo.pop();
        }
        undo.push(step.undo.clone());
    }
    Ok(())
}

/// Returns an error if the server did not perform a statement because of its condition.
fn check(answer: &Answer, draft: &Draft) -> Result<(), Error> {
    let rows = answer.values()?;
    // The name of the first column is `[applied]`.
    if rows.first().and_then(|row| row.first()) != Some(&Data::Bool(false)) {
        return Ok(());
    }
    Err(match draft.is_insert {
        true => Error::NotPossible(format!(
            "The table already contains {}. Select another primary key.",
            draft.subject
        )),
        false => Error::Conflict(draft.subject.clone()),
    })
}

/// Explains a change that the server performed only in part.
fn half(draft: &Draft, step: &Step, error: &Error) -> Error {
    Error::Incomplete(format!(
        "Yorozu changed {}, but not its static columns with the statement {}. {error}",
        draft.subject, step.text
    ))
}
