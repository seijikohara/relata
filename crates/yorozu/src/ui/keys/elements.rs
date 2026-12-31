//! The elements of a value with the changes that the server does not have yet.

use std::collections::{HashMap, HashSet};

use jiff::{Timestamp, tz::TimeZone};
use yorozu_core::{Data, KeyChange, KeyItems, KeyKind, KeyName, Kind, StreamEntry};

use crate::ui::grid::RowMark;

/// The form of a time in the time zone of the Mac.
const TIME_FORMAT: &str = "%Y-%m-%d %H:%M:%S%.3f";

/// Where an element comes from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Source {
    /// The server has the element.
    Read,
    /// A change adds the element. The number is the position in the changes.
    Pending(usize),
    /// The key is new. The number is the position in the new value.
    Created(usize),
}

/// A part of an element.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Cell {
    Bytes(Vec<u8>),
    /// A text that the user cannot change, such as a position.
    Label(String),
    /// The names and the values of an entry.
    Fields(Vec<(Vec<u8>, Vec<u8>)>),
}

/// An element of a list, of a set, of a hash, or of a stream.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Element {
    pub source: Source,
    pub cells: Vec<Cell>,
    pub mark: RowMark,
    /// The cells with new values.
    pub changed: Vec<usize>,
}

/// A column of the elements.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ElementColumn {
    pub name: &'static str,
    pub kind: Kind,
    /// Whether the user can change the cells.
    pub is_editable: bool,
}

/// The columns for a type. The result is empty for a value without elements.
pub fn columns(kind: KeyKind) -> &'static [ElementColumn] {
    const fn column(name: &'static str, kind: Kind, is_editable: bool) -> ElementColumn {
        ElementColumn {
            name,
            kind,
            is_editable,
        }
    }
    const LIST: &[ElementColumn] = &[
        column("Position", Kind::Integer, false),
        column("Value", Kind::Text, true),
    ];
    const SET: &[ElementColumn] = &[column("Value", Kind::Text, true)];
    const SORTED_SET: &[ElementColumn] = &[
        column("Value", Kind::Text, true),
        column("Score", Kind::Double, true),
    ];
    const HASH: &[ElementColumn] = &[
        column("Name", Kind::Text, true),
        column("Value", Kind::Text, true),
    ];
    const STREAM: &[ElementColumn] = &[
        column("Time", Kind::Text, false),
        column("Number", Kind::Text, false),
        column("Fields", Kind::Text, false),
    ];
    match kind {
        KeyKind::List => LIST,
        KeyKind::Set => SET,
        KeyKind::SortedSet => SORTED_SET,
        KeyKind::Hash => HASH,
        KeyKind::Stream => STREAM,
        KeyKind::Text | KeyKind::Json | KeyKind::Unknown(_) | KeyKind::Hidden => &[],
    }
}

/// Returns the column that shows the content of an element, and not its name.
pub fn main_column(kind: KeyKind) -> usize {
    match kind {
        KeyKind::List | KeyKind::Hash => 1,
        KeyKind::Stream => 2,
        _ => 0,
    }
}

impl Cell {
    /// Returns the complete text. Bytes that are not a part of a text appear as `\xff`.
    pub fn text(&self) -> String {
        match self {
            Self::Bytes(bytes) => text(bytes),
            Self::Label(text) => text.clone(),
            Self::Fields(fields) => {
                let fields = fields.iter();
                let fields = fields.map(|(name, value)| format!("{}: {}", text(name), text(value)));
                fields.collect::<Vec<_>>().join(", ")
            }
        }
    }
}

fn text(bytes: &[u8]) -> String {
    match std::str::from_utf8(bytes) {
        Ok(text) => text.to_owned(),
        Err(_) => KeyName(bytes.to_vec()).to_string(),
    }
}

/// Returns the entry as a document, for the view of the complete value.
pub fn document(fields: &[(Vec<u8>, Vec<u8>)]) -> Data {
    let fields = fields.iter();
    Data::Object(
        fields
            .map(|(name, value)| (text(name), Data::Text(text(value))))
            .collect(),
    )
}

/// Returns the time of an entry. Another program can choose a number that is not a time.
fn time(id: &str) -> String {
    let milliseconds = id.split('-').next().and_then(|part| part.parse().ok());
    let time = milliseconds.and_then(|time| Timestamp::from_millisecond(time).ok());
    time.map(|time| {
        let time = time.to_zoned_datetime(TimeZone::system());
        time.strftime(TIME_FORMAT).to_string()
    })
    .unwrap_or_default()
}

fn label(text: impl Into<String>) -> Cell {
    Cell::Label(text.into())
}

