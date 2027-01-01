//! The changes that the server does not have yet.

use std::{collections::HashSet, rc::Rc, time::Duration};

use yorozu_core::{KeyChange, KeyItems, KeyName, StreamEntry};

/// The number of steps that the user can undo.
const MAX_STEPS: usize = 100;

/// A list shares the changes with the earlier lists, because a value can be large.
type Changes = Vec<Rc<KeyChange>>;

/// The list before or after a step.
#[derive(Debug)]
struct State {
    changes: Changes,
    is_unclear: bool,
}

/// Collects the changes of the keys of a database.
#[derive(Debug, Default)]
pub struct Pending {
    changes: Changes,
    earlier: Vec<State>,
    /// The lists that an undone step had.
    later: Vec<State>,
    /// Whether the server possibly has the changes, because it did not answer.
    is_unclear: bool,
}

/// Returns the name of the key before the change.
pub fn key_of(change: &KeyChange) -> &KeyName {
    match change {
        KeyChange::Create { name, .. }
        | KeyChange::SetText { name, .. }
        | KeyChange::SetField { name, .. }
        | KeyChange::SetItem { name, .. }
        | KeyChange::Push { name, .. }
        | KeyChange::SetMember { name, .. }
        | KeyChange::SetScore { name, .. }
        | KeyChange::AddEntry { name, .. }
        | KeyChange::RemoveEntry { name, .. }
        | KeyChange::SetJson { name, .. }
        | KeyChange::SetExpiry { name, .. }
        | KeyChange::Rename { name, .. }
        | KeyChange::Delete { name }
        | KeyChange::Restore { name, .. } => name,
    }
}

/// Returns whether the key is the same after the change.
fn is_useless(change: &KeyChange) -> bool {
    match change {
        KeyChange::SetText { before, after, .. } => before == after,
        KeyChange::SetField {
            before,
            after,
            renamed_from,
            ..
        } => before == after && renamed_from.is_none(),
        KeyChange::SetItem { before, after, .. } => after.as_ref() == Some(before),
        KeyChange::SetScore { before, after, .. } => before == after,
        KeyChange::SetJson { before, after, .. } => before == after,
        KeyChange::Rename { name, to } => name == to,
        _ => false,
    }
}

/// Combines two changes of the same part of a key. The result keeps the value that the user
/// read. Returns `None` if the changes concern different parts.
fn merge(old: &KeyChange, new: &KeyChange) -> Option<KeyChange> {
    let mut merged = new.clone();
    match (old, &mut merged) {
        (KeyChange::SetText { before: first, .. }, KeyChange::SetText { before, .. }) => {
            before.clone_from(first);
        }
        (KeyChange::SetJson { before: first, .. }, KeyChange::SetJson { before, .. }) => {
            before.clone_from(first);
        }
        (
            KeyChange::SetField {
                field: old,
                before: first,
                renamed_from: source,
                ..
            },
            KeyChange::SetField {
                field,
                before,
                after,
                renamed_from,
                ..
            },
        ) if old == field => {
            before.clone_from(first);
            if renamed_from.is_none() && after.is_some() {
                renamed_from.clone_from(source);
            }
        }
        (
            KeyChange::SetItem {
                index: old,
                before: first,
                ..
            },
            KeyChange::SetItem { index, before, .. },
        ) if old == index => before.clone_from(first),
        (
            KeyChange::SetScore {
                member: old,
                before: first,
                ..
            },
            KeyChange::SetScore { member, before, .. },
        ) if old == member => before.clone_from(first),
        (KeyChange::RemoveEntry { id: old, .. }, KeyChange::RemoveEntry { id, .. })
            if old == id => {}
        (KeyChange::SetExpiry { .. }, KeyChange::SetExpiry { .. })
        | (KeyChange::Rename { .. }, KeyChange::Rename { .. }) => {}
        _ => return None,
    }
    Some(merged)
}

