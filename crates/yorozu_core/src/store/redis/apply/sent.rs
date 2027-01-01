//! Compares the commands of a transaction with the plan that the user reviewed. A small server
//! answers the questions before the transaction.

use std::{collections::BTreeSet, sync::Arc, time::Duration};

use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _, DuplexStream, duplex};

use super::{super::changes::marker, draft::Draft};
use crate::{
    Data, KeyChange, KeyItems, KeyName,
    store::redis::{commands::CommandTable, wire::Wire, write_changes, write_notes},
};

/// A time in the year 2100, in milliseconds.
const END: &str = ":4102444800000\r\n";

/// Reads the complete commands at the start of the buffer. The words contain no line break.
fn read_commands(buffer: &mut String) -> Vec<Vec<String>> {
    let mut commands = Vec::new();
    loop {
        let lines: Vec<&str> = buffer.split_inclusive("\r\n").collect();
        let count = lines
            .first()
            .and_then(|line| line.trim_end().strip_prefix('*')?.parse::<usize>().ok());
        let command = count.and_then(|count| lines.get(..=2 * count));
        // The last line of the buffer can be a part of a word.
        let Some(all) = command.filter(|all| all.iter().all(|line| line.ends_with("\r\n"))) else {
            return commands;
        };
        let words = all.iter().skip(2).step_by(2);
        commands.push(words.map(|word| word.trim_end().to_owned()).collect());
        let length: usize = all.iter().map(|line| line.len()).sum();
        buffer.drain(..length);
    }
}

/// Answers a question about the key `json`, `hash`, `text`, `list`, or `set`. Every key and
/// every field expires, except of the field `long`.
fn answer(command: &[String]) -> String {
    let bulk = |text: &str| format!("${}\r\n{text}\r\n", text.len());
    let key = command.get(1).map_or("", String::as_str);
    match (command[0].as_str(), key) {
        ("TYPE", "json") => "+ReJSON-RL\r\n".to_owned(),
        ("TYPE", "text") => "+string\r\n".to_owned(),
        ("TYPE", key) if key.starts_with("new") => "+none\r\n".to_owned(),
        ("TYPE", key) => format!("+{key}\r\n"),
        ("PEXPIRETIME", _) => END.to_owned(),
        ("TIME", _) => format!("*2\r\n{}{}", bulk("4102444000"), bulk("0")),
        ("HPEXPIRETIME", _) if command[4] == "long" => "*1\r\n:-1\r\n".to_owned(),
        ("HPEXPIRETIME", _) => format!("*1\r\n{END}"),
        ("HGET", _) if command[2] == "new" => "$-1\r\n".to_owned(),
        ("JSON.GET" | "HGET" | "GET" | "LINDEX", _) => bulk("1"),
        ("STRLEN", _) => ":1\r\n".to_owned(),
        ("SISMEMBER", _) => ":0\r\n".to_owned(),
        _ => ":2\r\n".to_owned(),
    }
}

async fn serve(mut stream: DuplexStream) {
    let mut buffer = String::new();
    let mut part = [0; 4096];
    while let Ok(size) = stream.read(&mut part).await
        && size > 0
    {
        buffer.push_str(&String::from_utf8_lossy(&part[..size]));
        for command in read_commands(&mut buffer) {
            if stream.write_all(answer(&command).as_bytes()).await.is_err() {
                return;
            }
        }
    }
}

async fn connect() -> Arc<Wire> {
    let (client, server) = duplex(64 * 1024);
    tokio::spawn(serve(server));
    Arc::new(Wire::start(client).await.unwrap())
}

/// Returns the commands of the transaction.
async fn transaction(changes: &[KeyChange]) -> Vec<Vec<String>> {
    let table = CommandTable::read(None);
    let (wire, reader) = (connect().await, connect().await);
    let mut draft = Draft::new(&wire, reader, &table, false);
    for change in changes {
        draft.add(change).await.unwrap();
    }
    let commands = draft.finish().commands.into_iter();
    let text = |word| String::from_utf8(word).unwrap();
    commands
        .map(|words| words.into_iter().map(text).collect())
        .collect()
}

/// Returns the names of the commands of the transaction.
async fn sent(changes: &[KeyChange]) -> BTreeSet<String> {
    let commands = transaction(changes).await.into_iter();
    commands.map(|words| words[0].clone()).collect()
}

/// Returns the names of the commands that the user sees: the first word of each command, and
/// the words in capital letters of the notes.
fn shown(changes: &[KeyChange]) -> BTreeSet<String> {
    let commands = write_changes(changes, marker());
    let commands = commands.iter().filter_map(|text| text.split(' ').next());
    let notes = write_notes(changes);
    let words = notes.iter().flat_map(|note| note.split([' ', ',']));
    let is_command =
        |word: &&str| word.len() > 1 && !word.contains(|letter: char| letter.is_lowercase());
    commands
        .chain(words.filter(is_command))
        .map(|name| name.trim_end_matches('.').to_owned())
        .collect()
}

