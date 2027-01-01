//! Changes keys. The rules for a change of another user and for the way back are the ones
//! of the real server.

use std::{collections::HashSet, time::Duration};

use yorozu_core::{ChangeReport, Error, KeyChange, KeyItems, KeyKind, KeyName};

use super::{super::shop::NOW, Databases, Key, Keyspace};

/// The start of the text that stands for a deleted key.
const DUMP: &str = "dump:";

/// How to undo a change.
enum Undo {
    Change(KeyChange),
    /// The change had no effect.
    Nothing,
    Impossible,
}

/// The keys after the changes, and what the server must remember.
struct Draft {
    keys: Keyspace,
    dumps: Vec<Key>,
    next_entry: i64,
    /// The keys that an earlier change of the same transaction changed.
    changed: HashSet<KeyName>,
}

/// Performs all changes or none.
pub fn apply(
    data: &mut Databases,
    number: u32,
    changes: &[KeyChange],
) -> Result<ChangeReport<KeyChange>, Error> {
    let mut draft = Draft {
        keys: data.keyspace(number).clone(),
        dumps: data.dumps.clone(),
        next_entry: data.next_entry,
        changed: HashSet::new(),
    };
    let mut undo = Some(Vec::new());
    for change in changes {
        match draft.apply(change)? {
            Undo::Change(change) => undo.iter_mut().for_each(|undo| undo.push(change.clone())),
            Undo::Nothing => {}
            // A list with a gap would restore a state that never existed.
            Undo::Impossible => undo = None,
        }
    }
    *data.keyspace(number) = draft.keys;
    data.dumps = draft.dumps;
    data.next_entry = draft.next_entry;
    let mut undo = undo.unwrap_or_default();
    undo.reverse();
    Ok(ChangeReport {
        applied: changes.len(),
        failure: None,
        refused: None,
        undo,
    })
}

/// Sorts the elements of a sorted set by their numbers, as the server does.
pub fn ordered(mut items: KeyItems) -> KeyItems {
    if let KeyItems::SortedSet(members) = &mut items {
        let score = |text: &str| text.parse::<f64>().unwrap_or_default();
        members.sort_by(|(left_name, left), (right_name, right)| {
            let order = score(left).total_cmp(&score(right));
            order.then_with(|| left_name.cmp(right_name))
        });
    }
    items
}

fn conflict(name: &KeyName) -> Error {
    Error::Conflict(format!("the key {name}"))
}

fn part_conflict(part: &str, item: &[u8], name: &KeyName) -> Error {
    let item = KeyName(item.to_vec());
    Error::Conflict(format!("the {part} {item} of the key {name}"))
}

fn taken(name: &KeyName) -> Error {
    Error::NotPossible(format!(
        "The key {name} exists already. Yorozu changed nothing. Choose another name."
    ))
}

fn empty() -> Error {
    Error::NotPossible("The server stores no empty value. Add at least one element.".to_owned())
}

/// Reads a number, and writes it in the form of the server.
fn score(text: &str) -> Result<String, Error> {
    match text.parse::<f64>() {
        Ok(number) if !number.is_nan() => Ok(number.to_string()),
        _ => Err(Error::NotPossible(format!("{text} is not a number."))),
    }
}

