//! The changes that the database does not have yet.

use std::{collections::HashMap, sync::Arc};

use yorozu_core::{Data, Document, DocumentChange};

use super::{
    columns::{ID, Words},
    title,
    unclear::Finding,
};
use crate::format;

/// Identifies a row of the table. The identifier stays after the table reads the documents
/// again.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum Key {
    /// The text of the identifier that the database has.
    Stored(String),
    /// The position in the result of the server, for a document without an identifier. The user
    /// can select the document, but not change it, because the next result can have another
    /// document at the position.
    Position(usize),
    /// The number of a new document.
    New(u64),
}

impl Key {
    pub fn of(document: &Document) -> Self {
        Self::Stored(document.id.to_text())
    }
}

/// A change of one document. The copies of a list share the documents.
#[derive(Clone, Debug)]
pub enum Change {
    Added {
        number: u64,
        value: Arc<Data>,
    },
    Updated {
        before: Arc<Document>,
        after: Arc<Data>,
    },
    Deleted {
        before: Arc<Document>,
    },
}

impl Change {
    pub fn key(&self) -> Key {
        match self {
            Self::Added { number, .. } => Key::New(*number),
            Self::Updated { before, .. } | Self::Deleted { before } => Key::of(before),
        }
    }

    /// Returns the change for the server.
    pub fn to_request(&self) -> DocumentChange {
        match self {
            Self::Added { value, .. } => DocumentChange::Insert((**value).clone()),
            Self::Updated { before, after } => DocumentChange::Replace {
                before: (**before).clone(),
                after: (**after).clone(),
            },
            Self::Deleted { before } => DocumentChange::Delete((**before).clone()),
        }
    }
}

/// A list that "Undo" or "Redo" returns.
struct State {
    changes: Vec<Change>,
    is_unclear: bool,
}

/// The documents that the table had before the server got a new document with the same
/// identifier. The key is the number and the identifier of the new document.
type Earlier = HashMap<(u64, String), Vec<Arc<Document>>>;

/// The changes in the order of the user, with the earlier states for "Undo".
#[derive(Default)]
pub struct Pending {
    changes: Vec<Change>,
    positions: HashMap<Key, usize>,
    past: Vec<State>,
    future: Vec<State>,
    /// The number of the next new document.
    next: u64,
    /// Whether the server possibly has the changes, because it did not answer.
    is_unclear: bool,
    earlier: Earlier,
}

impl Pending {
    pub fn is_empty(&self) -> bool {
        self.changes.is_empty()
    }

    pub fn changes(&self) -> &[Change] {
        &self.changes
    }

    /// Returns the change of a row.
    pub fn get(&self, key: &Key) -> Option<&Change> {
        self.changes.get(*self.positions.get(key)?)
    }

    /// Remembers that the server possibly has the changes. The other states can contain some of
    /// them.
    pub fn doubt(&mut self) {
        self.is_unclear = true;
        for state in self.past.iter_mut().chain(&mut self.future) {
            state.is_unclear = true;
        }
    }

    /// Remembers the documents with the identifiers of the new ones, before the server gets the
    /// changes. After an attempt without a clear end, such a document can be the new one, so
    /// the function keeps the documents from before the first attempt.
    pub(super) fn remember_earlier(&mut self, find: impl Fn(&Data) -> Vec<Arc<Document>>) {
        for change in &self.changes {
            let (Some(name), Change::Added { value, .. }) = (name_of(change), change) else {
                continue;
            };
            if !self.is_unclear || !self.earlier.contains_key(&name) {
                self.earlier.insert(name, find(value));
            }
        }
    }

    /// Returns the documents that the table had before the server got a new one.
    pub(super) fn earlier(&self, change: &Change) -> &[Arc<Document>] {
        earlier_of(&self.earlier, change)
    }

    /// Returns whether the server possibly has the changes. An empty list has nothing to send.
    pub(super) fn is_unclear(&self) -> bool {
        self.is_unclear && !self.changes.is_empty()
    }

