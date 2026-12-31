//! Runs a few commands of Redis.

use std::{ops::Range, time::Duration};

use yorozu_core::{
    Access, CandidateKind, Command, Console, Control, Data, Error, KeyItems, KeyName, Language,
    Permit, Place, Reply, ServerError, Suggestions, SyntaxProblem,
};

use super::{
    super::{
        ELAPSED, Request, Sample,
        keys::{Databases, Key, Keyspace, number},
        words::{escape, quote, split},
    },
    HIDDEN, check_permit, select, suggest, table, word_start,
};

const READING: [&str; 3] = ["GET", "HGETALL", "ZRANGE"];
const CHANGING: [&str; 3] = ["SET", "DEL", "FLUSHDB"];
/// The command for the sign-in. The history must not contain its words.
const SIGN_IN: &str = "AUTH";

/// Returns the positions of the lines with a command.
fn lines(text: &str) -> Vec<Range<usize>> {
    let mut start = 0;
    let lines = text.split_inclusive('\n').map(|line| {
        let first = start + line.len() - line.trim_start().len();
        let last = start + line.trim_end().len();
        start += line.len();
        first..last.max(first)
    });
    lines
        .filter(|range| !range.is_empty() && !text[range.clone()].starts_with('#'))
        .collect()
}

/// Returns whether a command changes something, and what it can destroy.
fn check(text: &str) -> (Access, Option<String>) {
    let name = text.split_whitespace().next().unwrap_or_default();
    let name = name.to_uppercase();
    if READING.contains(&name.as_str()) {
        return (Access::Read, None);
    }
    let danger = "The command deletes all keys of the database.";
    let danger = (name == "FLUSHDB").then(|| danger.to_owned());
    (Access::Write, danger)
}

fn server_error(code: &str, message: String) -> Error {
    Error::Server(ServerError {
        code: code.to_owned(),
        message,
        ..ServerError::default()
    })
}

fn wrong_type() -> Error {
    let message = "Operation against a key holding the wrong kind of value";
    server_error("WRONGTYPE", message.to_owned())
}

/// Converts bytes to a value. Bytes that are not a text keep their codes.
fn data(bytes: &[u8]) -> Data {
    match str::from_utf8(bytes) {
        Ok(text) => Data::text(text),
        Err(_) => Data::typed("Bytes", [Data::text(escape(bytes))]),
    }
}

/// Performs a command.
fn execute(keys: &mut Keyspace, words: &[Vec<u8>], limit: usize) -> Result<Vec<Reply>, Error> {
    let Some((name, arguments)) = words.split_first() else {
        return Ok(Vec::new());
    };
    let name = String::from_utf8_lossy(name).into_owned();
    let arguments: Vec<&[u8]> = arguments.iter().map(Vec::as_slice).collect();
    let find = |keys: &Keyspace, key: &[u8]| {
        let key = keys.get(&KeyName(key.to_vec()));
        key.map(|key| key.items.clone())
    };
    let done = || Ok(vec![Reply::Message("OK".to_owned())]);
    match (name.to_uppercase().as_str(), arguments.as_slice()) {
        ("GET", [key]) => match find(keys, key) {
            None => Ok(vec![Reply::Value(Data::Null)]),
            Some(KeyItems::Text(text)) => Ok(vec![Reply::Value(data(&text))]),
            Some(_) => Err(wrong_type()),
        },
        ("HGETALL", [key]) => {
            let fields = match find(keys, key) {
                None => Vec::new(),
                Some(KeyItems::Hash(fields)) => fields,
                Some(_) => return Err(wrong_type()),
            };
            let rows = fields.iter();
            let rows = rows.map(|(field, value)| vec![data(field), data(value)]);
            let columns = ["Field", "Value"].map(str::to_owned);
            Ok(table(columns.into(), rows.collect(), limit))
        }
        ("ZRANGE", [key, start, end, options @ ..]) => {
            let has_scores = match options {
                [] => false,
                [option] if option.eq_ignore_ascii_case(b"WITHSCORES") => true,
                _ => return Err(server_error("ERR", "syntax error".to_owned())),
            };
            let members = match find(keys, key) {
                None => Vec::new(),
                Some(KeyItems::SortedSet(members)) => members,
                Some(_) => return Err(wrong_type()),
            };
            let range = positions(start, end, members.len())?;
            Ok(ranked(&members[range], has_scores, limit))
        }
        ("SET", [key, value]) => {
            let key = KeyName(key.to_vec());
            let items = KeyItems::Text(value.to_vec());
            keys.insert(
                key,
                Key {
                    items,
                    expires_in: None,
                },
            );
            done()
        }
        ("DEL", [_, ..]) => {
            let names = arguments.iter().map(|key| KeyName(key.to_vec()));
            let count = names.filter(|name| keys.remove(name).is_some()).count();
            Ok(vec![Reply::Value(Data::integer(count as i64))])
        }
        ("FLUSHDB", []) => {
            keys.clear();
            done()
        }
        (known, _) if READING.contains(&known) || CHANGING.contains(&known) => {
            let name = name.to_lowercase();
            let message = format!("wrong number of arguments for '{name}' command");
            Err(server_error("ERR", message))
        }
        _ => Err(server_error("ERR", format!("unknown command '{name}'"))),
    }
}