impl Draft {
    fn apply(&mut self, change: &KeyChange) -> Result<Undo, Error> {
        match change {
            KeyChange::Create {
                name,
                items,
                expires_in,
            } => {
                self.check_free(name)?;
                let is_empty = items.is_empty() && !matches!(items, KeyItems::Text(_));
                if is_empty {
                    return Err(empty());
                }
                let mut items = ordered(items.clone());
                match &mut items {
                    KeyItems::SortedSet(members) => {
                        for (_, number) in members {
                            *number = score(number)?;
                        }
                    }
                    KeyItems::Stream(entries) => {
                        for entry in entries.iter_mut().rev().filter(|entry| entry.id.is_empty()) {
                            entry.id = self.next_id();
                        }
                    }
                    _ => {}
                }
                let key = Key {
                    items,
                    expires_in: *expires_in,
                };
                Ok(self.create(name, key))
            }
            KeyChange::Restore {
                name,
                dump,
                expires_at,
            } => {
                self.check_free(name)?;
                let number = str::from_utf8(dump).ok();
                let number = number.and_then(|text| text.strip_prefix(DUMP)?.parse::<usize>().ok());
                let key = number.and_then(|number| self.dumps.get(number)).cloned();
                let mut key = key.ok_or_else(|| {
                    let text = "The server cannot read the serialized value.";
                    Error::NotPossible(text.to_owned())
                })?;
                let now = NOW.unsigned_abs() * 1_000;
                let time = expires_at.map(|end| Duration::from_millis(end.saturating_sub(now)));
                key.expires_in = time;
                Ok(self.create(name, key))
            }
            KeyChange::Delete { name } => {
                self.key(name)?;
                Ok(self.remove(name))
            }
            KeyChange::Rename { name, to } => {
                let key = self.key(name)?.clone();
                self.check_free(to)?;
                self.keys.remove(name);
                self.keys.insert(to.clone(), key);
                self.changed.extend([name.clone(), to.clone()]);
                Ok(Undo::Change(KeyChange::Rename {
                    name: to.clone(),
                    to: name.clone(),
                }))
            }
            KeyChange::SetExpiry { name, expires_in } => {
                let key = self.key(name)?;
                Ok(
                    match (
                        std::mem::replace(&mut key.expires_in, *expires_in),
                        expires_in,
                    ) {
                        (None, None) => Undo::Nothing,
                        (None, Some(_)) => Undo::Change(KeyChange::SetExpiry {
                            name: name.clone(),
                            expires_in: None,
                        }),
                        // The change has a time from now, so it cannot restore an earlier end.
                        (Some(_), _) => Undo::Impossible,
                    },
                )
            }
            change => self.change_items(change),
        }
    }

    /// Changes the elements of a key. The key is gone after its last element.
    fn change_items(&mut self, change: &KeyChange) -> Result<Undo, Error> {
        let id = match change {
            KeyChange::AddEntry { fields, .. } if fields.is_empty() => return Err(empty()),
            KeyChange::AddEntry { .. } => self.next_id(),
            _ => String::new(),
        };
        let name = match change {
            KeyChange::SetText { name, .. }
            | KeyChange::SetField { name, .. }
            | KeyChange::SetItem { name, .. }
            | KeyChange::Push { name, .. }
            | KeyChange::SetMember { name, .. }
            | KeyChange::SetScore { name, .. }
            | KeyChange::AddEntry { name, .. }
            | KeyChange::RemoveEntry { name, .. }
            | KeyChange::SetJson { name, .. } => name,
            _ => return Ok(Undo::Nothing),
        };
        let key = self.key(name)?;
        let mut items = key.items.clone();
        let undo = change_items(name, &mut items, change, id)?;
        // An empty text and an empty stream stay.
        let is_gone = items.is_empty() && items.kind() != KeyKind::Stream;
        if is_gone {
            return Ok(self.remove(name));
        }
        key.items = ordered(items);
        self.changed.insert(name.clone());
        Ok(undo)
    }

    fn key(&mut self, name: &KeyName) -> Result<&mut Key, Error> {
        self.keys.get_mut(name).ok_or_else(|| conflict(name))
    }

    fn check_free(&self, name: &KeyName) -> Result<(), Error> {
        if self.keys.contains_key(name) {
            return Err(taken(name));
        }
        Ok(())
    }

    fn create(&mut self, name: &KeyName, key: Key) -> Undo {
        self.keys.insert(name.clone(), key);
        self.changed.insert(name.clone());
        Undo::Change(KeyChange::Delete { name: name.clone() })
    }

    /// Deletes a key. The server can restore only a key as it was before all changes.
    fn remove(&mut self, name: &KeyName) -> Undo {
        let is_first = self.changed.insert(name.clone());
        match self.keys.remove(name) {
            Some(key) if is_first => {
                let end = key.expires_in.map(|time| time.as_millis() as u64);
                let dump = format!("{DUMP}{}", self.dumps.len());
                self.dumps.push(key);
                Undo::Change(KeyChange::Restore {
                    name: name.clone(),
                    dump: dump.into_bytes(),
                    expires_at: end.map(|end| NOW.unsigned_abs() * 1_000 + end),
                })
            }
            _ => Undo::Impossible,
        }
    }

    /// Creates the identifier of a stream entry. It is later than all entries of the shop.
    fn next_id(&mut self) -> String {
        self.next_entry += 1;
        format!("{}-0", NOW * 1_000 + self.next_entry)
    }
}

