//! Finds keys, and describes them.

use std::{
    collections::HashSet,
    time::{Duration, Instant},
};

use redis::{Cmd, Value};

use super::{
    KeyName, KeyPage, KeyQuery, Mark, has_code,
    reply::{bytes, items, natural, text},
    wire::{Wire, command, convert},
};
use crate::{Error, KeyEntry, KeyKind, TypeName};

/// The largest number of keys that the server examines for one request. The other users
/// wait during a request.
const MAX_STEP: usize = 1_000;
const MIN_STEP: usize = 10;
/// The number of keys and the time after which a page ends even without a result. The
/// user then sees the progress, and can continue.
const MAX_EXAMINED: u64 = 100_000;
const MAX_TIME: Duration = Duration::from_secs(2);
/// The number of elements that the server measures to estimate the memory of a key.
const SAMPLES: &str = "5";
/// The cursor of `SCAN` before the first and after the last request.
const START: &str = "0";
/// The code for a key that the user cannot read.
const NO_PERMISSION: &str = "NOPERM";

/// Reads the next page of the keys.
pub(super) async fn page(
    wire: &Wire,
    query: &KeyQuery,
    after: Option<&Mark>,
) -> Result<KeyPage, Error> {
    if is_name(&query.pattern) {
        let name = KeyName::new(query.pattern.as_str());
        let mut entries = describe(wire, vec![name]).await?;
        entries.retain(|entry| fits(query, entry));
        return Ok(KeyPage {
            entries,
            next: None,
            examined: 1,
        });
    }
    let mut cursor = after.map_or(START, |mark| mark.0.as_str()).to_owned();
    if cursor.parse::<u64>().is_err() {
        return Err(Error::NotPossible(
            "The list of the keys has another form. Read the keys again.".to_owned(),
        ));
    }
    let size = wire.request(&command(["DBSIZE"])).await?;
    let size = natural(&size);
    let start = Instant::now();
    let mut names = HashSet::new();
    let mut entries: Vec<KeyEntry> = Vec::new();
    let mut examined = 0;
    loop {
        let step = step(query, entries.len());
        let (next, found) = scan(wire, &cursor, query, step).await?;
        examined += u64::try_from(step).unwrap_or(u64::MAX);
        cursor = next;
        // The server can return a key twice.
        let new = found.into_iter().filter(|name| names.insert(name.clone()));
        let described = describe(wire, new.collect()).await?;
        entries.extend(described.into_iter().filter(|entry| fits(query, entry)));
        let is_full = entries.len() >= query.page_size
            || examined >= MAX_EXAMINED
            || start.elapsed() >= MAX_TIME;
        if cursor == START || is_full {
            return Ok(KeyPage {
                entries,
                next: (cursor != START).then_some(Mark(cursor)),
                examined: size.map_or(examined, |size| examined.min(size)),
            });
        }
    }
}

/// Returns whether the pattern is the name of one key.
fn is_name(pattern: &str) -> bool {
    !pattern.is_empty() && !pattern.contains(['*', '?', '['])
}

/// Returns whether a key has the type of the query. The server has no filter for the types
/// that Yorozu does not know.
fn fits(query: &KeyQuery, entry: &KeyEntry) -> bool {
    query.kind.is_none_or(|kind| kind == entry.kind)
}

/// Returns the number of keys for the next request. Every examined key is a result if the
/// query has no filter.
fn step(query: &KeyQuery, found: usize) -> usize {
    if query.pattern.is_empty() && query.kind.is_none() {
        query
            .page_size
            .saturating_sub(found)
            .clamp(MIN_STEP, MAX_STEP)
    } else {
        MAX_STEP
    }
}

/// Performs one request. Returns the next cursor and the names.
async fn scan(
    wire: &Wire,
    cursor: &str,
    query: &KeyQuery,
    step: usize,
) -> Result<(String, Vec<KeyName>), Error> {
    let mut request = command(["SCAN", cursor, "COUNT", &step.to_string()]);
    if !query.pattern.is_empty() {
        request.arg("MATCH").arg(&query.pattern);
    }
    if let Some(name) = query.kind.and_then(type_name) {
        request.arg("TYPE").arg(name);
    }
    let mut answer = items(wire.send(&request).await?).into_iter();
    let cursor = answer.next().as_ref().and_then(text);
    let names = answer.next().map(items).unwrap_or_default();
    Ok((
        cursor.unwrap_or_else(|| START.to_owned()),
        names.into_iter().filter_map(bytes).map(KeyName).collect(),
    ))
}

/// Reads the names of a sample.
pub(super) async fn sample(wire: &Wire, limit: usize) -> Result<Vec<KeyName>, Error> {
    let query = KeyQuery {
        pattern: String::new(),
        kind: None,
        page_size: limit,
    };
    let mut cursor = START.to_owned();
    let mut names = HashSet::new();
    let start = Instant::now();
    loop {
        let step = step(&query, names.len());
        let (next, found) = scan(wire, &cursor, &query, step).await?;
        names.extend(found);
        cursor = next;
        if cursor == START || names.len() >= limit || start.elapsed() >= MAX_TIME {
            return Ok(names.into_iter().take(limit).collect());
        }
    }
}

