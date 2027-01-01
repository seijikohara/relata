//! Writes the commands of changes.

use std::{
    collections::{HashSet, hash_map::RandomState},
    hash::{BuildHasher as _, Hasher as _},
    sync::OnceLock,
    time::Duration,
};

use super::{KeyChange, check::normal, words::join};
use crate::{Data, KeyItems, KeyName, StreamEntry};

/// The words of a command.
pub(super) type Words = Vec<Vec<u8>>;

/// The identifier of an entry that the server chooses.
const NEXT_ENTRY: &str = "*";
const JSON_NOTE: &str = "Yorozu also sends JSON.GET, and PEXPIREAT if the key expires. The key \
                         keeps its expiry.";
const FIELD_NOTE: &str = "Yorozu also sends HPEXPIREAT for a field that expires. The field keeps \
                          its expiry.";

/// Writes the commands for changes, as the review shows them. The commands are one transaction,
/// and the console accepts them as one command.
///
/// Redis cannot remove a position of a list. `marker` replaces an element before its removal, so
/// no list can contain the text already.
pub fn write_changes(changes: &[KeyChange], marker: &str) -> Vec<String> {
    let mut texts = Vec::new();
    if !changes.is_empty() {
        let commands = changes.iter().flat_map(|change| commands(change, marker));
        let commands = commands.map(|words| join(words.iter().map(Vec::as_slice)));
        texts.push("MULTI".to_owned());
        texts.extend(commands);
        texts.push("EXEC".to_owned());
    }
    texts
}

/// Names the commands of the transaction that [`write_changes`] does not contain. The server
/// tells the expiry of a key and of a field directly before the transaction.
pub fn write_notes(changes: &[KeyChange]) -> Vec<String> {
    let mut notes = Vec::new();
    // A new key and a new field have no expiry of a field.
    let mut new_keys: HashSet<&KeyName> = HashSet::new();
    let mut new_fields: HashSet<(&KeyName, &[u8])> = HashSet::new();
    for change in changes {
        let note = match change {
            KeyChange::SetJson { .. } => Some(JSON_NOTE),
            KeyChange::SetField {
                name,
                field,
                before,
                after: Some(_),
                renamed_from,
            } => {
                // A value with an earlier name brings its expiry into a new field.
                if renamed_from.is_some() {
                    new_fields.remove(&(name, field));
                } else if before.is_none() {
                    new_fields.insert((name, field));
                }
                let is_new = new_keys.contains(name) || new_fields.contains(&(name, field));
                (!is_new).then_some(FIELD_NOTE)
            }
            KeyChange::Create { name, .. } => {
                new_keys.insert(name);
                None
            }
            // Another key can have the name after the change.
            KeyChange::Rename { name, to } => {
                for name in [name, to] {
                    new_keys.remove(name);
                    new_fields.retain(|(key, _)| *key != name);
                }
                None
            }
            KeyChange::Delete { name } | KeyChange::Restore { name, .. } => {
                new_keys.remove(name);
                new_fields.retain(|(key, _)| *key != name);
                None
            }
            _ => None,
        };
        notes.extend(note.filter(|note| !notes.contains(note)));
    }
    notes.into_iter().map(str::to_owned).collect()
}

/// Creates a command from texts and bytes.
macro_rules! words {
    ($($word:expr),+ $(,)?) => {
        vec![$(AsRef::<[u8]>::as_ref(&$word).to_vec()),+]
    };
}
pub(super) use words;