fn name(text: &str) -> KeyName {
    KeyName::new(text)
}

fn field(key: &str, field: &str, before: Option<&str>) -> KeyChange {
    KeyChange::SetField {
        name: name(key),
        field: field.into(),
        before: before.map(Into::into),
        after: Some("2".into()),
        source: before.map(|_| field.into()),
    }
}

/// Gives a field of the key `hash` the value 1 from another field, or from the user. The
/// server has the value 1 for every field except of `new`.
fn take(field: &str, source: Option<&str>) -> KeyChange {
    KeyChange::SetField {
        name: name("hash"),
        field: field.into(),
        before: (field != "new").then(|| "1".into()),
        after: Some("1".into()),
        source: source.map(Into::into),
    }
}

fn remove(field: &str) -> KeyChange {
    KeyChange::SetField {
        name: name("hash"),
        field: field.into(),
        before: Some("1".into()),
        after: None,
        source: None,
    }
}

fn json(key: &str) -> KeyChange {
    KeyChange::SetJson {
        name: name(key),
        before: Data::integer(1),
        after: Data::integer(2),
    }
}

fn create(key: &str, items: KeyItems) -> KeyChange {
    KeyChange::Create {
        name: name(key),
        items,
        expires_in: Some(Duration::from_secs(60)),
    }
}

#[tokio::test]
async fn the_review_names_every_command_of_a_transaction() {
    let cases = [
        vec![json("json")],
        vec![field("hash", "old", Some("1"))],
        vec![field("hash", "new", None), field("hash", "new", Some("2"))],
        vec![take("new", Some("old")), remove("old")],
        vec![
            create("new hash", KeyItems::Hash(vec![("a".into(), "1".into())])),
            field("new hash", "a", Some("1")),
        ],
        vec![
            create("new json", KeyItems::Json(Data::integer(1))),
            json("new json"),
        ],
        vec![
            KeyChange::SetText {
                name: name("text"),
                before: "1".into(),
                after: "2".into(),
            },
            KeyChange::SetItem {
                name: name("list"),
                index: 0,
                before: "1".into(),
                after: None,
            },
            KeyChange::Push {
                name: name("list"),
                item: "3".into(),
                is_first: false,
            },
            KeyChange::SetMember {
                name: name("set"),
                member: "a".into(),
                is_member: true,
            },
            KeyChange::SetExpiry {
                name: name("set"),
                expires_in: None,
            },
        ],
    ];
    for changes in cases {
        let (sent, shown) = (sent(&changes).await, shown(&changes));
        assert!(sent.is_subset(&shown), "{sent:?} {shown:?}");
    }
}

#[tokio::test]
async fn a_transaction_keeps_the_expiry_of_a_document_and_of_a_field() {
    let names = |list: &[&str]| list.iter().map(|name| (*name).to_owned()).collect();
    let document: BTreeSet<String> = names(&["JSON.SET", "JSON.GET", "PEXPIREAT"]);
    assert_eq!(sent(&[json("json")]).await, document);
    let changed: BTreeSet<String> = names(&["HSET", "HPEXPIREAT"]);
    assert_eq!(sent(&[field("hash", "old", Some("1"))]).await, changed);
    let renamed: BTreeSet<String> = names(&["HSET", "HPEXPIREAT", "HDEL"]);
    let rename = [take("new", Some("old")), remove("old")];
    assert_eq!(sent(&rename).await, renamed);
    let added: BTreeSet<String> = names(&["HSET"]);
    assert_eq!(sent(&[field("hash", "new", None)]).await, added);
    assert_eq!(sent(&[take("old", None)]).await, added);
}

#[tokio::test]
async fn the_expiry_stays_with_its_value_after_several_new_names() {
    // The changes have the order of the review. Only the field `short` has an expiry.
    let long_became_new = vec![
        take("long", Some("short")),
        take("new", Some("long")),
        remove("short"),
    ];
    let short_became_new = vec![
        take("short", Some("long")),
        take("new", Some("short")),
        remove("long"),
    ];
    let exchange = vec![take("short", Some("long")), take("long", Some("short"))];
    // The user added another value with the name `short`.
    let replaced = vec![take("short", None), take("new", Some("short"))];
    for (changes, expiring) in [
        (long_became_new, "long"),
        (short_became_new, "new"),
        (exchange, "long"),
        (replaced, "new"),
    ] {
        let commands = transaction(&changes).await.into_iter();
        let fields: Vec<String> = commands
            .filter(|words| words[0] == "HPEXPIREAT")
            .map(|words| words[5].clone())
            .collect();
        assert_eq!(fields, [expiring], "{changes:?}");
    }
}
