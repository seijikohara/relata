//! Sends the changes one after the other.

use std::{collections::BTreeMap, time::Duration};

use super::{
    ChangeReport, Document, DocumentChange, Permit, Place, PlaceKind, SearchStore,
    changes::{self, Draft, drafts, look, undo},
    failure, json,
    mapping::missing_content,
    request::{Read, Write},
    work::Work,
};
use crate::{Access, Control, Data, Error};

/// The time that the refresh of the indexes has after the user cancels the changes.
const REFRESH_TIMEOUT: Duration = Duration::from_secs(5);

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
                refused: None,
                undo: Vec::new(),
            });
        }
        // The indexes with a change. The list stays after a cancellation of the work.
        let mut indexes = Vec::new();
        let result = self.api.run(control, Access::Write, async |work| {
            let targets = check_content(work, place, changes, &drafts).await?;
            let mut undos = Vec::new();
            let mut applied = 0;
            let mut failure = None;
            for (change, draft) in changes.iter().zip(&drafts) {
                if let Some(draft) = draft {
                    let answer = match send(work, place, draft, change, permit).await {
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
                    let routing = targets.routing(&draft.target, index);
                    let mut undo = undo(place, change, Some(&answer), routing);
                    if let Some(undo) = &mut undo {
                        complete(work, place, undo).await;
                    }
                    undos.push(undo);
                }
                applied += 1;
            }
            if applied == 0
                && let Some(error) = failure
            {
                return Err(error);
            }
            // A list with a gap could create a state that did not exist.
            let undo = undos.into_iter().rev().collect::<Option<Vec<_>>>();
            Ok(ChangeReport {
                applied,
                refused: failure.is_some().then_some(applied),
                failure,
                undo: undo.filter(|_| targets.is_restorable).unwrap_or_default(),
            })
        });
        self.refresh(&indexes, permit, control);
        result
    }

    /// Makes the changes of the indexes visible for a search, also after a cancellation. The
    /// window reads the documents again and has to find the changes.
    fn refresh(&self, indexes: &[String], permit: Permit, control: &Control) {
        if indexes.is_empty() {
            return;
        }
        self.api.conclude(control, REFRESH_TIMEOUT, async |work| {
            for index in indexes {
                // A search finds the changes at the latest after the interval of the index.
                if let Err(error) = work.write(&Write::refresh(index, permit)).await {
                    log::debug!("The next search can miss the changes of {index}: {error}");
                }
            }
        });
    }
}

/// The names that receive the changes.
#[derive(Debug)]
struct Targets {
    /// Whether the app can restore the state before the changes.
    is_restorable: bool,
    /// The descriptions of the indexes of each name.
    indexes: BTreeMap<String, Data>,
}

impl Targets {
    /// Returns the value that an alias adds to the new documents of an index.
    fn routing(&self, alias: &str, index: &str) -> Option<&str> {
        let index = self.indexes.get(alias)?.get(index)?;
        json::text_at(index, &["aliases", alias, "index_routing"])
    }
}

