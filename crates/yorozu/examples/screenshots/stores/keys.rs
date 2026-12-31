//! A Redis server with the sessions, the carts, and the counters of the shop.

#[path = "keys/changes.rs"]
mod changes;
#[path = "keys/content.rs"]
mod content;
#[path = "keys/structure.rs"]
mod structure;

use std::{collections::BTreeMap, time::Duration};

use yorozu_core::{
    Backend, ChangePlan, ChangeReport, Console, Control, Error, KeyChange, KeyContent, KeyEntry,
    KeyItems, KeyKind, KeyName, KeyPage, KeyQuery, Keys, Mark, Permit, Place, PlaceEntry,
    PlaceKind, ServerInfo, Structure, SyntaxProblem, TypeName,
    store::redis::{write_changes, write_notes},
};

use super::{Request, Sample};

/// The number of databases that a new installation has.
const DATABASE_COUNT: u32 = 16;
const VERSION: &str = "8.12.2";
/// The largest number of keys that the server examines for one page. A rare name then
/// needs several pages, as on a large server.
const MAX_EXAMINED: usize = 500;
/// The number of elements in a part of a value.
const ITEM_PART: usize = 100;
/// The number of bytes in a part of a text.
const TEXT_PART: usize = 1024 * 1024;
/// The memory that a key needs in addition to its content.
const KEY_MEMORY: usize = 64;
/// The text that replaces an element of a list before its removal. The real app has another text
/// after each start, and the images need a fixed one.
const MARKER: &str = "yorozu:removed";
/// The type of a key with unknown elements: a Bloom filter.
const UNKNOWN_TYPE: &str = "MBbloom--";

/// A name and a value.
pub type Pair = (Vec<u8>, Vec<u8>);
pub type Keyspace = BTreeMap<KeyName, Key>;

/// The keys by the number of the database.
pub struct Databases {
    keys: BTreeMap<u32, Keyspace>,
    /// The deleted keys. The text of a dump contains the position in the list.
    dumps: Vec<Key>,
    /// The number of stream entries that got an identifier.
    next_entry: i64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Key {
    pub items: KeyItems,
    /// The time from the moment of the sample. The clock of the server stands still.
    pub expires_in: Option<Duration>,
}

impl Key {
    fn entry(&self, name: &KeyName) -> KeyEntry {
        let pairs = |pairs: &[Pair]| -> usize {
            pairs
                .iter()
                .map(|(name, value)| name.len() + value.len())
                .sum()
        };
        let size = match &self.items {
            KeyItems::Text(text) => text.len(),
            KeyItems::List(items) | KeyItems::Set(items) => items.iter().map(Vec::len).sum(),
            KeyItems::SortedSet(items) => {
                let items = items.iter();
                items.map(|(name, score)| name.len() + score.len()).sum()
            }
            KeyItems::Hash(items) => pairs(items),
            KeyItems::Stream(entries) => entries.iter().map(|entry| pairs(&entry.fields)).sum(),
            KeyItems::Json(document) => document.to_text().len(),
            KeyItems::Unknown => 0,
        };
        let length = match &self.items {
            KeyItems::Text(text) => Some(text.len() as u64),
            KeyItems::Json(_) | KeyItems::Unknown => None,
            items => Some(items.len() as u64),
        };
        KeyEntry {
            name: name.clone(),
            kind: match &self.items {
                KeyItems::Unknown => KeyKind::Unknown(TypeName::new(UNKNOWN_TYPE)),
                items => items.kind(),
            },
            expires_in: self.expires_in,
            length,
            memory: Some((KEY_MEMORY + name.0.len() + size) as u64),
        }
    }
}

/// Returns the number of a database.
pub fn number(place: &Place) -> Result<u32, Error> {
    let number = place.name().parse().ok();
    number
        .filter(|number| *number < DATABASE_COUNT)
        .ok_or_else(|| Error::NotPossible(format!("The server has no database {}.", place.name())))
}

/// Returns the position of a key in the server. A scan has the order of a hash table.
fn position(name: &KeyName) -> u64 {
    // FNV-1a gives the same order on every computer.
    name.0.iter().fold(0xcbf2_9ce4_8422_2325, |hash, byte| {
        (hash ^ u64::from(*byte)).wrapping_mul(0x0100_0000_01b3)
    })
}

/// Checks a pattern. The sample server knows only `*` and `?`.
fn check_pattern(pattern: &str) -> Result<(), SyntaxProblem> {
    match pattern.find(['[', '\\']) {
        Some(start) => Err(SyntaxProblem {
            message: "The sample server knows only the characters * and ? in a pattern".to_owned(),
            range: start..start + 1,
        }),
        None => Ok(()),
    }
}

fn fits(name: &[u8], pattern: &[u8]) -> bool {
    match pattern.split_first() {
        None => name.is_empty(),
        Some((b'*', rest)) => (0..=name.len()).any(|start| fits(&name[start..], rest)),
        Some((first, rest)) => name.split_first().is_some_and(|(character, name)| {
            (*first == b'?' || first == character) && fits(name, rest)
        }),
    }
}

impl Databases {
    pub fn keyspace(&mut self, number: u32) -> &mut Keyspace {
        self.keys.entry(number).or_default()
    }

