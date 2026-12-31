//! Writes the commands of changes for the review. The rules are a part of `yorozu_core`,
//! but the crate does not export them.

use std::time::Duration;

use yorozu_core::{ChangePlan, KeyChange, KeyItems, StreamEntry};

use super::{super::words::quote, Pair};

/// Replaces an element before its removal, because Redis cannot remove a position.
const MARKER: &str = "yorozu:removed";
/// The identifier of an entry that the server chooses.
const NEXT_ENTRY: &str = "*";

pub fn plan(changes: &[KeyChange]) -> ChangePlan {
    let mut texts: Vec<String> = changes.iter().flat_map(commands).collect();
    if !texts.is_empty() {
        texts.insert(0, "MULTI".to_owned());
        texts.push("EXEC".to_owned());
    }
    ChangePlan {
        commands: texts,
        is_atomic: true,
    }
}

/// Writes a command. The name and the words can need quotation marks.
fn write<'a>(command: &str, name: &[u8], words: impl IntoIterator<Item = &'a [u8]>) -> String {
    let mut text = format!("{command} {}", quote(name));
    for word in words {
        text.push(' ');
        text += &quote(word);
    }
    text
}

fn commands(change: &KeyChange) -> Vec<String> {
    let text = match change {
        KeyChange::Create {
            name,
            items,
            expires_in,
        } => return create(&name.0, items, *expires_in),
        KeyChange::SetText { name, after, .. } => {
            write("SET", &name.0, [after.as_slice(), b"KEEPTTL"])
        }
        KeyChange::SetField {
            name,
            field,
            after: Some(after),
            ..
        } => write("HSET", &name.0, [field.as_slice(), after]),
        KeyChange::SetField { name, field, .. } => write("HDEL", &name.0, [field.as_slice()]),
        KeyChange::SetItem {
            name, index, after, ..
        } => {
            let index = index.to_string();
            let new = after.as_deref().unwrap_or(MARKER.as_bytes());
            let mut texts = vec![write("LSET", &name.0, [index.as_bytes(), new])];
            if after.is_none() {
                texts.push(write("LREM", &name.0, [b"1".as_slice(), MARKER.as_bytes()]));
            }
            return texts;
        }
        KeyChange::Push {
            name,
            item,
            is_first,
        } => {
            let command = if *is_first { "LPUSH" } else { "RPUSH" };
            write(command, &name.0, [item.as_slice()])
        }
        KeyChange::SetMember {
            name,
            member,
            is_member,
        } => {
            let command = if *is_member { "SADD" } else { "SREM" };
            write(command, &name.0, [member.as_slice()])
        }
        KeyChange::SetScore {
            name,
            member,
            after: Some(after),
            ..
        } => write("ZADD", &name.0, [after.as_bytes(), member]),
        KeyChange::SetScore { name, member, .. } => write("ZREM", &name.0, [member.as_slice()]),
        KeyChange::AddEntry { name, fields } => entry(&name.0, NEXT_ENTRY, fields),
        KeyChange::RemoveEntry { name, id } => write("XDEL", &name.0, [id.as_bytes()]),
        KeyChange::SetJson { name, after, .. } => {
            let after = after.to_text();
            write("JSON.SET", &name.0, [b"$".as_slice(), after.as_bytes()])
        }
        KeyChange::SetExpiry {
            name,
            expires_in: Some(time),
        } => expire(&name.0, *time),
        KeyChange::SetExpiry { name, .. } => write("PERSIST", &name.0, []),
        KeyChange::Rename { name, to } => write("RENAMENX", &name.0, [to.0.as_slice()]),
        KeyChange::Delete { name } => write("UNLINK", &name.0, []),
        KeyChange::Restore {
            name,
            dump,
            expires_at,
        } => {
            let time = expires_at.unwrap_or_default().to_string();
            write("RESTORE", &name.0, [time.as_bytes(), dump, b"ABSTTL"])
        }
    };
    vec![text]
}

/// Writes the commands for a new key.
fn create(name: &[u8], items: &KeyItems, expires_in: Option<Duration>) -> Vec<String> {
    let mut texts = match items {
        KeyItems::Text(text) => vec![write("SET", name, [text.as_slice()])],
        KeyItems::List(items) => vec![write("RPUSH", name, items.iter().map(Vec::as_slice))],
        KeyItems::Set(items) => vec![write("SADD", name, items.iter().map(Vec::as_slice))],
        KeyItems::Hash(fields) => vec![write("HSET", name, words(fields))],
        KeyItems::SortedSet(members) => {
            let words = members.iter();
            let words = words.flat_map(|(member, score)| [score.as_bytes(), member]);
            vec![write("ZADD", name, words)]
        }
        // The newest entry is the first one, but the server needs it at the end.
        KeyItems::Stream(entries) => entries
            .iter()
            .rev()
            .map(|StreamEntry { id, fields }| {
                entry(name, if id.is_empty() { NEXT_ENTRY } else { id }, fields)
            })
            .collect(),
        KeyItems::Json(document) => {
            let document = document.to_text();
            vec![write(
                "JSON.SET",
                name,
                [b"$".as_slice(), document.as_bytes()],
            )]
        }
        KeyItems::Unknown => Vec::new(),
    };
    texts.extend(expires_in.map(|time| expire(name, time)));
    texts
}

fn words(fields: &[Pair]) -> impl Iterator<Item = &[u8]> {
    let words = fields.iter();
    words.flat_map(|(name, value)| [name.as_slice(), value])
}

fn entry(name: &[u8], id: &str, fields: &[Pair]) -> String {
    write(
        "XADD",
        name,
        [id.as_bytes()].into_iter().chain(words(fields)),
    )
}

fn expire(name: &[u8], time: Duration) -> String {
    write("PEXPIRE", name, [time.as_millis().to_string().as_bytes()])
}
