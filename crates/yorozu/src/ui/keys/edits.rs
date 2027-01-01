//! The changes for an edit of an element.

use yorozu_core::{KeyChange, KeyKind, KeyName};

use super::{
    elements::{Cell, Element, Source, columns},
    pending::Pending,
};
use crate::ui::grid::RowMark;

/// Returns the text of a score that the server accepts.
///
/// # Errors
///
/// Returns an explanation if the text is not a number.
pub fn score(text: &str) -> Result<String, String> {
    let text = text.trim();
    let number: Option<f64> = text.parse().ok();
    match number.filter(|number| !number.is_nan()) {
        Some(_) => Ok(text.to_owned()),
        None => Err("The score must be a number, such as 12.5.".to_owned()),
    }
}

fn bytes(element: &Element, column: usize) -> Vec<u8> {
    match element.cells.get(column) {
        Some(Cell::Bytes(bytes)) => bytes.clone(),
        _ => Vec::new(),
    }
}

fn position(element: &Element) -> u64 {
    match (element.source, &element.cells[0]) {
        (Source::Created(index), _) => index as u64,
        (_, Cell::Label(text)) => text.parse().unwrap_or_default(),
        _ => 0,
    }
}

/// Returns the change that sets the value of an element, or removes the element.
fn set(name: &KeyName, kind: KeyKind, element: &Element, after: Option<Cell>) -> Option<KeyChange> {
    let name = name.clone();
    let as_bytes = |cell| match cell {
        Cell::Bytes(bytes) => Some(bytes),
        _ => None,
    };
    Some(match kind {
        KeyKind::Hash => KeyChange::SetField {
            name,
            field: bytes(element, 0),
            before: Some(bytes(element, 1)),
            source: after.as_ref().map(|_| bytes(element, 0)),
            after: after.and_then(as_bytes),
        },
        KeyKind::List => KeyChange::SetItem {
            name,
            index: position(element),
            before: bytes(element, 1),
            after: after.and_then(as_bytes),
        },
        KeyKind::SortedSet => KeyChange::SetScore {
            name,
            member: bytes(element, 0),
            before: Some(element.cells[1].text()),
            after: after.map(|score| score.text()),
        },
        KeyKind::Set => KeyChange::SetMember {
            name,
            member: bytes(element, 0),
            is_member: after.is_some(),
        },
        _ => return None,
    })
}

/// What an edit does with the changes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Edit {
    Add(Vec<KeyChange>),
    /// Replaces or removes an element that an earlier change adds.
    Replace(usize, Option<KeyChange>),
    /// Removes an entry of a new stream.
    RemoveCreated(usize),
    /// Withdraws the removal of an entry of a stream.
    KeepEntry(String),
}

impl Edit {
    /// Returns the order in which several edits of a key keep the positions of the others.
    fn position(&self) -> u64 {
        match self {
            Self::Replace(position, None) | Self::RemoveCreated(position) => *position as u64,
            Self::Add(changes) => match changes.as_slice() {
                [KeyChange::SetItem { index, .. }] => *index,
                _ => 0,
            },
            _ => 0,
        }
    }

    fn perform(self, name: &KeyName, pending: &mut Pending) {
        match self {
            Self::Add(changes) => pending.add_all(changes),
            Self::Replace(position, change) => pending.replace_added(position, change),
            Self::RemoveCreated(index) => pending.remove_created_entry(name, index),
            Self::KeepEntry(id) => pending.keep_entry(name, &id),
        }
    }
}

/// Performs the edits of a key as one step.
pub fn perform(mut edits: Vec<Edit>, name: &KeyName, pending: &mut Pending) {
    // An addition does not move the elements that wait for their own edit.
    edits.sort_by_key(|edit| {
        let is_addition = matches!(edit, Edit::Add(_));
        (is_addition, std::cmp::Reverse(edit.position()))
    });
    pending.together(|pending| {
        for edit in edits {
            edit.perform(name, pending);
        }
    });
}

/// Returns the edit for a new value of a cell. The names of the elements must be unique.
///
/// # Errors
///
/// Returns an explanation if the cell cannot have the value.
pub fn edit(
    name: &KeyName,
    kind: KeyKind,
    elements: &[Element],
    row: usize,
    column: usize,
    value: Vec<u8>,
) -> Result<Edit, String> {
    let fixed = || "The value of this cell cannot change.".to_owned();
    let element = elements.get(row).ok_or_else(fixed)?;
    let definition = columns(kind).get(column);
    if !definition.is_some_and(|column| column.is_editable) || element.mark == RowMark::Deleted {
        return Err(fixed());
    }
    if let (KeyKind::List, Source::Pending(position)) = (kind, element.source) {
        let is_first = matches!(&element.cells[0], Cell::Label(label) if label == "First");
        let push = KeyChange::Push {
            name: name.clone(),
            item: value,
            is_first,
        };
        return Ok(Edit::Replace(position, Some(push)));
    }
    // The server identifies an element by its name, so a new name is another element.
    let is_name = column == 0 && kind != KeyKind::List;
    if !is_name {
        let value = if kind == KeyKind::SortedSet {
            let text = String::from_utf8(value).map_err(|_| score("").unwrap_err())?;
            Cell::Label(score(&text)?)
        } else {
            Cell::Bytes(value)
        };
        let change = set(name, kind, element, Some(value));
        return Ok(Edit::Add(change.into_iter().collect()));
    }
    if bytes(element, 0) == value {
        return Ok(Edit::Add(Vec::new()));
    }
    let is_used = elements.iter().any(|other| {
        other.mark != RowMark::Deleted
            && matches!(&other.cells[0], Cell::Bytes(name) if *name == value)
    });
    if is_used {
        let noun = if kind == KeyKind::Hash {
            "name"
        } else {
            "value"
        };
        return Err(format!("The key has the {noun} already."));
    }
    let changes = [
        set(name, kind, element, None),
        rename(name, kind, element, value),
    ];
    Ok(Edit::Add(changes.into_iter().flatten().collect()))
}