/// Replaces the earlier name of a field with the name on the server, because the user can
/// change a name several times. `list` contains the changes before the new name.
fn find_source(list: &Changes, change: &mut KeyChange) {
    let KeyChange::SetField {
        name,
        field,
        renamed_from,
        ..
    } = change
    else {
        return;
    };
    let Some(source) = renamed_from.take() else {
        return;
    };
    let origin = list.iter().find_map(|other| match &**other {
        KeyChange::SetField {
            name: key,
            field,
            before,
            renamed_from,
            ..
        } if key == name && *field == source => Some((before.is_some(), renamed_from.clone())),
        _ => None,
    });
    *renamed_from = match origin {
        Some((_, Some(origin))) => Some(origin),
        // The server does not have the field.
        Some((false, None)) => None,
        _ => Some(source),
    };
    // The user can also return to the first name.
    renamed_from.take_if(|source| source == field);
}

/// Separates the other fields from a field that stays. A value with a new name then is another
/// value, without the expiry of the field.
fn separate(list: &mut Changes, key: &KeyName, source: &[u8]) {
    for change in list.iter_mut().filter(|change| key_of(change) == key) {
        if matches!(&**change, KeyChange::SetField { renamed_from: Some(name), .. } if name == source)
            && let KeyChange::SetField { renamed_from, .. } = Rc::make_mut(change)
        {
            *renamed_from = None;
        }
    }
}

/// Returns the position among the changes of a key. The changes of a list need the
/// positions that the user saw, and the server deletes a key without elements.
fn rank(change: &KeyChange) -> (u8, u64) {
    match change {
        KeyChange::SetItem {
            index, after: None, ..
        } => (1, u64::MAX - index),
        KeyChange::SetField { after: None, .. }
        | KeyChange::SetScore { after: None, .. }
        | KeyChange::SetMember {
            is_member: false, ..
        }
        | KeyChange::RemoveEntry { .. } => (1, 0),
        KeyChange::Push { is_first: true, .. } => (2, 0),
        KeyChange::SetExpiry { .. } => (3, 0),
        KeyChange::Rename { .. } => (4, 0),
        _ => (0, 0),
    }
}

/// Puts a new first element in the place of the element at the start, if the changes delete
/// every element from the start. The list then never becomes empty, because the server deletes
/// an empty list with the time of the key. The elements get the order that the user saw.
/// `changes` has the order for the server.
fn keep_list(changes: &mut Changes, name: &KeyName) {
    let (mut deleted, mut added) = (Vec::new(), None);
    for (at, change) in changes.iter().enumerate() {
        if key_of(change) != name {
            continue;
        }
        match &**change {
            KeyChange::SetItem {
                index, after: None, ..
            } => deleted.push((at, *index)),
            // The element at the end keeps the list.
            KeyChange::Push {
                is_first: false, ..
            } => return,
            KeyChange::Push { item, .. } if added.is_none() => added = Some((at, item.clone())),
            _ => {}
        }
    }
    // The last positions come first, and each position occurs once.
    let count = deleted.len() as u64;
    let is_complete = deleted.first().is_some_and(|(_, last)| *last + 1 == count);
    let start = deleted.last().filter(|_| is_complete);
    if let (Some((start, _)), Some((added, item))) = (start, added)
        && let KeyChange::SetItem { after, .. } = Rc::make_mut(&mut changes[*start])
    {
        *after = Some(item);
        changes.remove(added);
    }
}

/// Puts a named value or a number in the place of the earlier one with the same name.
fn set<T>(items: &mut Vec<(Vec<u8>, T)>, name: Vec<u8>, value: Option<T>) {
    let position = items.iter().position(|(other, _)| *other == name);
    match (position, value) {
        (Some(position), Some(value)) => items[position].1 = value,
        (Some(position), None) => {
            items.remove(position);
        }
        (None, Some(value)) => items.push((name, value)),
        (None, None) => {}
    }
}