    /// Removes and returns the changes that the server has. "Undo" cannot use the earlier states
    /// after that. The list is clear again if the server has none of the remaining changes. The
    /// other states keep their doubt, because the function does not compare them. `find` also
    /// receives the documents of [`Self::earlier`].
    pub(super) fn resolve(
        &mut self,
        find: impl Fn(&Change, &[Arc<Document>]) -> Finding,
    ) -> Vec<Change> {
        let mut found = Vec::new();
        let mut is_unclear = false;
        for change in std::mem::take(&mut self.changes) {
            match find(&change, earlier_of(&self.earlier, &change)) {
                Finding::Present => {
                    found.push(change);
                    continue;
                }
                Finding::Absent => {}
                Finding::Unknown => is_unclear = true,
            }
            self.changes.push(change);
        }
        if !found.is_empty() {
            self.past.clear();
            self.future.clear();
            self.index();
        }
        self.is_unclear = is_unclear;
        found
    }

    /// Explains whether the database has the changes.
    pub fn explain(&self) -> &'static str {
        if self.is_unclear {
            "The database possibly has them already."
        } else {
            "The database does not have them yet."
        }
    }

    /// Returns a number for a new document.
    pub fn take_number(&mut self) -> u64 {
        self.next += 1;
        self.next
    }

    /// Adds changes, or replaces the changes of the same rows. The user undoes all of them
    /// with one step.
    pub fn put(&mut self, changes: impl IntoIterator<Item = Change>) {
        self.step(|list, positions| {
            for change in changes {
                let key = change.key();
                // A document with its earlier content has no change.
                let is_equal = matches!(
                    &change,
                    Change::Updated { before, after } if before.value == **after
                );
                match positions.get(&key) {
                    Some(position) => list[*position] = (!is_equal).then_some(change),
                    None if is_equal => {}
                    None => {
                        positions.insert(key, list.len());
                        list.push(Some(change));
                    }
                }
            }
        });
    }

    /// Removes the changes of rows.
    pub fn remove(&mut self, keys: &[Key]) {
        self.step(|list, positions| {
            for position in keys.iter().filter_map(|key| positions.get(key)) {
                list[*position] = None;
            }
        });
    }

    /// Removes all changes. "Undo" returns them.
    pub fn clear(&mut self) {
        self.step(|list, _| list.clear());
    }

    /// Changes the list, and remembers the earlier one.
    fn step(&mut self, edit: impl FnOnce(&mut Vec<Option<Change>>, &mut HashMap<Key, usize>)) {
        let mut list: Vec<Option<Change>> = self.changes.iter().cloned().map(Some).collect();
        edit(&mut list, &mut self.positions);
        let earlier = self.replace(State {
            changes: list.into_iter().flatten().collect(),
            // The server never received the first changes of a new list.
            is_unclear: self.is_unclear(),
        });
        self.past.push(earlier);
        self.future.clear();
    }

    /// Goes to a state, and returns the present one.
    fn replace(&mut self, state: State) -> State {
        let present = State {
            changes: std::mem::replace(&mut self.changes, state.changes),
            is_unclear: std::mem::replace(&mut self.is_unclear, state.is_unclear),
        };
        self.index();
        present
    }

    fn index(&mut self) {
        let changes = self.changes.iter().enumerate();
        self.positions = changes
            .map(|(position, change)| (change.key(), position))
            .collect();
    }

    /// Returns to the state before the last step. The function returns `false` without a step.
    pub fn undo(&mut self) -> bool {
        let Some(earlier) = self.past.pop() else {
            return false;
        };
        let present = self.replace(earlier);
        self.future.push(present);
        true
    }

    /// Performs a step again after [`Self::undo`].
    pub fn redo(&mut self) -> bool {
        let Some(later) = self.future.pop() else {
            return false;
        };
        let present = self.replace(later);
        self.past.push(present);
        true
    }

    /// Forgets the first changes, because the server has them. The earlier states have them
    /// too, so "Undo" cannot use the earlier states.
    pub fn forget(&mut self, count: usize) {
        self.is_unclear = false;
        self.changes.drain(..count.min(self.changes.len()));
        self.past.clear();
        self.future.clear();
        self.index();
    }

    /// Describes the changes, such as "3 changes in orders: 1 added, 2 deleted".
    pub fn describe(&self, place: &str) -> String {
        let count = |is_kind: fn(&Change) -> bool| {
            self.changes.iter().filter(|change| is_kind(change)).count()
        };
        let parts = [
            (
                count(|change| matches!(change, Change::Added { .. })),
                "added",
            ),
            (
                count(|change| matches!(change, Change::Updated { .. })),
                "updated",
            ),
            (
                count(|change| matches!(change, Change::Deleted { .. })),
                "deleted",
            ),
        ];
        let parts: Vec<String> = parts
            .into_iter()
            .filter(|(count, _)| *count > 0)
            .map(|(count, verb)| format!("{} {verb}", format::digits(count)))
            .collect();
        format!(
            "{} in {place}: {}",
            format::count(self.changes.len(), "change"),
            parts.join(", ")
        )
    }
}

