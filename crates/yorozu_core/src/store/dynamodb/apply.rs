//! Sends the changes in as few requests as possible.

use super::{
    ChangeReport, DocumentChange, DynamoStore, Permit, Place,
    changes::{self, Draft, batches, drafts, undo},
    compare::Deletion,
    failure::Rejection,
    request::Write,
};
use crate::{Access, Control, Error, ServerError};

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
        self.api.run(control, Access::Write, async |work| {
            let (table, _) = work.describe(place.name()).await?;
            let keys = table.key_names();
            let drafts = drafts(place, &keys, changes)?;
            let batches = batches(&drafts);
            let mut failure = None;
            let mut sent = 0;
            for batch in &batches {
                let deletions: Vec<Deletion> = batch
                    .iter()
                    .filter_map(|&position| match &changes[position] {
                        DocumentChange::Delete(seen) => Some(Deletion {
                            position,
                            draft: drafts[position].as_ref()?,
                            seen,
                        }),
                        _ => None,
                    })
                    .collect();
                let batch: Vec<&Draft> = batch
                    .iter()
                    .filter_map(|&index| drafts[index].as_ref())
                    .collect();
                let requests: Vec<_> = batch.iter().map(|draft| &draft.request).collect();
                let result = match work.find_extended(place.name(), &keys, &deletions).await {
                    Ok(None) => match Write::transaction(&requests, permit) {
                        Ok(request) => work.write(&request).await,
                        Err(error) => Err(error),
                    },
                    Ok(Some(deletion)) => Err(Error::Conflict(deletion.draft.subject.clone())),
                    Err(error) => Err(error),
                };
                match result {
                    Ok(Ok(_)) => sent += 1,
                    Ok(Err(rejection)) => failure = Some(explain(rejection, &batch)),
                    Err(error) => failure = Some(error),
                }
                if failure.is_some() {
                    break;
                }
            }
            if sent == 0
                && let Some(error) = failure
            {
                return Err(error);
            }
            // The changes before the first one of the next request are complete.
            let next = batches.get(sent).and_then(|batch| batch.first());
            let applied = next.copied().unwrap_or(changes.len());
            Ok(ChangeReport {
                applied,
                failure,
                refused: None,
                undo: undo(&drafts[..applied], &changes[..applied], &keys),
            })
        })
    }
}

/// Explains why a request failed. The reasons of the server have the order of the changes.
fn explain(rejection: Rejection, batch: &[&Draft]) -> Error {
    let reasons = || rejection.reasons.iter().zip(batch);
    if let Some((_, draft)) = reasons().find(|(reason, _)| reason.is_conflict()) {
        return match draft.is_insert() {
            true => Error::NotPossible(format!(
                "The table already contains {}. Yorozu did not change it. Use another key.",
                draft.subject
            )),
            false => Error::Conflict(draft.subject.clone()),
        };
    }
    if let Some((reason, draft)) = reasons().find(|(reason, _)| reason.is_cause()) {
        let message = match reason.message.as_str() {
            "" => "The server did not accept the change.",
            message => message,
        };
        return Error::Server(ServerError {
            code: reason.code.clone(),
            message: message.to_owned(),
            detail: Some(format!("The reason belongs to {}.", draft.subject)),
            ..ServerError::default()
        });
    }
    rejection.explain(Access::Write)
}