/// Reads the first and the last position. A negative number counts from the end.
fn positions(start: &[u8], end: &[u8], count: usize) -> Result<Range<usize>, Error> {
    let count = count as i64;
    let read = |text: &[u8]| {
        let number = str::from_utf8(text).ok().and_then(|text| text.parse().ok());
        let number: i64 = number.ok_or_else(|| {
            let message = "value is not an integer or out of range";
            server_error("ERR", message.to_owned())
        })?;
        Ok::<i64, Error>(if number < 0 { count + number } else { number })
    };
    let start = read(start)?.clamp(0, count);
    let end = (read(end)?.saturating_add(1)).clamp(start, count);
    Ok(start as usize..end as usize)
}

/// Creates the table for the members of a sorted set.
fn ranked(members: &[(Vec<u8>, String)], has_scores: bool, limit: usize) -> Vec<Reply> {
    let columns = if has_scores {
        ["Member", "Score"]
    } else {
        ["#", "Value"]
    };
    let rows = members.iter().enumerate().map(|(index, (member, score))| {
        if has_scores {
            vec![data(member), Data::Number(score.clone())]
        } else {
            vec![Data::integer(index as i64 + 1), data(member)]
        }
    });
    table(columns.map(str::to_owned).into(), rows.collect(), limit)
}

/// Returns the number of the database. The first one is the default.
fn database(place: Option<&Place>) -> Result<u32, Error> {
    place.map_or(Ok(0), number)
}

impl Console for Sample<Databases> {
    fn language(&self) -> Language {
        Language::RedisCommands
    }

    fn plan(&self, text: &str, selection: Range<usize>) -> Vec<Command> {
        let ranges = if selection.is_empty() {
            // A command does not reach behind its line.
            let position = selection.start;
            let mut ranges = lines(text);
            ranges.retain(|range| (range.start..=range.end).contains(&position));
            ranges
        } else {
            select(text, selection, lines)
        };
        let ranges = ranges.into_iter();
        ranges
            .map(|range| super::command(text, range, check))
            .collect()
    }

    fn run(
        &self,
        command: &Command,
        place: Option<&Place>,
        limit: usize,
        permit: Option<Permit>,
        control: &Control,
        on_reply: &mut dyn FnMut(Reply),
    ) -> Result<Duration, Error> {
        check_permit(command, permit)?;
        let words = split(&command.text).ok_or_else(|| {
            Error::Syntax(SyntaxProblem {
                message: "The quotation mark has no end".to_owned(),
                range: 0..command.text.len(),
            })
        })?;
        let number = database(place)?;
        let replies = self.request(Request::Run, control, |data| {
            execute(data.keyspace(number), &words, limit)
        })?;
        replies.into_iter().for_each(on_reply);
        Ok(ELAPSED)
    }

    fn suggest(&self, text: &str, offset: usize, place: Option<&Place>) -> Suggestions {
        let start = word_start(text, offset, |part| !part.is_whitespace());
        let range = start..text.floor_char_boundary(offset);
        let line = text[..start].rfind('\n').map_or(0, |end| end + 1);
        if text[line..start].trim().is_empty() {
            let commands = READING.iter().chain(&CHANGING);
            let commands = commands.map(|name| (*name).to_owned());
            return suggest(text, range, commands, CandidateKind::Keyword);
        }
        let mut data = self.data();
        let names = data.keyspace(database(place).unwrap_or_default()).keys();
        let names = names.map(|name| quote(&name.0));
        suggest(text, range, names, CandidateKind::Table)
    }

    fn mask_secrets(&self, text: &str) -> String {
        let lines = text.split_inclusive('\n').map(|line| {
            let command = line.trim_end();
            let name = command.split_whitespace().next().unwrap_or_default();
            if !name.eq_ignore_ascii_case(SIGN_IN) {
                return line.to_owned();
            }
            format!("{name} {HIDDEN}{}", &line[command.len()..])
        });
        lines.collect()
    }
}