/// Changes the elements of a key. A value that differs from the one that the user saw is a
/// conflict, and a value of another type too.
fn change_items(
    name: &KeyName,
    items: &mut KeyItems,
    change: &KeyChange,
    id: String,
) -> Result<Undo, Error> {
    let key = || name.clone();
    let undo = match (change, items) {
        (KeyChange::SetText { before, after, .. }, KeyItems::Text(text)) if text == before => {
            text.clone_from(after);
            KeyChange::SetText {
                name: key(),
                before: after.clone(),
                after: before.clone(),
            }
        }
        (KeyChange::SetJson { before, after, .. }, KeyItems::Json(document))
            if document == before =>
        {
            document.clone_from(after);
            KeyChange::SetJson {
                name: key(),
                before: after.clone(),
                after: before.clone(),
            }
        }
        (
            KeyChange::SetField {
                field,
                before,
                after,
                ..
            },
            KeyItems::Hash(fields),
        ) => {
            let position = fields.iter().position(|(known, _)| known == field);
            if position.map(|position| &fields[position].1) != before.as_ref() {
                return Err(part_conflict("field", field, name));
            }
            match (position, after) {
                (Some(position), Some(after)) => fields[position].1.clone_from(after),
                (Some(position), None) => drop(fields.remove(position)),
                (None, Some(after)) => fields.push((field.clone(), after.clone())),
                (None, None) => return Ok(Undo::Nothing),
            }
            KeyChange::SetField {
                name: key(),
                field: field.clone(),
                before: after.clone(),
                after: before.clone(),
                source: after.as_ref().and(before.as_ref()).map(|_| field.clone()),
            }
        }
        (
            KeyChange::SetItem {
                index,
                before,
                after,
                ..
            },
            KeyItems::List(elements),
        ) => {
            let position = usize::try_from(*index).unwrap_or(usize::MAX);
            if elements.get(position) != Some(before) {
                return Err(part_conflict("element", index.to_string().as_bytes(), name));
            }
            if let Some(after) = after {
                elements[position].clone_from(after);
                KeyChange::SetItem {
                    name: key(),
                    index: *index,
                    before: after.clone(),
                    after: Some(before.clone()),
                }
            } else {
                elements.remove(position);
                // The server adds elements only at the start and at the end.
                if position != 0 && position != elements.len() {
                    return Ok(Undo::Impossible);
                }
                KeyChange::Push {
                    name: key(),
                    item: before.clone(),
                    is_first: position == 0,
                }
            }
        }
        (KeyChange::Push { item, is_first, .. }, KeyItems::List(elements)) => {
            let position = if *is_first { 0 } else { elements.len() };
            elements.insert(position, item.clone());
            KeyChange::SetItem {
                name: key(),
                index: position as u64,
                before: item.clone(),
                after: None,
            }
        }
        (
            KeyChange::SetMember {
                member, is_member, ..
            },
            KeyItems::Set(members),
        ) => {
            if members.contains(member) == *is_member {
                return Ok(Undo::Nothing);
            }
            if *is_member {
                members.push(member.clone());
            } else {
                members.retain(|known| known != member);
            }
            KeyChange::SetMember {
                name: key(),
                member: member.clone(),
                is_member: !is_member,
            }
        }
        (
            KeyChange::SetScore {
                member,
                before,
                after,
                ..
            },
            KeyItems::SortedSet(members),
        ) => {
            let position = members.iter().position(|(known, _)| known == member);
            let current = position.map(|position| members[position].1.clone());
            let read = |text: &Option<String>| text.as_deref().map(score).transpose();
            let after = read(after)?;
            if read(&current)? != read(before)? {
                return Err(part_conflict("element", member, name));
            }
            match (position, &after) {
                (Some(position), Some(after)) => members[position].1.clone_from(after),
                (Some(position), None) => drop(members.remove(position)),
                (None, Some(after)) => members.push((member.clone(), after.clone())),
                (None, None) => return Ok(Undo::Nothing),
            }
            KeyChange::SetScore {
                name: key(),
                member: member.clone(),
                before: after,
                after: current,
            }
        }
        (KeyChange::AddEntry { fields, .. }, KeyItems::Stream(entries)) => {
            let entry = yorozu_core::StreamEntry {
                id: id.clone(),
                fields: fields.clone(),
            };
            entries.insert(0, entry);
            KeyChange::RemoveEntry { name: key(), id }
        }
        (KeyChange::RemoveEntry { id, .. }, KeyItems::Stream(entries)) => {
            let Some(position) = entries.iter().position(|entry| entry.id == *id) else {
                return Err(part_conflict("entry", id.as_bytes(), name));
            };
            entries.remove(position);
            // The server accepts only entries that are newer than all earlier ones.
            return Ok(Undo::Impossible);
        }
        _ => return Err(conflict(name)),
    };
    Ok(Undo::Change(undo))
}