/// Describes keys. The result does not contain the keys that do not exist any more. A key
/// that the user cannot read has the type [`KeyKind::Hidden`].
pub(super) async fn describe(wire: &Wire, names: Vec<KeyName>) -> Result<Vec<KeyEntry>, Error> {
    let requests: Vec<Cmd> = names
        .iter()
        .flat_map(|KeyName(name)| {
            [
                command([b"TYPE".as_slice(), name]),
                command([b"PTTL".as_slice(), name]),
                command([
                    b"MEMORY".as_slice(),
                    b"USAGE",
                    name,
                    b"SAMPLES",
                    SAMPLES.as_bytes(),
                ]),
            ]
        })
        .collect();
    let answers = wire.requests(&requests).await?;
    let mut entries = Vec::with_capacity(names.len());
    for (name, answers) in names.into_iter().zip(answers.as_chunks::<3>().0) {
        let kind = match &answers[0] {
            answer if has_code(answer, NO_PERMISSION) => KeyKind::Hidden,
            Value::ServerError(error) => return Err(convert(error)),
            answer => match kind(&text(answer).unwrap_or_default()) {
                Some(kind) => kind,
                None => continue,
            },
        };
        // A negative number means that the key stays.
        let time = natural(&answers[1]);
        entries.push(KeyEntry {
            name,
            kind,
            expires_in: time.map(Duration::from_millis),
            length: None,
            memory: natural(&answers[2]),
        });
    }
    add_lengths(wire, &mut entries).await?;
    Ok(entries)
}

async fn add_lengths(wire: &Wire, entries: &mut [KeyEntry]) -> Result<(), Error> {
    let mut measured: Vec<(&mut KeyEntry, &str)> = entries
        .iter_mut()
        .filter_map(|entry| {
            let name = length_command(entry.kind)?;
            Some((entry, name))
        })
        .collect();
    let requests: Vec<Cmd> = measured
        .iter()
        .map(|(entry, name)| command([name.as_bytes(), &entry.name.0]))
        .collect();
    let answers = wire.requests(&requests).await?;
    for ((entry, _), answer) in measured.iter_mut().zip(&answers) {
        entry.length = natural(answer);
    }
    Ok(())
}

/// Returns the command that counts the bytes or the elements.
pub(super) fn length_command(kind: KeyKind) -> Option<&'static str> {
    match kind {
        KeyKind::Text => Some("STRLEN"),
        KeyKind::List => Some("LLEN"),
        KeyKind::Set => Some("SCARD"),
        KeyKind::SortedSet => Some("ZCARD"),
        KeyKind::Hash => Some("HLEN"),
        KeyKind::Stream => Some("XLEN"),
        KeyKind::Json | KeyKind::Unknown(_) | KeyKind::Hidden => None,
    }
}

/// Returns the name of a type on the server.
pub(super) fn type_name(kind: KeyKind) -> Option<&'static str> {
    match kind {
        KeyKind::Text => Some("string"),
        KeyKind::List => Some("list"),
        KeyKind::Set => Some("set"),
        KeyKind::SortedSet => Some("zset"),
        KeyKind::Hash => Some("hash"),
        KeyKind::Stream => Some("stream"),
        KeyKind::Json => Some("ReJSON-RL"),
        KeyKind::Unknown(_) | KeyKind::Hidden => None,
    }
}

/// Returns the type, or `None` for a missing key.
pub(super) fn kind(name: &str) -> Option<KeyKind> {
    match name {
        "none" | "" => None,
        name => KeyKind::CREATABLE
            .into_iter()
            .find(|kind| type_name(*kind) == Some(name))
            .or(Some(KeyKind::Unknown(TypeName::new(name)))),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn query(pattern: &str, kind: Option<KeyKind>) -> KeyQuery {
        KeyQuery {
            pattern: pattern.to_owned(),
            kind,
            page_size: 200,
        }
    }

    #[test]
    fn a_pattern_without_wildcards_is_a_name() {
        assert!(is_name("user:1"));
        assert!(is_name("日本"));
        for pattern in ["", "user:*", "user:?", "user:[12]"] {
            assert!(!is_name(pattern), "{pattern}");
        }
    }

    #[test]
    fn a_request_has_a_limit() {
        assert_eq!(step(&query("", None), 0), 200);
        assert_eq!(step(&query("", None), 199), MIN_STEP);
        assert_eq!(step(&query("a*", None), 0), MAX_STEP);
        assert_eq!(step(&query("", Some(KeyKind::List)), 0), MAX_STEP);
    }

    #[test]
    fn each_type_has_a_name() {
        for expected in KeyKind::CREATABLE {
            assert_eq!(kind(type_name(expected).unwrap()), Some(expected));
        }
        assert_eq!(
            kind("TSDB-TYPE"),
            Some(KeyKind::Unknown(TypeName::new("TSDB-TYPE")))
        );
        assert_eq!(kind("none"), None);
    }
}
