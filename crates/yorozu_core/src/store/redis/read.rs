//! Reads the value of a key in parts.

use redis::{Cmd, Value};

use super::{
    KeyContent, KeyName, Mark,
    reply::{bytes, items, pairs, score, text},
    scan::{describe, type_name},
    wire::{Wire, command},
};
use crate::{Data, Error, KeyEntry, KeyItems, KeyKind, StreamEntry};

/// The number of bytes in a part of a text.
const TEXT_PART: u64 = 1024 * 1024;
/// The largest number of elements in a part.
const MAX_ITEMS: u64 = 500;
/// The memory that a part should need at most. Large elements give a smaller part.
const PART_MEMORY: u64 = 8 * 1024 * 1024;
/// The cursor before the first and after the last request.
const START: &str = "0";

/// Reads a part of the value of a key, or `None` if the key does not exist.
pub(super) async fn content(
    wire: &Wire,
    name: &KeyName,
    after: Option<&Mark>,
) -> Result<Option<KeyContent>, Error> {
    let Some(entry) = describe(wire, vec![name.clone()]).await?.pop() else {
        return Ok(None);
    };
    let position = match after {
        None => START,
        // The mark of another type shows that another user replaced the key.
        Some(mark) => match mark.0.split_once(' ') {
            Some((kind, position)) if Some(kind) == type_name(entry.kind) => position,
            _ => return Err(Error::Conflict(format!("the key {name}"))),
        },
    };
    let Some(request) = request(&entry, position) else {
        if entry.kind == KeyKind::Hidden {
            // The server explains why the user cannot read the key.
            wire.send(&command([b"TYPE".as_slice(), &name.0])).await?;
        }
        return Ok(Some(KeyContent {
            entry,
            items: KeyItems::Unknown,
            next: None,
        }));
    };
    let answer = wire.send(&request).await?;
    let (items, next) = part(&entry, position, answer)?;
    let next = next.zip(type_name(entry.kind));
    let next = next.map(|(position, kind)| Mark(format!("{kind} {position}")));
    Ok(Some(KeyContent { entry, items, next }))
}

/// Returns the number of elements for the next part.
fn part_size(entry: &KeyEntry) -> u64 {
    let average = match (entry.memory, entry.length) {
        (Some(memory), Some(length)) => memory / length.max(1),
        _ => 0,
    };
    (PART_MEMORY / average.max(1)).clamp(1, MAX_ITEMS)
}

/// Creates the request for a part. Returns `None` for an unknown type.
fn request(entry: &KeyEntry, position: &str) -> Option<Cmd> {
    let name = entry.name.0.as_slice();
    let count = part_size(entry);
    let start: u64 = position.parse().unwrap_or_default();
    // The commands count from 0, and the last position belongs to the range.
    let range = |size: u64| (start.to_string(), (start + size - 1).to_string());
    let scan = |scan: &str| {
        let count = count.to_string();
        command([
            scan.as_bytes(),
            name,
            position.as_bytes(),
            b"COUNT",
            count.as_bytes(),
        ])
    };
    Some(match entry.kind {
        KeyKind::Text => {
            let (first, last) = range(TEXT_PART);
            command([b"GETRANGE", name, first.as_bytes(), last.as_bytes()])
        }
        KeyKind::List => {
            let (first, last) = range(count);
            command([b"LRANGE", name, first.as_bytes(), last.as_bytes()])
        }
        KeyKind::SortedSet => {
            let (first, last) = range(count);
            let (first, last) = (first.as_bytes(), last.as_bytes());
            command([b"ZRANGE", name, first, last, b"WITHSCORES"])
        }
        KeyKind::Set => scan("SSCAN"),
        KeyKind::Hash => scan("HSCAN"),
        KeyKind::Stream => {
            let last = if position == START { "+" } else { position };
            let count = count.to_string();
            command([
                b"XREVRANGE",
                name,
                last.as_bytes(),
                b"-",
                b"COUNT",
                count.as_bytes(),
            ])
        }
        KeyKind::Json => command([b"JSON.GET", name]),
        KeyKind::Unknown(_) | KeyKind::Hidden => return None,
    })
}

