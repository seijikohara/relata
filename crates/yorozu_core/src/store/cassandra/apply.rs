//! Sends the changes one after the other.

use std::cell::{Cell, RefCell};

use super::{
    CassandraStore, ChangeReport, DocumentChange, Permit,
    changes::Draft,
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
    /// The reversal of each change that the server performed.
    undo: RefCell<Vec<DocumentChange>>,
    /// The position of the last statement in its change.
    step: Cell<usize>,
    /// Whether the server can have received the last statement.
    is_sent: Cell<bool>,
    /// Why the last statement failed.
    failure: RefCell<Option<Error>>,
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
        progress.report(result, drafts)
    }
}

impl Progress {
    /// Describes the end of the work.
    fn report(
        self,
        result: Result<(), Error>,
        drafts: &[Option<Draft>],
    ) -> Result<ChangeReport<DocumentChange>, Error> {
        let applied = self.applied.get();
        // The user can cancel the read after a failure. The failure is then more important.
        let error = self.failure.take().or(result.err());
        let failure = error.map(|error| match drafts.get(applied) {
            Some(Some(draft)) => self.explain(draft, error),
            _ => error,
        });
        let undo = self.undo.into_inner();
        match failure {
            Some(error) if applied == 0 && undo.is_empty() => Err(error),
            failure => Ok(ChangeReport {
                applied,
                // Without a request, the connection is the cause and not the change.
                refused: (failure.is_some() && self.is_sent.get()).then_some(applied),
                failure,
                undo: undo.into_iter().rev().collect(),
            }),
        }
    }

    /// Explains the failure of a change.
    fn explain(&self, draft: &Draft, error: Error) -> Error {
        let unknown = match &error {
            Error::Incomplete(reason) => Some(reason.as_str()),
            // Cassandra cannot stop a statement.
            Error::Canceled if self.is_sent.get() => Some(CANCELED),
            Error::Closed if self.is_sent.get() => Some(CLOSED),
            _ => None,
        };
        let (subject, step) = (&draft.subject, self.step.get());
        match (step, unknown) {
            (0, None) => error,
            // The server performs one statement completely or not at all.
            (0, Some(reason)) => Error::Unclear(match draft.steps.get(1) {
                Some(next) => format!(
                    "{reason} Yorozu did not send the statement for the static columns: {}.",
                    next.text
                ),
                None => reason.to_owned(),
            }),
            (_, None) => Error::Incomplete(format!(
                "Yorozu changed {subject}, but not its static columns with the statement {}. \
                 {error}",
                draft.steps[step].text
            )),
            (_, Some(reason)) => Error::Incomplete(format!(
                "Yorozu changed {subject}. The result of the statement for its static columns is \
                 unknown: {}. {reason}",
                draft.steps[step].text
            )),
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
        progress.step.set(index);
        let write = Write::new(&step.text, permit);
        let result = work.write(&write, &progress.is_sent).await;
        if let Err(error) = result.and_then(|answer| check(&answer, draft)) {
            progress.failure.replace(Some(error.clone()));
            if matches!(error, Error::Incomplete(_)) {
                work.settle(&step.row).await;
            }
            return Err(error);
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
    // The server performed the statement or refused it, but Yorozu cannot tell which.
    let rows = answer.values();
    let rows = rows.map_err(|error| Error::Incomplete(error.to_string()))?;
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

#[cfg(test)]
mod tests;
