//! What a key contains after the earlier changes of the same transaction.

use std::collections::HashMap;

use crate::{Data, Error, KeyItems, KeyKind, KeyName};

/// The state of a key. A missing part of the state is in the key on the server.
#[derive(Debug, Default)]
pub(super) struct State {
    /// The type, or `None` for a key that does not exist.
    pub kind: Option<KeyKind>,
    /// The key on the server with the other parts, or `None` for a key that an earlier
    /// change created.
    pub origin: Option<KeyName>,
    /// Whether an earlier change of the transaction affected the key.
    pub is_changed: bool,
    /// The end of the key in milliseconds since 1970.
    pub expires_at: Option<u64>,
    /// The number of elements.
    pub length: u64,
    pub text: Option<Vec<u8>>,
    pub document: Option<Data>,
    /// The command of the transaction that reads the document after the last change.
    pub document_command: Option<usize>,
    /// The ends of changed fields in milliseconds since 1970.
    pub field_ends: HashMap<Vec<u8>, i64>,
    /// The fields of a hash. `None` is a removed field.
    pub fields: HashMap<Vec<u8>, Option<Vec<u8>>>,
    pub scores: HashMap<Vec<u8>, Option<f64>>,
    pub members: HashMap<Vec<u8>, bool>,
    pub items: ListEdits,
}

impl State {
    /// Returns the state of a new key.
    pub fn created(items: &KeyItems, expires_at: Option<u64>) -> Self {
        let mut state = Self {
            kind: Some(items.kind()),
            is_changed: true,
            expires_at,
            ..Self::default()
        };
        match items {
            KeyItems::Text(text) => state.text = Some(text.clone()),
            KeyItems::List(items) => {
                for item in items {
                    state.items.push(item.clone(), false, state.length);
                    state.length += 1;
                }
            }
            KeyItems::Set(items) => {
                state.members = items.iter().map(|item| (item.clone(), true)).collect();
                state.length = count(state.members.len());
            }
            KeyItems::SortedSet(items) => {
                let score = |text: &String| text.parse().ok();
                let scores = items.iter();
                state.scores = scores
                    .map(|(member, text)| (member.clone(), score(text)))
                    .collect();
                state.length = count(state.scores.len());
            }
            KeyItems::Hash(items) => {
                let fields = items.iter().cloned();
                state.fields = fields.map(|(field, value)| (field, Some(value))).collect();
                state.length = count(state.fields.len());
            }
            KeyItems::Stream(entries) => state.length = count(entries.len()),
            KeyItems::Json(document) => state.document = Some(document.clone()),
            KeyItems::Unknown => {}
        }
        state
    }
}

/// The state of a key that an earlier change deleted.
pub(super) fn missing() -> State {
    State {
        is_changed: true,
        ..State::default()
    }
}

pub(super) fn conflict(name: &KeyName) -> Error {
    Error::Conflict(format!("the key {name}"))
}

pub(super) fn taken(name: &KeyName) -> Error {
    Error::NotPossible(format!(
        "The key {name} exists already. Yorozu changed nothing. Choose another name."
    ))
}

pub(super) fn is_missing(name: &KeyName, state: &State) -> Result<(), Error> {
    state.kind.map_or(Ok(()), |_| Err(taken(name)))
}

pub(super) fn exists(name: &KeyName, state: &State) -> Result<(), Error> {
    state.kind.map_or_else(|| Err(conflict(name)), |_| Ok(()))
}

/// Checks the type. A command for another type would fail in the middle of the
/// transaction.
pub(super) fn require(name: &KeyName, state: &State, kind: KeyKind) -> Result<(), Error> {
    if state.kind == Some(kind) {
        Ok(())
    } else {
        Err(conflict(name))
    }
}

fn count(length: usize) -> u64 {
    u64::try_from(length).unwrap_or(u64::MAX)
}

/// The changes of a list. They map a position after the changes to a position on the
/// server.
#[derive(Debug, Default)]
pub(super) struct ListEdits(Vec<ListEdit>);

#[derive(Debug)]
enum ListEdit {
    Replaced(u64, Vec<u8>),
    Removed(u64),
    /// The position of the new element at the time of the change.
    Added(u64, Vec<u8>),
}

/// Where an element of a changed list comes from.
#[derive(Debug, PartialEq, Eq)]
pub(super) enum Item<'a> {
    /// An earlier change supplied the element.
    Known(&'a [u8]),
    /// The element has this position on the server.
    Stored(u64),
}

impl ListEdits {
    pub fn replace(&mut self, index: u64, item: Vec<u8>) {
        self.0.push(ListEdit::Replaced(index, item));
    }

    pub fn remove(&mut self, index: u64) {
        self.0.push(ListEdit::Removed(index));
    }

    /// Adds an element at the start or at the end. `length` is the length before.
    pub fn push(&mut self, item: Vec<u8>, is_first: bool, length: u64) {
        let index = if is_first { 0 } else { length };
        self.0.push(ListEdit::Added(index, item));
    }

    /// Finds the element at a position.
    pub fn find(&self, mut index: u64) -> Item<'_> {
        for edit in self.0.iter().rev() {
            match edit {
                ListEdit::Replaced(at, item) | ListEdit::Added(at, item) if *at == index => {
                    return Item::Known(item);
                }
                ListEdit::Added(at, _) if *at < index => index -= 1,
                ListEdit::Removed(at) if *at <= index => index += 1,
                _ => {}
            }
        }
        Item::Stored(index)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_position_follows_the_earlier_changes() {
        // The server has the elements 0 1 2 3.
        let mut edits = ListEdits::default();
        edits.remove(1); // 0 2 3
        assert_eq!(edits.find(0), Item::Stored(0));
        assert_eq!(edits.find(1), Item::Stored(2));
        edits.push(b"first".into(), true, 3); // first 0 2 3
        edits.push(b"last".into(), false, 4); // first 0 2 3 last
        edits.replace(2, b"new".into()); // first 0 new 3 last
        edits.remove(1); // first new 3 last
        assert_eq!(edits.find(0), Item::Known(b"first"));
        assert_eq!(edits.find(1), Item::Known(b"new"));
        assert_eq!(edits.find(2), Item::Stored(3));
        assert_eq!(edits.find(3), Item::Known(b"last"));
    }

    #[test]
    fn a_new_key_knows_its_elements() {
        let items = KeyItems::List(vec![b"a".into(), b"b".into()]);
        let state = State::created(&items, None);
        assert_eq!(state.length, 2);
        assert_eq!(state.items.find(1), Item::Known(b"b"));
        let fields = vec![
            (b"f".to_vec(), b"1".to_vec()),
            (b"f".to_vec(), b"2".to_vec()),
        ];
        let state = State::created(&KeyItems::Hash(fields), None);
        assert_eq!(state.length, 1);
        assert_eq!(state.fields[b"f".as_slice()], Some(b"2".to_vec()));
    }
}