fn stream_cells(entry: &StreamEntry) -> Vec<Cell> {
    // The server assigns the number of a new entry.
    let (time, id) = if entry.id.is_empty() {
        (String::new(), "New".to_owned())
    } else {
        (time(&entry.id), entry.id.clone())
    };
    vec![label(time), label(id), Cell::Fields(entry.fields.clone())]
}

/// Returns the cells of all elements.
fn cells(items: &KeyItems) -> Vec<Vec<Cell>> {
    match items {
        KeyItems::List(items) => (0..)
            .zip(items)
            .map(|(index, item): (usize, _)| {
                vec![label(index.to_string()), Cell::Bytes(item.clone())]
            })
            .collect(),
        KeyItems::Set(items) => items
            .iter()
            .map(|item| vec![Cell::Bytes(item.clone())])
            .collect(),
        KeyItems::SortedSet(items) => items
            .iter()
            .map(|(member, score)| vec![Cell::Bytes(member.clone()), label(score.clone())])
            .collect(),
        KeyItems::Hash(items) => items
            .iter()
            .map(|(name, value)| vec![Cell::Bytes(name.clone()), Cell::Bytes(value.clone())])
            .collect(),
        KeyItems::Stream(entries) => entries.iter().map(stream_cells).collect(),
        KeyItems::Text(_) | KeyItems::Json(_) | KeyItems::Unknown => Vec::new(),
    }
}

/// Returns the elements of a new key.
pub fn created(items: &KeyItems) -> Vec<Element> {
    let cells = cells(items).into_iter().enumerate();
    cells
        .map(|(index, cells)| Element {
            source: Source::Created(index),
            cells,
            mark: RowMark::Added,
            changed: Vec::new(),
        })
        .collect()
}

/// Identifies the element that a change concerns.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
enum Target {
    Name(Vec<u8>),
    Position(u64),
    Entry(String),
}

fn target(change: &KeyChange) -> Option<Target> {
    match change {
        KeyChange::SetField { field: name, .. }
        | KeyChange::SetMember { member: name, .. }
        | KeyChange::SetScore { member: name, .. } => Some(Target::Name(name.clone())),
        KeyChange::SetItem { index, .. } => Some(Target::Position(*index)),
        KeyChange::RemoveEntry { id, .. } => Some(Target::Entry(id.clone())),
        _ => None,
    }
}

/// Returns the elements that the server has, and the changes of them.
pub fn changed<'a>(
    items: &KeyItems,
    changes: impl IntoIterator<Item = (usize, &'a KeyChange)>,
) -> Vec<Element> {
    let changes: Vec<(usize, &KeyChange)> = changes.into_iter().collect();
    let by_target: HashMap<Target, usize> = (0..)
        .zip(&changes)
        .filter_map(|(at, (_, change))| Some((target(change)?, at)))
        .collect();
    let mut used = HashSet::new();
    let mut elements: Vec<Element> = Vec::new();
    for (index, cells) in cells(items).into_iter().enumerate() {
        let target = match (items, &cells[0]) {
            (KeyItems::List(_), _) => Target::Position(index as u64),
            (KeyItems::Stream(entries), _) => Target::Entry(entries[index].id.clone()),
            (_, Cell::Bytes(name)) => Target::Name(name.clone()),
            _ => continue,
        };
        let mut element = Element {
            source: Source::Read,
            cells,
            mark: RowMark::None,
            changed: Vec::new(),
        };
        if let Some(at) = by_target.get(&target) {
            used.insert(*at);
            apply(&mut element, changes[*at].1);
        }
        elements.push(element);
    }
    let mut first = Vec::new();
    for (at, (position, change)) in changes.into_iter().enumerate() {
        if used.contains(&at) {
            continue;
        }
        let Some(element) = unread(change, position) else {
            continue;
        };
        if is_first(change) {
            first.insert(0, element);
        } else {
            elements.push(element);
        }
    }
    first.extend(elements);
    first
}

fn is_first(change: &KeyChange) -> bool {
    matches!(
        change,
        KeyChange::Push { is_first: true, .. } | KeyChange::AddEntry { .. }
    )
}

/// Shows a change in the element that it concerns.
fn apply(element: &mut Element, change: &KeyChange) {
    let (column, value) = match change {
        KeyChange::SetField { after, .. } | KeyChange::SetItem { after, .. } => {
            (1, after.clone().map(Cell::Bytes))
        }
        KeyChange::SetScore { after, .. } => (1, after.clone().map(Cell::Label)),
        _ => (0, None),
    };
    match value {
        Some(value) => {
            element.mark = RowMark::Updated;
            element.changed = vec![column];
            element.cells[column] = value;
        }
        // An addition can concern an element that the app read later.
        None if matches!(
            change,
            KeyChange::SetMember {
                is_member: true,
                ..
            }
        ) => {}
        None => element.mark = RowMark::Deleted,
    }
}

