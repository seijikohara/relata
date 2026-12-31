//! The requests of the sheet to the server.

use std::collections::HashSet;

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
    /// The position of the change.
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
        failure: Some(error),
        undo: Vec::new(),
    });
    let conflicts = match report.failure {
        Some(Error::Conflict(_)) => {
            // Only a server without a transaction tells which change failed.
            let end = if is_atomic {
                EXAMINED_CHANGES
            } else {
                report.applied + 1
            };
            find_conflicts(request, report.applied, end, control)
        }
        _ => Vec::new(),
    };
    Outcome { report, conflicts }
}

/// Reads the present content for some changes. The positions start after the changes that
/// the server performed.
fn find_conflicts<S: Subject>(
    request: &Request<S>,
    start: usize,
    end: usize,
    control: &Control,
) -> Vec<Conflict> {
    let (store, subject) = (&*request.store, &request.subject);
    let mut examined = HashSet::new();
    let mut conflicts = Vec::new();
    let changes = request.changes.iter().take(end).skip(start);
    for (position, change) in changes.enumerate() {
        // The second change of the same content expects the result of the first one, which
        // the server does not have.
        let targets = subject.targets(change);
        let is_first = !targets.iter().any(|target| examined.contains(target));
        examined.extend(targets);
        if !is_first {
            continue;
        }
        let current = match subject.current(store, change, control) {
            Ok(None) => continue,
            Ok(Some(Current::Values(values))) if values.is_empty() => continue,
            Ok(Some(current)) => Ok(current),
            Err(error) => Err(error.to_string().into()),
        };
        conflicts.push(Conflict { position, current });
    }
    conflicts
}