/// Returns the change that adds an element of a hash, a set, or a sorted set with another name.
fn rename(name: &KeyName, kind: KeyKind, element: &Element, new: Vec<u8>) -> Option<KeyChange> {
    let name = name.clone();
    Some(match (kind, element.cells.get(1)) {
        (KeyKind::Hash, Some(Cell::Bytes(value))) => KeyChange::SetField {
            name,
            field: new,
            before: None,
            after: Some(value.clone()),
            source: Some(bytes(element, 0)),
        },
        (KeyKind::SortedSet, Some(score)) => KeyChange::SetScore {
            name,
            member: new,
            before: None,
            after: Some(score.text()),
        },
        (KeyKind::Set, _) => KeyChange::SetMember {
            name,
            member: new,
            is_member: true,
        },
        _ => return None,
    })
}

/// Returns the edit that removes an element, or keeps a removed one.
pub fn remove(name: &KeyName, kind: KeyKind, element: &Element) -> Edit {
    let entry = || match element.cells.get(1) {
        Some(Cell::Label(id)) => id.clone(),
        _ => String::new(),
    };
    let is_deleted = element.mark == RowMark::Deleted;
    match (kind, element.source) {
        (KeyKind::Stream, Source::Created(index)) => Edit::RemoveCreated(index),
        (KeyKind::Stream | KeyKind::List, Source::Pending(position)) => {
            Edit::Replace(position, None)
        }
        (KeyKind::Stream, Source::Read) if is_deleted => Edit::KeepEntry(entry()),
        (KeyKind::Stream, Source::Read) => Edit::Add(vec![KeyChange::RemoveEntry {
            name: name.clone(),
            id: entry(),
        }]),
        _ => {
            let value = element.cells.get(1).or(element.cells.first());
            let after = value.filter(|_| is_deleted).cloned();
            Edit::Add(set(name, kind, element, after).into_iter().collect())
        }
    }
}

#[cfg(test)]
mod tests {
    use yorozu_core::KeyItems;

    use super::{
        super::elements::{changed, created},
        *,
    };

    fn name() -> KeyName {
        KeyName::new("k")
    }

    fn list(items: &[&str]) -> KeyItems {
        KeyItems::List(items.iter().map(|item| item.as_bytes().to_vec()).collect())
    }

    /// The elements, the marks, and the changes of a key, like the tab shows them.
    struct Sample {
        items: KeyItems,
        pending: Pending,
    }

    impl Sample {
        fn new(items: KeyItems) -> Self {
            Self {
                items,
                pending: Pending::default(),
            }
        }

        /// Starts with a key that the server does not have.
        fn created(items: KeyItems) -> Self {
            let mut sample = Self::new(KeyItems::Unknown);
            sample.pending.add(KeyChange::Create {
                name: name(),
                items: items.clone(),
                expires_in: None,
            });
            sample.items = items;
            sample
        }

        fn elements(&self) -> Vec<Element> {
            match self.pending.created(&name()) {
                Some((items, _)) => created(items),
                None => changed(&self.items, self.pending.of(&name())),
            }
        }

        fn edit(&mut self, row: usize, column: usize, value: &str) -> Result<(), String> {
            let kind = self.items.kind();
            let value = value.as_bytes().to_vec();
            let edit = edit(&name(), kind, &self.elements(), row, column, value)?;
            perform(vec![edit], &name(), &mut self.pending);
            Ok(())
        }

        fn remove(&mut self, rows: &[usize]) {
            let elements = self.elements();
            let kind = self.items.kind();
            let edits = rows
                .iter()
                .map(|row| remove(&name(), kind, &elements[*row]));
            perform(edits.collect(), &name(), &mut self.pending);
        }

        fn show(&self) -> Vec<String> {
            let elements = self.elements().into_iter();
            elements
                .map(|element| {
                    let mark = match element.mark {
                        RowMark::None => ' ',
                        RowMark::Added => '+',
                        RowMark::Updated => '~',
                        RowMark::Deleted => '-',
                    };
                    let cells: Vec<String> = element.cells.iter().map(Cell::text).collect();
                    format!("{mark}{}", cells.join("|"))
                })
                .collect()
        }
    }