    fn scan(&mut self, number: u32, query: &KeyQuery, after: Option<&Mark>) -> KeyPage {
        let keys = self.keyspace(number);
        let is_kind = |key: &Key| query.kind.is_none_or(|kind| key.items.kind() == kind);
        // The server finds a complete name without a search.
        if !query.pattern.is_empty() && !query.pattern.contains(['*', '?']) {
            let name = KeyName::new(&query.pattern);
            let key = keys.get(&name).filter(|key| is_kind(key));
            return KeyPage {
                entries: key.map(|key| key.entry(&name)).into_iter().collect(),
                next: None,
                examined: 1,
            };
        }
        let after: Option<u64> = after.and_then(|mark| mark.0.parse().ok());
        let keys = keys.iter().map(|(name, key)| (position(name), name, key));
        let mut keys: Vec<_> = keys
            .filter(|(position, _, _)| after.is_none_or(|after| *position > after))
            .collect();
        keys.sort_unstable_by_key(|(position, _, _)| *position);
        let mut page = KeyPage {
            entries: Vec::new(),
            next: None,
            examined: 0,
        };
        for (index, (position, name, key)) in keys.iter().enumerate() {
            let is_match = query.pattern.is_empty() || fits(&name.0, query.pattern.as_bytes());
            if is_match && is_kind(key) {
                page.entries.push(key.entry(name));
            }
            page.examined += 1;
            let is_full = page.entries.len() >= query.page_size || index + 1 == MAX_EXAMINED;
            if is_full && index + 1 < keys.len() {
                page.next = Some(Mark(position.to_string()));
                break;
            }
        }
        page
    }
}

/// Returns a part of the elements, and the position of the next part.
fn part<T: Clone>(items: &[T], start: usize, size: usize) -> (Vec<T>, Option<String>) {
    let end = items.len().min(start.saturating_add(size));
    let part = items.get(start..end).unwrap_or_default().to_vec();
    (part, (end < items.len()).then(|| end.to_string()))
}

/// Reads a part of a value.
fn read(name: &KeyName, key: &Key, after: Option<&Mark>) -> Result<KeyContent, Error> {
    let kind = key.items.kind();
    let kind = kind.name();
    let position = match after {
        None => "",
        // The mark of another type shows that another user replaced the key.
        Some(mark) => match mark.0.rsplit_once(' ') {
            Some((known, position)) if known == kind => position,
            _ => return Err(Error::Conflict(format!("the key {name}"))),
        },
    };
    let start = position.parse().unwrap_or_default();
    let (items, next) = match &key.items {
        KeyItems::Text(text) => {
            let (text, next) = part(text, start, TEXT_PART);
            (KeyItems::Text(text), next)
        }
        KeyItems::List(items) => {
            let (items, next) = part(items, start, ITEM_PART);
            (KeyItems::List(items), next)
        }
        KeyItems::Set(items) => {
            let (items, next) = part(items, start, ITEM_PART);
            (KeyItems::Set(items), next)
        }
        KeyItems::SortedSet(items) => {
            let (items, next) = part(items, start, ITEM_PART);
            (KeyItems::SortedSet(items), next)
        }
        KeyItems::Hash(items) => {
            let (items, next) = part(items, start, ITEM_PART);
            (KeyItems::Hash(items), next)
        }
        KeyItems::Stream(entries) => {
            // New entries come before the first part, so the mark is an identifier.
            let last = entries.iter().position(|entry| entry.id == position);
            let start = last.map_or(0, |last| last + 1);
            let (entries, next) = part(entries, start, ITEM_PART);
            let next = next.and_then(|_| Some(entries.last()?.id.clone()));
            (KeyItems::Stream(entries), next)
        }
        KeyItems::Json(document) => (KeyItems::Json(document.clone()), None),
        KeyItems::Unknown => (KeyItems::Unknown, None),
    };
    Ok(KeyContent {
        entry: key.entry(name),
        items,
        next: next.map(|next| Mark(format!("{kind} {next}"))),
    })
}

impl Sample<Databases> {
    pub fn new() -> Self {
        Self::with(content::create())
    }