/// Returns the number and the identifier of a new document.
fn name_of(change: &Change) -> Option<(u64, String)> {
    match change {
        Change::Added { number, value } => Some((*number, value.get(ID)?.to_text())),
        _ => None,
    }
}

fn earlier_of<'a>(earlier: &'a Earlier, change: &Change) -> &'a [Arc<Document>] {
    let documents = name_of(change).and_then(|name| earlier.get(&name));
    documents.map_or(&[], Vec::as_slice)
}

/// Returns the content of a copy without the identifier. The copy gets one of its own.
pub fn copy_of(value: &Data) -> Data {
    match value {
        Data::Object(fields) => {
            let fields = fields.iter().filter(|(name, _)| name != ID);
            Data::Object(fields.cloned().collect())
        }
        Data::Node(node) => {
            let mut node = node.clone();
            node.id.clear();
            Data::Node(node)
        }
        Data::Relationship(relationship) => {
            let mut relationship = relationship.clone();
            relationship.id.clear();
            Data::Relationship(relationship)
        }
        other => other.clone(),
    }
}

/// Returns the content with other fields. The other parts of a node or of a relationship stay.
///
/// # Errors
///
/// Returns a sentence if the content is not a list of fields.
pub fn with_fields(value: &Data, new: Data, words: Words) -> Result<Data, String> {
    let Data::Object(fields) = new else {
        return Err(format!(
            "{} needs fields between {{ and }}.",
            title(words.an)
        ));
    };
    Ok(match value {
        Data::Node(node) => {
            let mut node = node.clone();
            node.properties = fields;
            Data::Node(node)
        }
        Data::Relationship(relationship) => {
            let mut relationship = relationship.clone();
            relationship.properties = fields;
            Data::Relationship(relationship)
        }
        _ => Data::Object(fields),
    })
}

/// Returns the content with another value of a field. `None` removes the field.
pub fn with_value(value: &Data, name: &str, new: Option<Data>) -> Data {
    let mut value = value.clone();
    let fields = match &mut value {
        Data::Object(fields) => fields,
        Data::Node(node) => &mut node.properties,
        Data::Relationship(relationship) => &mut relationship.properties,
        _ => return value,
    };
    let position = fields.iter().position(|(field, _)| field == name);
    match (position, new) {
        (Some(position), Some(new)) => fields[position].1 = new,
        (Some(position), None) => {
            fields.remove(position);
        }
        (None, Some(new)) => fields.push((name.to_owned(), new)),
        (None, None) => {}
    }
    value
}

#[cfg(test)]
mod tests {
    use yorozu_core::{Node, PlaceKind, StoreKind};

    use super::*;

    fn document(id: i64) -> Arc<Document> {
        Arc::new(Document {
            id: Data::integer(id),
            value: Data::Object(vec![
                ("_id".to_owned(), Data::integer(id)),
                ("a".to_owned(), Data::integer(0)),
            ]),
            version: None,
        })
    }

    fn update(id: i64, number: i64) -> Change {
        let before = document(id);
        let after = with_value(&before.value, "a", Some(Data::integer(number)));
        Change::Updated {
            before,
            after: after.into(),
        }
    }

    #[test]
    fn the_changes_go_back_and_return() {
        let mut pending = Pending::default();
        pending.put([update(1, 5), update(2, 6)]);
        pending.put([Change::Deleted {
            before: document(1),
        }]);
        assert_eq!(
            pending.describe("orders"),
            "2 changes in orders: 1 updated, 1 deleted"
        );
        assert!(pending.undo());
        assert_eq!(pending.describe("orders"), "2 changes in orders: 2 updated");
        assert!(pending.undo());
        assert!(pending.is_empty());
        assert!(!pending.undo());
        assert!(pending.redo() && pending.redo());
        assert!(!pending.redo());
        let key = Key::of(&document(1));
        assert!(matches!(pending.get(&key), Some(Change::Deleted { .. })));
        pending.clear();
        assert!(pending.undo());
        assert_eq!(pending.changes().len(), 2);
    }