/// Reads whether the indexes store the complete documents, and whether they accept a deleted
/// document again.
///
/// The server creates a missing index for a new document, so the check also protects an index
/// that another user deleted.
async fn check_content(
    work: &Work<'_>,
    place: &Place,
    changes: &[DocumentChange],
    drafts: &[Option<Draft>],
) -> Result<Targets, Error> {
    let can_miss_vectors = work.release()?.can_miss_vectors();
    let mut targets = Targets {
        is_restorable: true,
        indexes: BTreeMap::new(),
    };
    for (change, draft) in changes.iter().zip(drafts) {
        let Some(draft) = draft else {
            continue;
        };
        if !targets.indexes.contains_key(&draft.target) {
            let answer = work.read(&Read::index(&draft.target)).await?;
            targets.indexes.insert(draft.target.clone(), answer);
        }
        let indexes = json::fields_at(&targets.indexes[&draft.target], &[]);
        // The server refuses a new document in an index of a data stream.
        let is_part = indexes
            .iter()
            .any(|(_, index)| index.get("data_stream").is_some());
        let mut problems = indexes
            .iter()
            .filter_map(|(_, index)| missing_content(index, can_miss_vectors));
        let problem = problems.next();
        match (change, problem) {
            (DocumentChange::Replace { .. }, Some(problem)) => {
                return Err(Error::NotPossible(format!(
                    "{problem} A change of a document would delete the other fields. Send the \
                     request in a console instead."
                )));
            }
            (DocumentChange::Delete(_), Some(_)) => targets.is_restorable = false,
            (DocumentChange::Delete(_), None) if is_part && place.kind != PlaceKind::DataStream => {
                targets.is_restorable = false;
            }
            _ => {}
        }
    }
    let deletions = changes.iter().zip(drafts);
    let deletions = deletions.filter(|(change, _)| matches!(change, DocumentChange::Delete(_)));
    let sources: Vec<&str> = deletions
        .filter_map(|(_, draft)| Some(draft.as_ref()?.target.as_str()))
        .collect();
    if targets.is_restorable && place.kind == PlaceKind::DataStream && !sources.is_empty() {
        // The server stores a new document only in the newest index of a data stream.
        let newest = newest_index(work, place.name()).await?;
        let mut sources = sources.into_iter();
        targets.is_restorable = sources.all(|index| Some(index) == newest.as_deref());
    }
    Ok(targets)
}

/// Returns the index that receives the new documents of a data stream. Returns `None` if the
/// answer of the server contains no index, or if the next new document creates another index.
async fn newest_index(work: &Work<'_>, stream: &str) -> Result<Option<String>, Error> {
    let answer = match work.read(&Read::data_stream(stream)).await {
        Err(Error::Server(error)) => {
            log::debug!("The newest index of {stream} is unknown: {error}");
            return Ok(None);
        }
        answer => answer?,
    };
    let stream = json::list_at(&answer, &["data_streams"]).first();
    let stream = stream.filter(|stream| !json::is(stream.get("rollover_on_write"), true));
    let indexes = stream.map(|stream| json::list_at(stream, &["indices"]));
    let newest = indexes.and_then(<[Data]>::last);
    let newest = newest.and_then(|index| json::text_at(index, &["index_name"]));
    Ok(newest.map(str::to_owned))
}

/// Reads the current state of a document.
async fn find(
    work: &Work<'_>,
    place: &Place,
    document: &Document,
) -> Result<Option<Document>, Error> {
    let has_vectors = work.release()?.needs_parameter_for_vectors();
    let found = work.find(&look(place, document, has_vectors)?).await?;
    Ok(found.map(|mut found| changes::document(place, &mut found)))
}

/// Replaces the content that a reversal expects with the stored one. The server can change a
/// new content, for example with an ingest pipeline.
async fn complete(work: &Work<'_>, place: &Place, undo: &mut DocumentChange) {
    let (DocumentChange::Replace {
        before: expected, ..
    }
    | DocumentChange::Delete(expected)) = undo
    else {
        return;
    };
    match find(work, place, expected).await {
        Ok(Some(found)) if found.version == expected.version => *expected = found,
        // Another user changed the document. The reversal then ends with a conflict.
        Ok(_) => {}
        Err(error) => log::debug!("The stored content of a change is unknown: {error}"),
    }
}

/// Sends a change of the document that the user saw.
///
/// The conditions of the server compare only two numbers. A new index with the same name can
/// contain another document with the same numbers, so the content also decides.
async fn send(
    work: &Work<'_>,
    place: &Place,
    draft: &Draft,
    change: &DocumentChange,
    permit: Permit,
) -> Result<Data, Error> {
    if let DocumentChange::Replace { before, .. } | DocumentChange::Delete(before) = change {
        let found = find(work, place, before).await?;
        if found.is_none_or(|found| found.value != before.value) {
            return Err(Error::Conflict(draft.subject.clone()));
        }
    }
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
