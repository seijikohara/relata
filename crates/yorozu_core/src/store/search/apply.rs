//! Sends the changes one after the other.

use std::collections::BTreeMap;

use super::{
    ChangeReport, DocumentChange, Permit, Place, SearchStore,
    changes::{Draft, drafts, undo},
    failure, json,
    mapping::missing_content,
    request::{Read, Write},
    work::Work,
};
use crate::{Access, Control, Data, Error};

impl SearchStore {
    /// Performs the changes, and stops at the first failure.
    pub fn perform(
        &self,
        place: &Place,
        changes: &[DocumentChange],
        permit: Permit,
        control: &Control,
    ) -> Result<ChangeReport<DocumentChange>, Error> {
        let drafts = drafts(place, changes)?;
        if drafts.iter().all(Option::is_none) {
            return Ok(ChangeReport {
                applied: changes.len(),
                failure: None,
                undo: Vec::new(),
            });
        }
        self.api.run(control, Access::Write, async |work| {
            let is_restorable = check_content(work, changes, &drafts).await?;
            let mut undos = Vec::new();
            let mut indexes = Vec::new();
            let mut applied = 0;
            let mut failure = None;
            for (change, draft) in changes.iter().zip(&drafts) {
                if let Some(draft) = draft {
                    let answer = match send(work, draft, change, permit).await {
                        Ok(answer) => answer,
                        Err(error) => {
                            failure = Some(error);
                            break;
                        }
                    };
                    let index = json::text_at(&answer, &["_index"]).unwrap_or(&draft.target);
                    if !indexes.iter().any(|known| known == index) {
                        indexes.push(index.to_owned());
                    }
                    undos.push(undo(place, change, Some(&answer)));
                }
                applied += 1;
            }
            if applied == 0
                && let Some(error) = failure
            {
                return Err(error);
            }
            for index in &indexes {
                // A search finds the changes at the latest after the interval of the index.
                if let Err(error) = work.write(&Write::refresh(index, permit)).await {
                    log::debug!("The next search can miss the changes of {index}: {error}");
                }
            }
            // A list with a gap could create a state that did not exist.
            let undo = undos.into_iter().rev().collect::<Option<Vec<_>>>();
            Ok(ChangeReport {
                applied,
                failure,
                undo: undo.filter(|_| is_restorable).unwrap_or_default(),
            })
        })
    }
}

/// Reads whether the indexes store the complete documents. Returns whether the previous
/// content of the changes is known.
///
/// The server creates a missing index for a new document, so the check also protects an index
/// that another user deleted.
async fn check_content(
    work: &Work<'_>,
    changes: &[DocumentChange],
    drafts: &[Option<Draft>],
) -> Result<bool, Error> {
    let can_miss_vectors = work.release()?.can_miss_vectors();
    let mut problems: BTreeMap<&str, Option<&str>> = BTreeMap::new();
    let mut is_restorable = true;
    for (change, draft) in changes.iter().zip(drafts) {
        let Some(draft) = draft else {
            continue;
        };
        if !problems.contains_key(draft.target.as_str()) {
            let answer = work.read(&Read::index(&draft.target)).await?;
            let indexes = json::fields_at(&answer, &[]).iter();
            let mut found =
                indexes.filter_map(|(_, index)| missing_content(index, can_miss_vectors));
            problems.insert(&draft.target, found.next());
        }
        let problem = problems.get(draft.target.as_str()).copied().flatten();
        match (change, problem) {
            (DocumentChange::Replace { .. }, Some(problem)) => {
                return Err(Error::NotPossible(format!(
                    "{problem} A change of a document would delete the other fields. Send the \
                     request in a console instead."
                )));
            }
            (DocumentChange::Delete(_), Some(_)) => is_restorable = false,
            _ => {}
        }
    }
    Ok(is_restorable)
}

async fn send(
    work: &Work<'_>,
    draft: &Draft,
    change: &DocumentChange,
    permit: Permit,
) -> Result<Data, Error> {
    let request = Write::new(draft.message.clone(), permit);
    work.write(&request)
        .await
        .map_err(|error| match (change, failure::is_conflict(&error)) {
            (_, false) => error,
            (DocumentChange::Insert(_), true) => Error::NotPossible(format!(
                "The index already contains {}. Select another _id.",
                draft.subject
            )),
            (_, true) => Error::Conflict(draft.subject.clone()),
        })
}