/// Converts the answer for a part. Returns the elements and the next position.
fn part(
    entry: &KeyEntry,
    position: &str,
    answer: Value,
) -> Result<(KeyItems, Option<String>), Error> {
    let start: u64 = position.parse().unwrap_or_default();
    let following = |size: usize| {
        let next = start + u64::try_from(size).unwrap_or(u64::MAX);
        let has_more = size > 0 && entry.length.is_some_and(|length| next < length);
        has_more.then(|| next.to_string())
    };
    Ok(match entry.kind {
        KeyKind::Text => {
            let text = bytes(answer).unwrap_or_default();
            let next = following(text.len());
            (KeyItems::Text(text), next)
        }
        KeyKind::List => {
            let elements: Vec<Vec<u8>> = items(answer).into_iter().filter_map(bytes).collect();
            let next = following(elements.len());
            (KeyItems::List(elements), next)
        }
        KeyKind::SortedSet => {
            let elements = scores(answer);
            let next = following(elements.len());
            (KeyItems::SortedSet(elements), next)
        }
        KeyKind::Set => {
            let (next, elements) = scanned(answer);
            let elements = items(elements).into_iter().filter_map(bytes).collect();
            (KeyItems::Set(elements), next)
        }
        KeyKind::Hash => {
            let (next, elements) = scanned(answer);
            (KeyItems::Hash(pairs(elements)), next)
        }
        KeyKind::Stream => {
            let entries = entries(answer);
            let is_full = u64::try_from(entries.len()).is_ok_and(|size| size >= part_size(entry));
            let next = entries.last().filter(|_| is_full);
            let next = next.and_then(|entry| previous(&entry.id));
            (KeyItems::Stream(entries), next)
        }
        KeyKind::Json => (KeyItems::Json(document(&answer)?), None),
        KeyKind::Unknown(_) | KeyKind::Hidden => (KeyItems::Unknown, None),
    })
}

/// Reads the answer of a command such as `HSCAN`: the next cursor and the elements.
fn scanned(answer: Value) -> (Option<String>, Value) {
    let mut parts = items(answer).into_iter();
    let cursor = parts.next().as_ref().and_then(text);
    let elements = parts.next().unwrap_or_default();
    (cursor.filter(|cursor| cursor != START), elements)
}

/// Reads members with their numbers. RESP3 has a list for each member.
fn scores(answer: Value) -> Vec<(Vec<u8>, String)> {
    let mut parts = items(answer).into_iter().flat_map(|item| match item {
        Value::Array(pair) => pair,
        item => vec![item],
    });
    let mut elements = Vec::new();
    while let (Some(member), Some(number)) = (parts.next(), parts.next()) {
        if let (Some(member), Some(number)) = (bytes(member), number_of(&number)) {
            elements.push((member, score(number)));
        }
    }
    elements
}

/// Reads the number of a member.
pub(super) fn number_of(answer: &Value) -> Option<f64> {
    match answer {
        Value::Double(number) => Some(*number),
        answer => text(answer)?.parse().ok(),
    }
}

/// Reads the entries of a stream.
pub(super) fn entries(answer: Value) -> Vec<StreamEntry> {
    let entries = items(answer).into_iter().filter_map(|entry| {
        let mut parts = items(entry).into_iter();
        Some(StreamEntry {
            id: text(&parts.next()?)?,
            fields: pairs(parts.next()?),
        })
    });
    entries.collect()
}

/// Returns the largest identifier before another one. Redis 6.0 has no other way to
/// exclude the end of a range.
fn previous(id: &str) -> Option<String> {
    let (time, number) = id.split_once('-')?;
    let (time, number): (u64, u64) = (time.parse().ok()?, number.parse().ok()?);
    match number.checked_sub(1) {
        Some(number) => Some(format!("{time}-{number}")),
        None => Some(format!("{}-{}", time.checked_sub(1)?, u64::MAX)),
    }
}

/// Reads the answer of `JSON.GET`.
pub(super) fn document(answer: &Value) -> Result<Data, Error> {
    let text = text(answer).unwrap_or_default();
    Data::parse(&text).map_err(|problem| {
        Error::NotPossible(format!("Yorozu cannot read the JSON document: {problem}"))
    })
}

/// Reads the answer of `JSON.GET` before a change. The app replaces the bytes that are not
/// UTF-8, so a change would write other bytes.
///
/// # Errors
///
/// Returns [`Error::NotPossible`] if the document contains such bytes.
pub(super) fn exact_document(answer: &Value) -> Result<Data, Error> {
    if matches!(answer, Value::BulkString(bytes) if std::str::from_utf8(bytes).is_err()) {
        return Err(Error::NotPossible(
            "The document contains a text that is not UTF-8, and the change would damage the \
             text. Yorozu changed nothing."
                .to_owned(),
        ));
    }
    document(answer)
}

#[cfg(test)]
mod tests;
