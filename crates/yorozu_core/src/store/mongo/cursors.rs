//! The open cursors of the lists of documents.

use std::{
    collections::VecDeque,
    fmt,
    sync::{
        Mutex,
        atomic::{AtomicU64, Ordering},
    },
};

use mongodb::bson::RawDocumentBuf;

use super::channel::{Channel, Cursor};
use crate::{
    connection::lock,
    store::{DocumentQuery, Mark, Place},
};

/// The number of open cursors. Each one uses memory of the server and a session.
const MAX_OPEN: usize = 8;

/// A cursor that continues after the last page.
pub(super) struct Open {
    pub channel: Channel,
    pub cursor: Cursor,
    /// The documents that the server sent, but that no page contains yet.
    pub rest: VecDeque<RawDocumentBuf>,
}

/// The query of a cursor, and the number of documents that the pages contain.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Position {
    pub place: Place,
    pub query: DocumentQuery,
    pub documents: u64,
}

/// The cursors, the oldest one first.
#[derive(Default)]
pub(super) struct Cursors {
    open: Mutex<VecDeque<(u64, Position, Open)>>,
    last: AtomicU64,
}

impl fmt::Debug for Cursors {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.debug_struct("Cursors").finish_non_exhaustive()
    }
}

impl Cursors {
    /// Keeps a cursor, and returns the mark for the next page. Closes the oldest cursor if
    /// there are too many.
    pub fn keep(&self, position: Position, cursor: Open) -> Mark {
        let number = self.last.fetch_add(1, Ordering::Relaxed);
        let mark = Mark(format!("{number}:{}", position.documents));
        let mut open = lock(&self.open);
        open.push_back((number, position, cursor));
        let oldest = (open.len() > MAX_OPEN).then(|| open.pop_front());
        drop(open);
        // The end of a cursor sends a request in the background.
        drop(oldest);
        mark
    }

    /// Returns the cursor of a mark, if the cursor still continues at the position.
    pub fn take(&self, mark: &Mark, position: &Position) -> Option<Open> {
        let (number, _) = read(mark)?;
        let mut open = lock(&self.open);
        let index = open
            .iter()
            .position(|(other, at, _)| *other == number && at == position)?;
        open.remove(index).map(|(_, _, cursor)| cursor)
    }

    /// Closes all cursors.
    pub fn clear(&self) {
        let open = std::mem::take(&mut *lock(&self.open));
        drop(open);
    }
}

/// Returns the number of the cursor, and the number of documents before the next page.
pub(super) fn read(mark: &Mark) -> Option<(u64, u64)> {
    let (number, documents) = mark.0.split_once(':')?;
    Some((number.parse().ok()?, documents.parse().ok()?))
}