    #[test]
    fn a_list_shows_every_change_at_its_place() {
        let mut sample = Sample::new(list(&["a", "b", "c", "d"]));
        for (item, is_first) in [("x", true), ("y", true), ("z", false), ("w", false)] {
            sample.pending.add(KeyChange::Push {
                name: name(),
                item: item.into(),
                is_first,
            });
        }
        sample.edit(3, 1, "B").unwrap();
        sample.remove(&[2, 5]);
        let shown = [
            "+First|y", "+First|x", "-0|a", "~1|B", " 2|c", "-3|d", "+Last|z", "+Last|w",
        ];
        assert_eq!(sample.show(), shown);
        // An added element disappears, and the other ones keep their places.
        sample.remove(&[0, 6]);
        assert_eq!(sample.show().len(), 6);
        assert_eq!(sample.show()[0], "+First|x");
        sample.edit(0, 1, "X").unwrap();
        assert_eq!(sample.show()[0], "+First|X");
        // The second removal keeps the element.
        sample.remove(&[1]);
        assert_eq!(sample.show()[1], " 0|a");
        assert!(sample.edit(0, 0, "7").is_err());
    }

    #[test]
    fn a_new_list_loses_several_elements_at_once() {
        let mut sample = Sample::created(list(&["a", "b", "c", "d"]));
        sample.remove(&[0, 2]);
        assert_eq!(sample.show(), ["+0|b", "+1|d"]);
        assert!(sample.pending.undo());
        assert_eq!(sample.show().len(), 4);
    }

    #[test]
    fn a_new_name_replaces_the_element() {
        let pair = |name: &str, value: &str| (name.into(), value.into());
        let items = KeyItems::Hash(vec![pair("a", "1"), pair("b", "2")]);
        let mut sample = Sample::new(items);
        assert!(sample.edit(0, 0, "b").unwrap_err().contains("already"));
        sample.edit(0, 0, "c").unwrap();
        assert_eq!(sample.show(), ["-a|1", " b|2", "+c|1"]);
        let origin = sample.pending.iter().find_map(|change| match change {
            KeyChange::SetField { source, .. } => source.clone(),
            _ => None,
        });
        assert_eq!(origin, Some(b"a".to_vec()));
        sample.edit(2, 1, "9").unwrap();
        sample.edit(2, 0, "d").unwrap();
        assert_eq!(sample.show(), ["-a|1", " b|2", "+d|9"]);
        // The name of a removed element is free.
        sample.edit(2, 0, "a").unwrap();
        assert_eq!(sample.show(), ["~a|9", " b|2"]);
        assert_eq!(sample.pending.len(), 1);
    }

    #[test]
    fn a_score_is_a_number() {
        let items = KeyItems::SortedSet(vec![(b"a".to_vec(), "1.5".to_owned())]);
        let mut sample = Sample::new(items);
        for wrong in ["", "many", "nan", "1,5"] {
            assert!(sample.edit(0, 1, wrong).is_err(), "{wrong}");
        }
        sample.edit(0, 1, " 2 ").unwrap();
        sample.edit(0, 0, "b").unwrap();
        assert_eq!(sample.show(), ["-a|1.5", "+b|2"]);
        sample.edit(1, 1, "-inf").unwrap();
        assert_eq!(sample.show()[1], "+b|-inf");
    }

    #[test]
    fn a_change_of_an_element_that_the_app_did_not_read_stays_visible() {
        let mut sample = Sample::new(list(&["a", "b"]));
        sample.edit(1, 1, "B").unwrap();
        sample.items = list(&["a"]);
        assert_eq!(sample.show(), [" 0|a", "~1|B"]);
    }

    #[test]
    fn an_entry_of_a_stream_can_only_go_away() {
        let entry = yorozu_core::StreamEntry {
            id: "0-7".to_owned(),
            fields: vec![(b"f".to_vec(), b"\xff".to_vec())],
        };
        let mut sample = Sample::new(KeyItems::Stream(vec![entry]));
        assert!(sample.edit(0, 2, "x").is_err());
        assert!(sample.show()[0].ends_with(r"|0-7|f: \xff"));
        sample.remove(&[0]);
        assert!(sample.show()[0].starts_with('-'));
        sample.remove(&[0]);
        assert!(sample.pending.is_empty());
    }

    #[test]
    fn a_new_part_has_no_element_twice() {
        use super::super::elements::Known;

        let set = |items: &[&str]| KeyItems::Set(items.iter().map(|item| (*item).into()).collect());
        let mut items = set(&["a", "b"]);
        let mut known = Known::new(&items);
        known.append(&mut items, set(&["b", "c"])).unwrap();
        assert_eq!(items, set(&["a", "b", "c"]));
        assert!(known.append(&mut items, list(&["a"])).is_err());
    }
}