/// Changes the elements of a new key.
fn update(items: &mut KeyItems, change: KeyChange) {
    match (items, change) {
        (KeyItems::Text(text), KeyChange::SetText { after, .. }) => *text = after,
        (KeyItems::Json(document), KeyChange::SetJson { after, .. }) => *document = after,
        (KeyItems::Hash(items), KeyChange::SetField { field, after, .. }) => {
            set(items, field, after);
        }
        (KeyItems::SortedSet(items), KeyChange::SetScore { member, after, .. }) => {
            set(items, member, after);
        }
        (KeyItems::List(items), KeyChange::SetItem { index, after, .. }) => {
            let index = usize::try_from(index).unwrap_or(usize::MAX);
            match (items.get_mut(index), after) {
                (Some(item), Some(after)) => *item = after,
                (Some(_), None) => {
                    items.remove(index);
                }
                (None, _) => {}
            }
        }
        (KeyItems::List(items), KeyChange::Push { item, is_first, .. }) => {
            let position = if is_first { 0 } else { items.len() };
            items.insert(position, item);
        }
        (
            KeyItems::Set(items),
            KeyChange::SetMember {
                member, is_member, ..
            },
        ) => {
            items.retain(|item| is_member || *item != member);
            if is_member && !items.contains(&member) {
                items.push(member);
            }
        }
        (KeyItems::Stream(entries), KeyChange::AddEntry { fields, .. }) => {
            // The server assigns the identifier.
            let id = String::new();
            entries.insert(0, StreamEntry { id, fields });
        }
        _ => {}
    }
}

impl Pending {
    /// Returns whether the server has everything.
    pub fn is_empty(&self) -> bool {
        self.changes.is_empty()
    }

    /// Remembers that the server possibly has the changes. The other lists can contain some of
    /// them.
    pub fn doubt(&mut self) {
        self.is_unclear = true;
        for state in self.earlier.iter_mut().chain(&mut self.later) {
            state.is_unclear = true;
        }
    }