/// Returns the commands of a change. See [`write_changes`] for the marker.
pub(super) fn commands(change: &KeyChange, marker: &str) -> Vec<Words> {
    match change {
        KeyChange::Create {
            name,
            items,
            expires_in,
        } => create(&name.0, items, *expires_in),
        KeyChange::SetText { name, after, .. } => {
            vec![words!["SET", name.0, after, "KEEPTTL"]]
        }
        KeyChange::SetField {
            name,
            field,
            before,
            after,
            ..
        } => match (before, after) {
            (_, Some(after)) => vec![words!["HSET", name.0, field, after]],
            (Some(_), None) => vec![words!["HDEL", name.0, field]],
            (None, None) => Vec::new(),
        },
        KeyChange::SetItem {
            name, index, after, ..
        } => {
            let index = index.to_string();
            match after {
                Some(after) => vec![words!["LSET", name.0, index, after]],
                // The server has no command to remove a position.
                None => vec![
                    words!["LSET", name.0, index, marker],
                    words!["LREM", name.0, "1", marker],
                ],
            }
        }
        KeyChange::Push {
            name,
            item,
            is_first,
        } => {
            let command = if *is_first { "LPUSH" } else { "RPUSH" };
            vec![words![command, name.0, item]]
        }
        KeyChange::SetMember {
            name,
            member,
            is_member,
        } => {
            let command = if *is_member { "SADD" } else { "SREM" };
            vec![words![command, name.0, member]]
        }
        KeyChange::SetScore {
            name,
            member,
            before,
            after,
        } => match (before, after) {
            (_, Some(after)) => vec![words!["ZADD", name.0, normal(after), member]],
            (Some(_), None) => vec![words!["ZREM", name.0, member]],
            (None, None) => Vec::new(),
        },
        KeyChange::AddEntry { name, fields } => vec![entry(&name.0, NEXT_ENTRY, fields)],
        KeyChange::RemoveEntry { name, id } => vec![words!["XDEL", name.0, id]],
        KeyChange::SetJson { name, after, .. } => vec![json(&name.0, after)],
        KeyChange::SetExpiry { name, expires_in } => vec![match expires_in {
            Some(time) => expire(&name.0, *time),
            None => words!["PERSIST", name.0],
        }],
        KeyChange::Rename { name, to } => vec![words!["RENAMENX", name.0, to.0]],
        KeyChange::Delete { name } => vec![words!["UNLINK", name.0]],
        KeyChange::Restore {
            name,
            dump,
            expires_at,
        } => {
            let time = expires_at.unwrap_or_default().to_string();
            vec![words!["RESTORE", name.0, time, dump, "ABSTTL"]]
        }
    }
}

/// Returns the commands for a new key.
fn create(name: &[u8], items: &KeyItems, expires_in: Option<Duration>) -> Vec<Words> {
    let with = |command: &str, items: &mut dyn Iterator<Item = &Vec<u8>>| {
        let mut words = words![command, name];
        words.extend(items.cloned());
        words
    };
    let mut commands = match items {
        KeyItems::Text(text) => vec![words!["SET", name, text]],
        KeyItems::List(items) => vec![with("RPUSH", &mut items.iter())],
        KeyItems::Set(items) => vec![with("SADD", &mut items.iter())],
        KeyItems::Hash(fields) => {
            let mut words = fields.iter().flat_map(|(field, value)| [field, value]);
            vec![with("HSET", &mut words)]
        }
        KeyItems::SortedSet(members) => {
            let mut words = words!["ZADD", name];
            for (member, score) in members {
                words.push(normal(score).into_bytes());
                words.push(member.clone());
            }
            vec![words]
        }
        // The newest entry is the first one, but the server needs it at the end.
        KeyItems::Stream(entries) => entries
            .iter()
            .rev()
            .map(|StreamEntry { id, fields }| {
                let id = if id.is_empty() { NEXT_ENTRY } else { id };
                entry(name, id, fields)
            })
            .collect(),
        KeyItems::Json(document) => vec![json(name, document)],
        KeyItems::Unknown => Vec::new(),
    };
    commands.extend(expires_in.map(|time| expire(name, time)));
    commands
}

fn entry(name: &[u8], id: &str, fields: &[(Vec<u8>, Vec<u8>)]) -> Words {
    let mut words = words!["XADD", name, id];
    for (field, value) in fields {
        words.extend([field.clone(), value.clone()]);
    }
    words
}

fn json(name: &[u8], document: &Data) -> Words {
    words!["JSON.SET", name, "$", document.to_text()]
}

fn expire(name: &[u8], time: Duration) -> Words {
    words!["PEXPIRE", name, time.as_millis().to_string()]
}