    #[test]
    fn the_earlier_content_is_not_a_change() {
        let mut pending = Pending::default();
        pending.put([update(1, 0)]);
        assert!(pending.is_empty());
        pending.put([update(1, 5), update(2, 5)]);
        pending.put([update(1, 0)]);
        assert_eq!(pending.changes().len(), 1);
        assert!(pending.get(&Key::of(&document(1))).is_none());
        assert!(pending.get(&Key::of(&document(2))).is_some());
    }

    #[test]
    fn applied_changes_do_not_return() {
        let mut pending = Pending::default();
        pending.put([update(1, 5)]);
        pending.put([update(2, 5)]);
        pending.forget(1);
        assert_eq!(pending.changes().len(), 1);
        assert!(pending.get(&Key::of(&document(2))).is_some());
        assert!(!pending.undo());
        pending.forget(5);
        assert!(pending.is_empty());
    }

    #[test]
    fn a_change_returns_with_its_doubt() {
        const UNCLEAR: &str = "The database possibly has them already.";
        const ABSENT: &str = "The database does not have them yet.";
        let mut pending = Pending::default();
        pending.put([update(1, 5)]);
        pending.put([update(2, 5)]);
        assert_eq!(pending.explain(), ABSENT);
        pending.doubt();
        assert_eq!(pending.explain(), UNCLEAR);
        // The server never received the first change of a new list.
        pending.clear();
        pending.put([update(3, 5)]);
        assert_eq!(pending.explain(), ABSENT);

        assert!(pending.undo() && pending.undo());
        assert_eq!((pending.changes().len(), pending.explain()), (2, UNCLEAR));
        // The server possibly has a part of the changes.
        assert!(pending.undo());
        assert_eq!((pending.changes().len(), pending.explain()), (1, UNCLEAR));
        assert!(pending.redo() && pending.redo());
        assert!(pending.is_empty() && !pending.is_unclear());
        assert!(pending.redo());
        assert_eq!((pending.changes().len(), pending.explain()), (1, ABSENT));
    }

    #[test]
    fn the_documents_from_before_the_first_attempt_stay() {
        let new = |id: i64| Change::Added {
            number: 1,
            value: document(id).value.clone().into(),
        };
        let count = |pending: &Pending, id| pending.earlier(&new(id)).len();
        let mut pending = Pending::default();
        pending.put([new(1), update(2, 5)]);
        pending.remember_earlier(|_| Vec::new());
        // The server refused the first attempt.
        pending.remember_earlier(|_| vec![document(1)]);
        assert_eq!(count(&pending, 1), 1);
        pending.doubt();
        pending.remember_earlier(|_| Vec::new());
        assert_eq!(count(&pending, 1), 1);
        assert!(pending.earlier(&update(2, 5)).is_empty());
        // The server never received the other identifier.
        pending.put([new(3)]);
        assert_eq!(count(&pending, 3), 0);
        pending.remember_earlier(|_| vec![document(3), document(3)]);
        assert_eq!(count(&pending, 3), 2);
    }

    #[test]
    fn a_copy_has_no_identifier() {
        let node = Data::Node(Box::new(Node {
            id: "4:a:1".to_owned(),
            labels: vec!["Customer".to_owned()],
            properties: vec![("a".to_owned(), Data::integer(1))],
        }));
        let Data::Node(copy) = copy_of(&node) else {
            panic!("the copy is not a node");
        };
        assert_eq!((copy.id.as_str(), copy.labels.len()), ("", 1));
        assert_eq!(copy_of(&document(1).value).get("_id"), None);
        let words = Words::of(StoreKind::Neo4j, PlaceKind::Label);
        let changed = with_fields(&node, Data::Object(Vec::new()), words).unwrap();
        assert!(matches!(changed, Data::Node(node) if node.id == "4:a:1"));
        assert!(with_fields(&node, Data::Null, words).is_err());
    }
}
