//! The requests of the sheet to the server.

use std::{collections::HashSet, ops::Range};

use gpui_kit::SharedString;
use yorozu_core::{ChangeReport, Control, Error};

use super::{Current, Request, Subject};

/// The number of changes whose present content the sheet reads after a conflict.
const EXAMINED_CHANGES: usize = 50;

/// The result of an attempt to send the changes.
pub struct Outcome<C> {
    pub report: ChangeReport<C>,
    pub conflicts: Vec<Conflict>,
}

/// A change of content that another user changed too.
pub struct Conflict {
    /// The position of the change among all changes of the attempt.
    pub position: usize,
    /// The present content, or why Yorozu could not read it.
    pub current: Result<Current, SharedString>,
}

/// Sends the changes, and reads the present content after a conflict.
pub fn send<S: Subject>(
    request: &Request<S>,
    is_atomic: bool,
    control: &Control,
) -> Outcome<S::Change> {
    let (store, subject) = (&*request.store, &request.subject);
    let result = store
        .permit()
        .and_then(|permit| subject.apply(store, &request.changes, permit, control));
    let report = result.unwrap_or_else(|error| ChangeReport {
        applied: 0,
        // A server without a transaction stops at the first change.
        refused: (!is_atomic && is_refusal(&error)).then_some(0),
        failure: Some(error),
        undo: Vec::new(),
    });
    let conflicts = match report.failure {
        Some(Error::Conflict(_)) => {
            let positions = match report.refused {
                // Without a transaction, the server stops at the refused change. A transaction
                // has one cause, but the other changes can have a conflict too.
                Some(position) if !is_atomic || position >= EXAMINED_CHANGES => {
                    position..position + 1
                }
                _ => report.applied..report.applied + EXAMINED_CHANGES,
            };
            find_conflicts(request, positions, report.refused, control)
        }
        _ => Vec::new(),
    };
    Outcome { report, conflicts }
}

/// Returns whether an error can have its cause in a change. The other errors occur before the
/// server receives a change, or do not tell whether the server performed it.
pub fn is_refusal(error: &Error) -> bool {
    matches!(
        error,
        Error::Conflict(_) | Error::NotPossible(_) | Error::Server(_)
    )
}

/// Reads the present content for the changes at some positions. `refused` is the position of the
/// change that the server refused, if the server names it.
fn find_conflicts<S: Subject>(
    request: &Request<S>,
    positions: Range<usize>,
    refused: Option<usize>,
    control: &Control,
) -> Vec<Conflict> {
    let is_refused = |position| refused == Some(position);
    let conflicts = compare(request, positions.clone(), is_refused, control);
    if refused.is_some() || !conflicts.is_empty() {
        return conflicts;
    }
    // The parts that the changes replace are as before, so the reason is a part that one of the
    // changes keeps.
    compare(request, positions, |_| true, control)
}

/// Compares the present content with the content that the user saw. `is_refused` tells whether
/// the server can have refused the change at a position because of a part that the change keeps.
fn compare<S: Subject>(
    request: &Request<S>,
    positions: Range<usize>,
    is_refused: impl Fn(usize) -> bool,
    control: &Control,
) -> Vec<Conflict> {
    let (store, subject) = (&*request.store, &request.subject);
    let mut examined = HashSet::new();
    let mut conflicts = Vec::new();
    let changes = request.changes.iter().enumerate();
    for (position, change) in changes.take(positions.end).skip(positions.start) {
        // The second change of the same content expects the result of the first one, which
        // the server does not have.
        let targets = subject.targets(change);
        let is_first = !targets.iter().any(|target| examined.contains(target));
        examined.extend(targets);
        if !is_first {
            continue;
        }
        let current = match subject.current(store, change, is_refused(position), control) {
            Ok(None) => continue,
            Ok(Some(Current::Values(values))) if values.is_empty() => continue,
            Ok(Some(current)) => Ok(current),
            Err(error) => Err(error.to_string().into()),
        };
        conflicts.push(Conflict { position, current });
    }
    conflicts
}
