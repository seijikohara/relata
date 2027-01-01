//! The changes of the keys of a key-value store.

use std::time::Duration;

use yorozu_core::{
    ChangeKind, ChangePlan, ChangeReport, Control, DataStore, Error, KeyChange, KeyItems, KeyName,
    Keys, Permit, Place,
};

use super::{
    Current, CurrentValue, Description, FieldChange, Subject,
    compare::{differences, text_change},
};
use crate::ui::data_tree::preview::{preview, shorten};

/// The names of the parts of a key. A failure shows the present value below the part with
/// the same name.
const VALUE: &str = "Value";
const MEMBER: &str = "Member";
const NAME: &str = "Name";
const ENTRY: &str = "Entry";
const EXPIRY: &str = "Expiry";
const TYPE: &str = "Type";

/// The number of requests that search for an element of a large value.
const READ_LIMIT: usize = 100;

/// Describes and applies the changes of the keys of a place.
#[derive(Clone, Debug)]
pub struct KeyChanges(pub Place);

fn keys(store: &DataStore) -> Result<&dyn Keys, Error> {
    let missing = || Error::NotPossible("This database has no keys.".to_owned());
    store.keys().ok_or_else(missing)
}

/// Returns the complete text of some bytes.
fn text(bytes: &[u8]) -> String {
    KeyName(bytes.to_vec()).to_string()
}

fn short(bytes: &[u8]) -> String {
    shorten(&text(bytes))
}

/// Writes the time until the end of a key with its two largest units, such as `1 h 30 min`.
pub fn period(time: Duration) -> String {
    let seconds = time.as_secs();
    if seconds == 0 {
        return crate::format::duration(time);
    }
    let units = [
        (seconds / 86_400, "d"),
        (seconds / 3_600 % 24, "h"),
        (seconds / 60 % 60, "min"),
        (seconds % 60, "s"),
    ];
    let first = units.iter().position(|(number, _)| *number > 0);
    let shown = units.iter().skip(first.unwrap_or_default()).take(2);
    let shown = shown.filter(|(number, _)| *number > 0);
    let parts: Vec<String> = shown
        .map(|(number, unit)| format!("{number} {unit}"))
        .collect();
    parts.join(" ")
}

fn expiry(time: Option<Duration>) -> String {
    time.map_or_else(
        || "The key stays".to_owned(),
        |time| format!("In {}", period(time)),
    )
}

fn pairs(pairs: &[(Vec<u8>, Vec<u8>)]) -> String {
    let pairs: Vec<String> = pairs
        .iter()
        .map(|(name, value)| format!("{}: {}", short(name), short(value)))
        .collect();
    shorten(&pairs.join(", "))
}

fn element(index: impl std::fmt::Display) -> String {
    format!("[{index}]")
}

fn score(member: &[u8]) -> String {
    format!("Score of {}", short(member))
}

/// Describes the difference between two optional texts.
fn change(name: String, before: Option<&[u8]>, after: Option<&[u8]>) -> FieldChange {
    match (before, after) {
        (Some(before), Some(after)) => text_change(name, &text(before), &text(after)),
        (before, after) => FieldChange {
            name,
            before: before.map(short),
            after: after.map(short),
        },
    }
}

/// Returns the elements of a new key.
fn elements(items: &KeyItems) -> Vec<FieldChange> {
    match items {
        KeyItems::Text(value) => vec![FieldChange::added(VALUE, short(value))],
        KeyItems::Json(value) => vec![FieldChange::added(VALUE, preview(value))],
        KeyItems::List(items) => {
            let items = items.iter().enumerate();
            items
                .map(|(index, item)| FieldChange::added(element(index), short(item)))
                .collect()
        }
        KeyItems::Set(items) => {
            let items = items.iter();
            items
                .map(|item| FieldChange::added(MEMBER, short(item)))
                .collect()
        }
        KeyItems::SortedSet(items) => {
            let items = items.iter();
            items
                .map(|(member, number)| FieldChange::added(score(member), number.clone()))
                .collect()
        }
        KeyItems::Hash(items) => {
            let items = items.iter();
            items
                .map(|(name, value)| FieldChange::added(short(name), short(value)))
                .collect()
        }
        KeyItems::Stream(entries) => {
            let entries = entries.iter();
            entries
                .map(|entry| FieldChange::added(ENTRY, pairs(&entry.fields)))
                .collect()
        }
        KeyItems::Unknown => Vec::new(),
    }
}