    /// Explains whether the database has the changes.
    pub fn explain(&self) -> &'static str {
        if self.is_unclear {
            "The database possibly has them already."
        } else {
            "The database does not have them yet."
        }
    }

    /// Returns the number of changes for the server.
    pub fn len(&self) -> usize {
        self.sorted().len()
    }

    /// Adds a change as one step.
    pub fn add(&mut self, change: KeyChange) {
        self.add_all([change]);
    }

    /// Adds several changes as one step.
    pub fn add_all(&mut self, changes: impl IntoIterator<Item = KeyChange>) {
        self.step(|list| {
            let mut names: HashSet<KeyName> =
                list.iter().map(|change| key_of(change).clone()).collect();
            // The first change of a new name removes the earlier name.
            let earlier = list.clone();
            for mut change in changes {
                find_source(&earlier, &mut change);
                if let KeyChange::Rename { to, .. } = &change {
                    names.insert(to.clone());
                }
                if names.insert(key_of(&change).clone()) {
                    if !is_useless(&change) {
                        list.push(Rc::new(change));
                    }
                } else {
                    combine(list, change);
                }
            }
        });
    }

    /// Replaces or removes an added element. The position is one of [`Pending::of`].
    pub fn replace_added(&mut self, position: usize, change: Option<KeyChange>) {
        self.step(|list| match change {
            Some(change) => list[position] = Rc::new(change),
            None => {
                list.remove(position);
            }
        });
    }

    /// Removes an entry of a new stream. The entry has no identifier yet.
    pub fn remove_created_entry(&mut self, name: &KeyName, index: usize) {
        self.step(|list| {
            for change in list.iter_mut().filter(|change| key_of(change) == name) {
                if let KeyChange::Create {
                    items: KeyItems::Stream(entries),
                    ..
                } = Rc::make_mut(change)
                    && index < entries.len()
                {
                    entries.remove(index);
                }
            }
        });
    }

    /// Withdraws the deletion of a key.
    pub fn keep(&mut self, name: &KeyName) {
        self.withdraw(name, |change| matches!(change, KeyChange::Delete { .. }));
    }

    /// Withdraws the change of the time.
    pub fn keep_expiry(&mut self, name: &KeyName) {
        self.withdraw(name, |change| matches!(change, KeyChange::SetExpiry { .. }));
    }

    /// Withdraws the removal of an entry of a stream.
    pub fn keep_entry(&mut self, name: &KeyName, id: &str) {
        self.step(|list| {
            list.retain(|change| {
                key_of(change) != name
                    || !matches!(&**change, KeyChange::RemoveEntry { id: other, .. } if other == id)
            });
        });
    }

    /// Performs several changes as one step.
    pub fn together(&mut self, change: impl FnOnce(&mut Self)) {
        let mut group = Self {
            changes: self.changes.clone(),
            ..Self::default()
        };
        change(&mut group);
        self.step(|list| *list = group.changes);
    }

    fn withdraw(&mut self, name: &KeyName, is_wrong: fn(&KeyChange) -> bool) {
        self.step(|list| list.retain(|change| key_of(change) != name || !is_wrong(change)));
    }

    /// Removes all changes as one step.
    pub fn discard(&mut self) {
        self.step(Vec::clear);
    }

    fn step(&mut self, change: impl FnOnce(&mut Changes)) {
        let earlier = State {
            changes: self.changes.clone(),
            is_unclear: self.is_unclear,
        };
        change(&mut self.changes);
        if earlier.changes == self.changes {
            return;
        }
        if earlier.changes.is_empty() {
            // The server never received the first change of a new list.
            self.is_unclear = false;
        }
        self.later.clear();
        self.earlier.push(earlier);
        if self.earlier.len() > MAX_STEPS {
            self.earlier.remove(0);
        }
    }

    /// Goes to a list, and returns the present one.
    fn replace(&mut self, state: State) -> State {
        State {
            changes: std::mem::replace(&mut self.changes, state.changes),
            is_unclear: std::mem::replace(&mut self.is_unclear, state.is_unclear),
        }
    }

    /// Withdraws the latest step. Returns whether the step exists.
    pub fn undo(&mut self) -> bool {
        let Some(earlier) = self.earlier.pop() else {
            return false;
        };
        let present = self.replace(earlier);
        self.later.push(present);
        true
    }

    /// Performs the latest undone step again. Returns whether the step exists.
    pub fn redo(&mut self) -> bool {
        let Some(later) = self.later.pop() else {
            return false;
        };
        let present = self.replace(later);
        self.earlier.push(present);
        true
    }

    /// Returns the changes in the order for the server.
    pub fn ordered(&self) -> Vec<KeyChange> {
        let ordered = self.sorted().into_iter();
        ordered.map(|change| (*change).clone()).collect()
    }

    /// Keeps the order of the keys, because no change needs another key.
    fn sorted(&self) -> Changes {
        let mut positions = std::collections::HashMap::new();
        for change in &self.changes {
            let next = positions.len();
            positions.entry(key_of(change)).or_insert(next);
        }
        let mut changes = self.changes.clone();
        changes.sort_by_key(|change| (positions[key_of(change)], rank(change)));
        let lists = self.changes.iter().filter_map(|change| match &**change {
            KeyChange::Push { name, .. } => Some(name),
            _ => None,
        });
        for name in lists.collect::<HashSet<_>>() {
            keep_list(&mut changes, name);
        }
        changes
    }

    /// Removes the first changes of [`Pending::ordered`], because the server has them. The
    /// user cannot go back to a list with one of the changes.
    pub fn applied(&mut self, count: usize) {
        self.is_unclear = false;
        self.changes = self.sorted().into_iter().skip(count).collect();
        self.earlier.clear();
        self.later.clear();
    }

    /// Returns the changes of a key with their positions.
    pub fn of(&self, name: &KeyName) -> impl Iterator<Item = (usize, &KeyChange)> {
        let changes = self.changes.iter().map(|change| &**change).enumerate();
        changes.filter(move |(_, change)| key_of(change) == name)
    }

    /// Returns all changes.
    pub fn iter(&self) -> impl Iterator<Item = &KeyChange> {
        self.changes.iter().map(|change| &**change)
    }

    pub fn is_deleted(&self, name: &KeyName) -> bool {
        self.of(name)
            .any(|(_, change)| matches!(change, KeyChange::Delete { .. }))
    }

    /// Returns the elements and the time of a new key.
    pub fn created(&self, name: &KeyName) -> Option<(&KeyItems, Option<Duration>)> {
        self.of(name).find_map(|(_, change)| match change {
            KeyChange::Create {
                items, expires_in, ..
            } => Some((items, *expires_in)),
            _ => None,
        })
    }

    /// Returns the new time of a key that the server has.
    pub fn expiry(&self, name: &KeyName) -> Option<Option<Duration>> {
        self.of(name).find_map(|(_, change)| match change {
            KeyChange::SetExpiry { expires_in, .. } => Some(*expires_in),
            _ => None,
        })
    }

    /// Returns the new name of a key that the server has.
    pub fn new_name(&self, name: &KeyName) -> Option<&KeyName> {
        self.of(name).find_map(|(_, change)| match change {
            KeyChange::Rename { to, .. } => Some(to),
            _ => None,
        })
    }

    /// Returns whether a change concerns the name. Another key cannot get the name then.
    pub fn uses(&self, name: &KeyName) -> bool {
        self.iter().any(|change| {
            key_of(change) == name || matches!(change, KeyChange::Rename { to, .. } if to == name)
        })
    }
}