    /// Creates or replaces a key of the database 0 like another user.
    pub fn put(&self, name: &str, items: KeyItems) {
        let mut data = self.data();
        let key = Key {
            items: changes::ordered(items),
            expires_in: None,
        };
        data.keyspace(0).insert(KeyName::new(name), key);
    }

    /// Deletes a key of the database 0 like another user, or like the end of its time.
    pub fn delete(&self, name: &str) {
        self.data().keyspace(0).remove(&KeyName::new(name));
    }

    /// Returns the value that the database 0 stores now.
    pub fn items(&self, name: &str) -> Option<KeyItems> {
        let mut data = self.data();
        let key = data.keyspace(0).get(&KeyName::new(name));
        key.map(|key| key.items.clone())
    }
}

impl Backend for Sample<Databases> {
    fn info(&self) -> ServerInfo {
        ServerInfo {
            product: "Redis".to_owned(),
            version: VERSION.to_owned(),
            database: Some("0".to_owned()),
        }
    }

    fn places(&self, parent: Option<&Place>, control: &Control) -> Result<Vec<PlaceEntry>, Error> {
        self.request(Request::Places, control, |data| {
            if parent.is_some() {
                return Ok(Vec::new());
            }
            let entries = (0..DATABASE_COUNT).map(|number| PlaceEntry {
                place: Place::new(PlaceKind::KeySpace, [number.to_string()]),
                count: Some(data.keyspace(number).len() as u64),
                is_system: false,
            });
            Ok(entries.collect())
        })
    }

    fn structure(&self, place: &Place, control: &Control) -> Result<Structure, Error> {
        let number = number(place)?;
        self.request(Request::Structure, control, |data| {
            Ok(structure::describe(data.keyspace(number)))
        })
    }

    fn keys(&self) -> Option<&dyn Keys> {
        Some(self)
    }

    fn console(&self) -> &dyn Console {
        self
    }
}

impl Keys for Sample<Databases> {
    fn scan(
        &self,
        place: &Place,
        query: &KeyQuery,
        after: Option<&Mark>,
        control: &Control,
    ) -> Result<KeyPage, Error> {
        let number = number(place)?;
        check_pattern(&query.pattern).map_err(Error::Syntax)?;
        self.request(Request::Read, control, |data| {
            Ok(data.scan(number, query, after))
        })
    }

    fn read(
        &self,
        place: &Place,
        name: &KeyName,
        after: Option<&Mark>,
        control: &Control,
    ) -> Result<Option<KeyContent>, Error> {
        let number = number(place)?;
        self.request(Request::Read, control, |data| {
            let key = data.keyspace(number).get(name);
            key.map(|key| read(name, key, after)).transpose()
        })
    }

    fn plan(&self, changes: &[KeyChange]) -> ChangePlan {
        ChangePlan {
            commands: write_changes(changes, MARKER),
            notes: write_notes(changes),
            is_atomic: true,
        }
    }

    fn apply(
        &self,
        place: &Place,
        changes: &[KeyChange],
        _: Permit,
        control: &Control,
    ) -> Result<ChangeReport<KeyChange>, Error> {
        let number = number(place)?;
        self.request(Request::Apply, control, |data| {
            changes::apply(data, number, changes)
        })
    }
}
