//! Sends the changes in as few requests as possible.

use std::cell::Cell;

use super::{
    ChangeReport, DocumentChange, DynamoStore, Permit, Place,
    changes::{self, Draft, batches, drafts, undo},
    compare::Deletion,
    failure::Rejection,
    request::Write,
    work::Work,
};
use crate::{Access, Control, Error, ServerError};

/// What the server performed. The value stays after a cancellation of the work.
#[derive(Debug, Default)]
struct Progress {
    /// The number of complete requests.
    sent: Cell<usize>,
    /// Whether the server can have a request without an answer.
    is_waiting: Cell<bool>,
    /// The position of the change that caused the failure.
    refused: Cell<Option<usize>>,
}

/// A change with its position among all changes.
#[derive(Clone, Copy, Debug)]
struct Part<'a> {
    position: usize,
    draft: &'a Draft,
    change: &'a DocumentChange,
}

impl DynamoStore {
    /// Performs the changes, and stops at the first request that fails.
    pub fn perform(
        &self,
        place: &Place,
        changes: &[DocumentChange],
        permit: Permit,
        control: &Control,
    ) -> Result<ChangeReport<DocumentChange>, Error> {
        changes::check_place(place)?;
        let name = place.name();
        let prepare = || {
            let table = self.api.run(control, Access::Read, async |work| {
                work.describe(name).await
            });
            let (table, _) = table.map_err(|error| self.api.unsent(error))?;
            let keys = table.key_names();
            Ok((drafts(place, &keys, changes)?, keys))
        };
        let (drafts, keys) = match prepare() {
            Ok(prepared) => prepared,
            // An error of several requests would belong to the first change.
            Err(error) => {
                return Ok(ChangeReport {
                    applied: 0,
                    failure: Some(error),
                    refused: None,
                    undo: Vec::new(),
                });
            }
        };
        let batches = batches(&drafts);
        let progress = Progress::default();
        let result = self.api.run(control, Access::Write, async |work| {
            for batch in &batches {
                let parts = batch.iter().filter_map(|&position| {
                    Some(Part {
                        position,
                        draft: drafts[position].as_ref()?,
                        change: &changes[position],
                    })
                });
                let parts: Vec<Part> = parts.collect();
                send(work, name, &keys, &parts, permit, &progress).await?;
                progress.sent.update(|sent| sent + 1);
            }
            Ok(())
        });
        let failure = result.err().map(|error| match error {
            // The server performs all changes of a request or none.
            Error::Incomplete(reason) if progress.is_waiting.get() => Error::Unclear(reason),
            // The comparison before a deletion had no answer.
            Error::Incomplete(_) if control.is_canceled() => Error::Canceled,
            Error::Incomplete(_) => Error::Closed,
            error => error,
        });
        let (sent, refused) = (progress.sent.get(), progress.refused.get());
        let applied = match batches.get(sent) {
            None => changes.len(),
            Some(_) if sent == 0 => 0,
            // The changes before the first one of the next request are complete.
            Some(next) => next.first().copied().unwrap_or_default(),
        };
        // An error of several requests would belong to the first change.
        if let Some(error) = &failure
            && batches.len() == 1
            && refused.is_none()
        {
            return Err(error.clone());
        }
        Ok(ChangeReport {
            applied,
            failure,
            refused,
            undo: undo(&drafts[..applied], &changes[..applied], &keys),
        })
    }
}

/// Sends the changes of one request.
async fn send(
    work: &Work<'_>,
    table: &str,
    keys: &[String],
    parts: &[Part<'_>],
    permit: Permit,
    progress: &Progress,
) -> Result<(), Error> {
    let deletions = parts.iter().filter_map(|part| match part.change {
        DocumentChange::Delete(seen) => Some(Deletion {
            position: part.position,
            draft: part.draft,
            seen,
        }),
        _ => None,
    });
    let deletions: Vec<Deletion> = deletions.collect();
    let extended = work.find_extended(table, keys, &deletions).await;
    if let Some(deletion) = extended.map_err(|error| work.api.unsent(error))? {
        progress.refused.set(Some(deletion.position));
        return Err(Error::Conflict(deletion.draft.subject.clone()));
    }
    let requests: Vec<_> = parts.iter().map(|part| &part.draft.request).collect();
    let request = Write::transaction(&requests, permit)?;
    progress.is_waiting.set(true);
    let result = work.write(&request).await;
    // An unreadable answer also tells nothing about the changes.
    let is_unclear = matches!(result, Err(Error::Incomplete(_)));
    progress.is_waiting.set(is_unclear);
    result?.map(|_| ()).map_err(|rejection| {
        let (error, position) = explain(rejection, parts);
        progress.refused.set(position);
        error
    })
}

/// Explains why a request failed, and returns the position of the change that caused it. The
/// reasons of the server have the order of the changes.
fn explain(rejection: Rejection, parts: &[Part<'_>]) -> (Error, Option<usize>) {
    let reasons = || rejection.reasons.iter().zip(parts);
    if let Some((_, part)) = reasons().find(|(reason, _)| reason.is_conflict()) {
        let subject = &part.draft.subject;
        let error = match part.draft.is_insert() {
            true => Error::NotPossible(format!(
                "The table already contains {subject}. Yorozu did not change it. Use another key."
            )),
            false => Error::Conflict(subject.clone()),
        };
        return (error, Some(part.position));
    }
    if let Some((reason, part)) = reasons().find(|(reason, _)| reason.is_cause()) {
        let message = match reason.message.as_str() {
            "" => "The server did not accept the change.",
            message => message,
        };
        let error = Error::Server(ServerError {
            code: reason.code.clone(),
            message: message.to_owned(),
            detail: Some(format!("The reason belongs to {}.", part.draft.subject)),
            ..ServerError::default()
        });
        return (error, Some(part.position));
    }
    (rejection.explain(Access::Write), None)
}