/// Adds a change of a key that has other changes.
fn combine(list: &mut Changes, change: KeyChange) {
    let name = key_of(&change).clone();
    let is_of_key = |other: &Rc<KeyChange>| *key_of(other) == name;
    let created = list
        .iter_mut()
        .find(|other| is_of_key(other) && matches!(***other, KeyChange::Create { .. }));
    if let Some(created) = created {
        if matches!(change, KeyChange::Delete { .. }) {
            list.retain(|other| !is_of_key(other));
        } else if let KeyChange::Create {
            name,
            items,
            expires_in,
        } = Rc::make_mut(created)
        {
            match change {
                KeyChange::Rename { to, .. } => *name = to,
                KeyChange::SetExpiry {
                    expires_in: time, ..
                } => *expires_in = time,
                change => update(items, change),
            }
        }
        return;
    }
    match &change {
        KeyChange::Delete { .. } => list.retain(|other| !is_of_key(other)),
        KeyChange::SetMember {
            member, is_member, ..
        } => {
            let same = list.iter().position(|other| {
                is_of_key(other)
                    && matches!(&**other, KeyChange::SetMember { member: old, .. } if old == member)
            });
            if let Some(position) = same {
                let KeyChange::SetMember { is_member: old, .. } = &*list[position] else {
                    return;
                };
                // The second change returns to the elements of the server.
                if old != is_member {
                    list.remove(position);
                }
                return;
            }
        }
        _ => {}
    }
    let mut others = list
        .iter()
        .enumerate()
        .filter(|(_, other)| is_of_key(other));
    let merged = others.find_map(|(at, other)| Some((at, merge(other, &change)?)));
    match merged {
        Some((position, merged)) if is_useless(&merged) => {
            list.remove(position);
            if let KeyChange::SetField { field, .. } = &merged {
                separate(list, &name, field);
            }
        }
        Some((position, merged)) => list[position] = Rc::new(merged),
        None if is_useless(&change) => {}
        None => list.push(Rc::new(change)),
    }
}

#[cfg(test)]
mod tests;