/// Returns a text that no list contains. It replaces an element before its removal.
pub(super) fn marker() -> &'static str {
    static MARKER: OnceLock<String> = OnceLock::new();
    MARKER.get_or_init(|| {
        let random = || RandomState::new().build_hasher().finish();
        format!("yorozu:removed:{:016x}{:016x}", random(), random())
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::redis::words::split;

    fn name() -> KeyName {
        KeyName::new("a key")
    }

    fn texts(change: KeyChange) -> Vec<String> {
        let mut texts = write_changes(&[change], "marker");
        assert_eq!(texts.remove(0), "MULTI");
        assert_eq!(texts.pop().unwrap(), "EXEC");
        texts
    }

    #[test]
    fn a_change_of_a_text_keeps_the_expiry() {
        let change = KeyChange::SetText {
            name: name(),
            before: b"1".into(),
            after: b"\xff\n".into(),
        };
        assert_eq!(texts(change), [r#"SET "a key" "\xff\n" KEEPTTL"#]);
        assert_eq!(write_changes(&[], "marker"), [""; 0]);
    }

    #[test]
    fn the_notes_name_the_commands_that_depend_on_the_server() {
        let field = |field: &str, before: Option<&str>, after: Option<&str>| {
            let bytes = |text: Option<&str>| text.map(|text| text.as_bytes().to_vec());
            KeyChange::SetField {
                name: name(),
                field: field.into(),
                before: bytes(before),
                after: bytes(after),
                renamed_from: None,
            }
        };
        let json = || KeyChange::SetJson {
            name: name(),
            before: Data::Null,
            after: Data::integer(1),
        };
        let update = || field("a", Some("1"), Some("2"));
        assert_eq!(write_notes(&[update(), update()]), [FIELD_NOTE]);
        let both = [json(), update(), json()];
        assert_eq!(write_notes(&both), [JSON_NOTE, FIELD_NOTE]);
        // A new field, a removed field, and a new key have no expiry to keep.
        let new = [field("a", None, Some("1")), update()];
        assert_eq!(write_notes(&new), [""; 0]);
        assert_eq!(write_notes(&[field("a", Some("1"), None)]), [""; 0]);
        // A new name keeps the expiry of a field, also after another value got the earlier name.
        let rename = || KeyChange::SetField {
            name: name(),
            field: "b".into(),
            before: None,
            after: Some("1".into()),
            renamed_from: Some("a".into()),
        };
        assert_eq!(write_notes(&[rename()]), [FIELD_NOTE]);
        let new = [field("a", None, Some("1")), rename()];
        assert_eq!(write_notes(&new), [FIELD_NOTE]);
        let create = KeyChange::Create {
            name: name(),
            items: KeyItems::Hash(vec![("a".into(), "1".into())]),
            expires_in: None,
        };
        assert_eq!(write_notes(&[create.clone(), update()]), [""; 0]);
        // Another key gets the name of the new one.
        let renames = [
            create,
            KeyChange::Rename {
                name: name(),
                to: KeyName::new("b"),
            },
            KeyChange::Rename {
                name: KeyName::new("c"),
                to: name(),
            },
            update(),
        ];
        assert_eq!(write_notes(&renames), [FIELD_NOTE]);
    }

    #[test]
    fn a_new_key_has_its_elements_and_its_expiry() {
        let create = |items| {
            texts(KeyChange::Create {
                name: name(),
                items,
                expires_in: Some(Duration::from_secs(1)),
            })
        };
        let expire = r#"PEXPIRE "a key" 1000"#;
        let pair = (b"f".to_vec(), b"v".to_vec());
        for (items, command) in [
            (KeyItems::Text(Vec::new()), r#"SET "a key" """#),
            (
                KeyItems::List(vec![b"1".into(), b"2".into()]),
                r#"RPUSH "a key" 1 2"#,
            ),
            (KeyItems::Set(vec![b"1".into()]), r#"SADD "a key" 1"#),
            (KeyItems::Hash(vec![pair.clone()]), r#"HSET "a key" f v"#),
            (
                KeyItems::SortedSet(vec![(b"m".into(), "1.50".to_owned())]),
                r#"ZADD "a key" 1.5 m"#,
            ),
            (
                KeyItems::Json(Data::parse("{a: 1}").unwrap()),
                r#"JSON.SET "a key" $ "{\"a\": 1}""#,
            ),
        ] {
            assert_eq!(create(items), [command, expire]);
        }
        let entry = |id: &str| StreamEntry {
            id: id.to_owned(),
            fields: vec![pair.clone()],
        };
        assert_eq!(
            create(KeyItems::Stream(vec![entry(""), entry("5-1")])),
            [r#"XADD "a key" 5-1 f v"#, r#"XADD "a key" * f v"#, expire]
        );
    }

    #[test]
    fn an_element_in_the_middle_disappears() {
        let change = |after| KeyChange::SetItem {
            name: name(),
            index: 3,
            before: b"x".into(),
            after,
        };
        assert_eq!(texts(change(Some(b"y".into()))), [r#"LSET "a key" 3 y"#]);
        assert_eq!(
            texts(change(None)),
            [r#"LSET "a key" 3 marker"#, r#"LREM "a key" 1 marker"#]
        );
        // Every start of the app has another marker, and one start has only one.
        assert!(marker().starts_with("yorozu:removed:"));
        assert_eq!(marker(), marker());
    }

    #[test]
    fn every_change_of_an_element_has_a_command() {
        let (x, y) = (|| b"x".to_vec(), || b"y z".to_vec());
        let field = |before, after| KeyChange::SetField {
            name: name(),
            field: b"f".into(),
            before,
            after,
            renamed_from: None,
        };
        let push = |is_first| KeyChange::Push {
            name: name(),
            item: y(),
            is_first,
        };
        let member = |is_member| KeyChange::SetMember {
            name: name(),
            member: x(),
            is_member,
        };
        let score = |before: Option<&str>, after: Option<&str>| KeyChange::SetScore {
            name: name(),
            member: x(),
            before: before.map(str::to_owned),
            after: after.map(str::to_owned),
        };
        for (change, expected) in [
            (field(None, Some(y())), r#"HSET "a key" f "y z""#),
            (field(Some(x()), Some(y())), r#"HSET "a key" f "y z""#),
            (field(Some(x()), None), r#"HDEL "a key" f"#),
            (push(true), r#"LPUSH "a key" "y z""#),
            (push(false), r#"RPUSH "a key" "y z""#),
            (member(true), r#"SADD "a key" x"#),
            (member(false), r#"SREM "a key" x"#),
            (score(Some("1"), Some("2.50")), r#"ZADD "a key" 2.5 x"#),
            (score(None, Some("2")), r#"ZADD "a key" 2 x"#),
            (score(Some("1"), None), r#"ZREM "a key" x"#),
            (
                KeyChange::AddEntry {
                    name: name(),
                    fields: vec![(b"f".into(), y())],
                },
                r#"XADD "a key" * f "y z""#,
            ),
            (
                KeyChange::RemoveEntry {
                    name: name(),
                    id: "5-1".to_owned(),
                },
                r#"XDEL "a key" 5-1"#,
            ),
        ] {
            assert_eq!(texts(change), [expected]);
        }
        // A value that never existed needs no command.
        assert_eq!(texts(field(None, None)), [""; 0]);
        assert_eq!(texts(score(None, None)), [""; 0]);
    }

    #[test]
    fn every_change_of_a_key_has_a_command() {
        let expiry = |expires_in| KeyChange::SetExpiry {
            name: name(),
            expires_in,
        };
        let restore = |expires_at| KeyChange::Restore {
            name: name(),
            dump: b"\x00a".into(),
            expires_at,
        };
        for (change, expected) in [
            (
                KeyChange::SetJson {
                    name: name(),
                    before: Data::Null,
                    after: Data::parse("[1, {a: true}]").unwrap(),
                },
                r#"JSON.SET "a key" $ "[1, {\"a\": true}]""#,
            ),
            (
                expiry(Some(Duration::from_millis(1_500))),
                r#"PEXPIRE "a key" 1500"#,
            ),
            (expiry(None), r#"PERSIST "a key""#),
            (
                KeyChange::Rename {
                    name: name(),
                    to: KeyName::new("b"),
                },
                r#"RENAMENX "a key" b"#,
            ),
            (KeyChange::Delete { name: name() }, r#"UNLINK "a key""#),
            (restore(Some(5)), r#"RESTORE "a key" 5 "\x00a" ABSTTL"#),
            (restore(None), r#"RESTORE "a key" 0 "\x00a" ABSTTL"#),
        ] {
            assert_eq!(texts(change), [expected]);
        }
    }

    #[test]
    fn every_command_returns_from_its_text() {
        let dump: Vec<u8> = (0..=u8::MAX).collect();
        let change = KeyChange::Restore {
            name: KeyName(b"\x00\xfe'\"".to_vec()),
            dump: dump.clone(),
            expires_at: Some(5),
        };
        let commands = texts(change);
        let words = split(&commands[0]).unwrap();
        let values: Vec<&[u8]> = words.iter().map(|word| word.bytes.as_slice()).collect();
        assert_eq!(
            values,
            [
                b"RESTORE".as_slice(),
                b"\x00\xfe'\"",
                b"5",
                &dump,
                b"ABSTTL"
            ]
        );
    }
}