/// Returns the name of the key that a change concerns.
fn key(change: &KeyChange) -> &KeyName {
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

/// Returns the parts of the key that a change concerns.
fn parts(value: &KeyChange) -> Vec<FieldChange> {
    let part = match value {
        KeyChange::Create {
            items, expires_in, ..
        } => {
            let mut parts = vec![FieldChange::added(TYPE, items.kind().name())];
            if expires_in.is_some() {
                parts.push(FieldChange::added(EXPIRY, expiry(*expires_in)));
            }
            parts.extend(elements(items));
            return parts;
        }
        KeyChange::SetJson { before, after, .. } => return differences(before, after),
        KeyChange::Delete { .. } => return Vec::new(),
        KeyChange::SetText { before, after, .. } => {
            change(VALUE.to_owned(), Some(before), Some(after))
        }
        KeyChange::SetField {
            field,
            before,
            after,
            ..
        } => change(short(field), before.as_deref(), after.as_deref()),
        KeyChange::SetItem {
            index,
            before,
            after,
            ..
        } => change(element(index), Some(before), after.as_deref()),
        KeyChange::Push { item, is_first, .. } => {
            let name = if *is_first {
                "New first element"
            } else {
                "New last element"
            };
            FieldChange::added(name, short(item))
        }
        KeyChange::SetMember {
            member, is_member, ..
        } => {
            let (before, after) = if *is_member {
                (None, Some(member.as_slice()))
            } else {
                (Some(member.as_slice()), None)
            };
            change(MEMBER.to_owned(), before, after)
        }
        KeyChange::SetScore {
            member,
            before,
            after,
            ..
        } => FieldChange {
            name: score(member),
            before: before.clone(),
            after: after.clone(),
        },
        KeyChange::AddEntry { fields, .. } => FieldChange::added(ENTRY, pairs(fields)),
        KeyChange::RemoveEntry { id, .. } => FieldChange::removed(ENTRY, id.clone()),
        KeyChange::SetExpiry { expires_in, .. } => FieldChange::added(EXPIRY, expiry(*expires_in)),
        KeyChange::Rename { name, to } => change(NAME.to_owned(), Some(&name.0), Some(&to.0)),
        KeyChange::Restore { .. } => FieldChange::added(VALUE, "The value before the deletion"),
    };
    vec![part]
}

impl Subject for KeyChanges {
    type Change = KeyChange;

    fn place(&self) -> &Place {
        &self.0
    }

    /// The kind concerns the key. The removal of an element is therefore an update.
    fn describe(&self, change: &KeyChange) -> Description {
        Description {
            kind: match change {
                KeyChange::Create { .. } | KeyChange::Restore { .. } => ChangeKind::Insert,
                KeyChange::Delete { .. } => ChangeKind::Delete,
                _ => ChangeKind::Update,
            },
            title: shorten(&key(change).to_string()),
            fields: parts(change),
        }
    }

    fn targets(&self, change: &KeyChange) -> Vec<String> {
        let mut names = vec![key(change).to_string()];
        if let KeyChange::Rename { to, .. } = change {
            names.push(to.to_string());
        }
        names
    }

    fn plan(&self, store: &DataStore, changes: &[KeyChange]) -> Result<ChangePlan, Error> {
        Ok(keys(store)?.plan(changes))
    }

    fn apply(
        &self,
        store: &DataStore,
        changes: &[KeyChange],
        permit: Permit,
        control: &Control,
    ) -> Result<ChangeReport<KeyChange>, Error> {
        keys(store)?.apply(&self.0, changes, permit, control)
    }

    fn current(
        &self,
        store: &DataStore,
        change: &KeyChange,
        _is_refused: bool,
        control: &Control,
    ) -> Result<Option<Current>, Error> {
        if matches!(change, KeyChange::Create { .. } | KeyChange::Restore { .. }) {
            return Ok(None);
        }
        let (keys, mut after, mut offset) = (keys(store)?, None, 0);
        for _ in 0..READ_LIMIT {
            let content = keys.read(&self.0, key(change), after.as_ref(), control)?;
            let Some(content) = content else {
                // A key without its last element does not exist.
                return Ok(Some(Current::Missing));
            };
            let is_last = content.next.is_none();
            if let Some(values) = find(change, &content.items, offset, is_last) {
                return Ok(Some(Current::Values(values)));
            }
            offset += content.items.len();
            after = content.next;
        }
        let reason = "The value is too large for the search.";
        Err(Error::NotPossible(reason.to_owned()))
    }
}

/// Compares a part of the present value with the value that the user saw. Returns `None` if
/// the element can be in the next part. `offset` is the number of the earlier elements.
fn find(
    change: &KeyChange,
    items: &KeyItems,
    offset: usize,
    is_last: bool,
) -> Option<Vec<CurrentValue>> {
    // The first result is the present element, and the second one is the previous element.
    let (name, current, before) = match (change, items) {
        (KeyChange::SetText { before, .. }, KeyItems::Text(value)) => {
            (VALUE.to_owned(), Some(value.clone()), Some(before.clone()))
        }
        (KeyChange::SetJson { before, .. }, KeyItems::Json(value)) => {
            let differences = differences(before, value).into_iter();
            let values = differences.map(|difference| CurrentValue {
                name: difference.name,
                value: difference.after,
            });
            return Some(values.collect());
        }
        (KeyChange::SetField { field, before, .. }, KeyItems::Hash(pairs)) => {
            let value = pairs.iter().find(|(name, _)| name == field);
            let value = value.map(|(_, value)| value.clone());
            (short(field), value, before.clone())
        }
        (KeyChange::SetItem { index, before, .. }, KeyItems::List(items)) => {
            let index_here = usize::try_from(*index).ok()?.checked_sub(offset);
            let value = index_here.and_then(|index| items.get(index)).cloned();
            (element(index), value, Some(before.clone()))
        }
        (KeyChange::SetScore { member, before, .. }, KeyItems::SortedSet(items)) => {
            let value = items.iter().find(|(name, _)| name == member);
            let value = value.map(|(_, number)| number.clone().into_bytes());
            let before = before.clone().map(String::into_bytes);
            (score(member), value, before)
        }
        (
            KeyChange::SetMember {
                member, is_member, ..
            },
            KeyItems::Set(items),
        ) => {
            let value = items.contains(member).then(|| member.clone());
            let before = (!is_member).then(|| member.clone());
            (MEMBER.to_owned(), value, before)
        }
        (KeyChange::RemoveEntry { id, .. }, KeyItems::Stream(entries)) => {
            let id = id.clone().into_bytes();
            let value = entries.iter().any(|entry| entry.id.as_bytes() == id);
            (ENTRY.to_owned(), value.then(|| id.clone()), Some(id))
        }
        (
            KeyChange::Push { .. }
            | KeyChange::AddEntry { .. }
            | KeyChange::SetExpiry { .. }
            | KeyChange::Rename { .. }
            | KeyChange::Delete { .. },
            _,
        ) => return Some(Vec::new()),
        _ => {
            return Some(vec![CurrentValue {
                name: TYPE.to_owned(),
                value: Some(items.kind().name().to_owned()),
            }]);
        }
    };
    if current.is_none() && !is_last {
        return None;
    }
    if current == before {
        return Some(Vec::new());
    }
    let value = match (before, current) {
        (Some(before), Some(current)) => text_change("", &text(&before), &text(&current)).after,
        (_, current) => current.as_deref().map(short),
    };
    Some(vec![CurrentValue { name, value }])
}

#[cfg(test)]
mod tests {
    use yorozu_core::{Data, PlaceKind};

    use super::*;

    fn describe(change: &KeyChange) -> (ChangeKind, Vec<String>) {
        let place = Place::new(PlaceKind::KeySpace, ["0"]);
        let description = KeyChanges(place).describe(change);
        assert_eq!(description.title, "k");
        let write = |field: &FieldChange| {
            let text = |value: &Option<String>| value.clone().unwrap_or_else(|| "-".to_owned());
            format!(
                "{}: {} > {}",
                field.name,
                text(&field.before),
                text(&field.after)
            )
        };
        (
            description.kind,
            description.fields.iter().map(write).collect(),
        )
    }

    fn name() -> KeyName {
        KeyName::new("k")
    }

    #[test]
    fn a_period_has_two_units() {
        let texts = [0, 5, 60, 90, 3_600, 5_400, 90_061, 86_400 * 30];
        assert_eq!(
            texts.map(|seconds| period(Duration::from_secs(seconds))),
            [
                "<1 ms",
                "5 s",
                "1 min",
                "1 min 30 s",
                "1 h",
                "1 h 30 min",
                "1 d 1 h",
                "30 d"
            ]
        );
        assert_eq!(period(Duration::from_millis(250)), "250 ms");
    }

    #[test]
    fn a_new_key_shows_its_elements() {
        let pair = |name: &str, value: &str| (name.into(), value.into());
        let create = KeyChange::Create {
            name: name(),
            items: KeyItems::Hash(vec![pair("city", "Osaka"), pair("raw", "a\nb")]),
            expires_in: Some(Duration::from_secs(1_800)),
        };
        let expected = [
            "Type: - > Hash",
            "Expiry: - > In 30 min",
            "city: - > Osaka",
            "raw: - > a b",
        ];
        let expected = expected.map(str::to_owned).to_vec();
        assert_eq!(describe(&create), (ChangeKind::Insert, expected));
    }

    #[test]
    fn a_change_of_an_element_is_an_update_of_the_key() {
        let field = KeyChange::SetField {
            name: name(),
            field: b"city".into(),
            before: Some(b"Osaka".into()),
            after: None,
            renamed_from: None,
        };
        let item = KeyChange::SetItem {
            name: name(),
            index: 3,
            before: b"\xff".into(),
            after: Some(b"b".into()),
        };
        let member = KeyChange::SetMember {
            name: name(),
            member: b"m".into(),
            is_member: true,
        };
        let json = KeyChange::SetJson {
            name: name(),
            before: Data::parse("{a: [1, 2]}").unwrap(),
            after: Data::parse("{a: [1, 3]}").unwrap(),
        };
        let expiry = KeyChange::SetExpiry {
            name: name(),
            expires_in: None,
        };
        for (change, expected) in [
            (field, "city: Osaka > -"),
            (item, "[3]: \\xff > b"),
            (member, "Member: - > m"),
            (json, "a[1]: 2 > 3"),
            (expiry, "Expiry: - > The key stays"),
        ] {
            let expected = (ChangeKind::Update, vec![expected.to_owned()]);
            assert_eq!(describe(&change), expected);
        }
        let delete = KeyChange::Delete { name: name() };
        assert_eq!(describe(&delete), (ChangeKind::Delete, Vec::new()));
    }

    #[test]
    fn a_large_list_needs_the_part_with_the_element() {
        let change = KeyChange::SetItem {
            name: name(),
            index: 3,
            before: b"d".into(),
            after: None,
        };
        let items = KeyItems::List(vec![b"x".into(), b"y".into()]);
        assert_eq!(find(&change, &items, 0, false), None);
        let found = find(&change, &items, 2, false).unwrap();
        assert_eq!(found[0].value.as_deref(), Some("y"));
        let missing = find(&change, &items, 0, true).unwrap();
        assert_eq!(
            (missing[0].name.as_str(), &missing[0].value),
            ("[3]", &None)
        );
        // Another type of the value cannot contain the element.
        let other = find(&change, &KeyItems::Text(Vec::new()), 0, true).unwrap();
        assert_eq!(other[0].value.as_deref(), Some("Text"));
    }
}