/// Returns the element of a change that concerns none of the elements that the app read.
fn unread(change: &KeyChange, position: usize) -> Option<Element> {
    let bytes = |bytes: &Vec<u8>| Cell::Bytes(bytes.clone());
    let mut mark = RowMark::Added;
    let mut source = Source::Pending(position);
    let mut state = |has_before: bool, has_after: bool| {
        if has_before {
            source = Source::Read;
            mark = if has_after {
                RowMark::Updated
            } else {
                RowMark::Deleted
            };
        }
    };
    let cells = match change {
        KeyChange::SetField {
            field,
            before,
            after,
            ..
        } => {
            state(before.is_some(), after.is_some());
            vec![bytes(field), bytes(after.as_ref().or(before.as_ref())?)]
        }
        KeyChange::SetScore {
            member,
            before,
            after,
            ..
        } => {
            state(before.is_some(), after.is_some());
            vec![bytes(member), label(after.as_ref().or(before.as_ref())?)]
        }
        KeyChange::SetMember {
            member, is_member, ..
        } => {
            state(!is_member, *is_member);
            vec![bytes(member)]
        }
        KeyChange::SetItem {
            index,
            before,
            after,
            ..
        } => {
            state(true, after.is_some());
            vec![
                label(index.to_string()),
                bytes(after.as_ref().unwrap_or(before)),
            ]
        }
        KeyChange::Push { item, is_first, .. } => {
            let position = if *is_first { "First" } else { "Last" };
            vec![label(position), bytes(item)]
        }
        KeyChange::AddEntry { fields, .. } => stream_cells(&StreamEntry {
            id: String::new(),
            fields: fields.clone(),
        }),
        KeyChange::RemoveEntry { id, .. } => {
            state(true, false);
            vec![label(time(id)), label(id), Cell::Fields(Vec::new())]
        }
        _ => return None,
    };
    Some(Element {
        source,
        cells,
        mark,
        changed: Vec::new(),
    })
}

/// The names of the elements that the app read. A server can return an element twice while
/// other clients change the value. A file needs all parts of a value, and a new set for each
/// part would need a time that grows with the square of the size.
#[derive(Default)]
pub struct Known(HashSet<Vec<u8>>);

impl Known {
    pub fn new(items: &KeyItems) -> Self {
        Self(match items {
            KeyItems::Set(items) => items.iter().cloned().collect(),
            KeyItems::SortedSet(items) => items.iter().map(|(name, _)| name.clone()).collect(),
            KeyItems::Hash(items) => items.iter().map(|(name, _)| name.clone()).collect(),
            _ => HashSet::new(),
        })
    }

    /// Adds the next part of a value.
    ///
    /// # Errors
    ///
    /// Returns the new part if it belongs to another type.
    pub fn append(&mut self, items: &mut KeyItems, more: KeyItems) -> Result<(), KeyItems> {
        match (items, more) {
            (KeyItems::Text(text), KeyItems::Text(more)) => text.extend(more),
            (KeyItems::List(items), KeyItems::List(more)) => items.extend(more),
            (KeyItems::Set(items), KeyItems::Set(more)) => self.add(items, more, |item| item),
            (KeyItems::SortedSet(items), KeyItems::SortedSet(more)) => {
                self.add(items, more, |(member, _)| member);
            }
            (KeyItems::Hash(items), KeyItems::Hash(more)) => {
                self.add(items, more, |(name, _)| name);
            }
            (KeyItems::Stream(items), KeyItems::Stream(more)) => items.extend(more),
            (_, more) => return Err(more),
        }
        Ok(())
    }

    fn add<T>(&mut self, items: &mut Vec<T>, more: Vec<T>, name: fn(&T) -> &Vec<u8>) {
        let more = more.into_iter();
        items.extend(more.filter(|item| self.0.insert(name(item).clone())));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn many_parts_have_every_element_once() {
        const COUNT: usize = 100_000;
        const PART: usize = 500;
        // The last names of a part come again in the next one.
        const REPEATED: usize = 5;
        let part = |start: usize| {
            let numbers = start.saturating_sub(REPEATED)..start + PART;
            let pairs = numbers.map(|number| (number.to_string().into_bytes(), b"x".to_vec()));
            KeyItems::Hash(pairs.collect())
        };
        let mut items = part(0);
        let mut known = Known::new(&items);
        for start in (PART..COUNT).step_by(PART) {
            known.append(&mut items, part(start)).unwrap();
        }
        assert_eq!(items.len(), COUNT);
    }
}
