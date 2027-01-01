//! The keys of the Redis server in the memory.

use std::collections::HashSet;

use yorozu_core::{
    ChangeReport, Data, KeyChange, KeyEntry, KeyItems, KeyKind, KeyName, KeyQuery, Keys,
};

use super::*;

fn place() -> Place {
    Place::new(PlaceKind::KeySpace, ["0"])
}

/// Reads all pages, and returns the keys and the number of the pages.
fn scan(server: &KeyServer, pattern: &str, kind: Option<KeyKind>) -> (Vec<KeyEntry>, usize) {
    let query = KeyQuery {
        pattern: pattern.to_owned(),
        kind,
        page_size: 200,
    };
    let (mut after, mut entries, mut pages, mut examined) = (None, Vec::new(), 0, 0);
    loop {
        let page = server.scan(&place(), &query, after.as_ref(), &Control::default());
        let page = page.unwrap();
        entries.extend(page.entries);
        examined += page.examined;
        pages += 1;
        after = page.next;
        if after.is_none() {
            assert!(examined <= 1_200, "{examined}");
            return (entries, pages);
        }
    }
}

fn apply(server: &KeyServer, changes: &[KeyChange]) -> Result<ChangeReport<KeyChange>, Error> {
    let permit = connect(SESSIONS, server).permit().unwrap();
    server.apply(&place(), changes, permit, &Control::default())
}

fn name(text: &str) -> KeyName {
    KeyName::new(text)
}

#[test]
fn the_pages_contain_all_keys_once() {
    let server = KeyServer::new();
    let (entries, pages) = scan(&server, "", None);
    assert_eq!((entries.len(), pages), (1_200, 6));
    let names: HashSet<&KeyName> = entries.iter().map(|entry| &entry.name).collect();
    assert_eq!(names.len(), 1_200);
    let is_text = |name: &&&KeyName| str::from_utf8(&name.0).is_ok();
    assert_eq!(names.iter().filter(is_text).count(), 1_199);
    let kinds: HashSet<KeyKind> = entries.iter().map(|entry| entry.kind).collect();
    assert_eq!(kinds.len(), KeyKind::CREATABLE.len());
}

#[test]
fn a_pattern_can_need_several_requests() {
    let server = KeyServer::new();
    // The server examines only a part of the keys for each request.
    let (entries, pages) = scan(&server, "queue:*", None);
    assert_eq!((entries.len(), pages), (1, 3));
    let (entries, pages) = scan(&server, "ranking:products", None);
    assert_eq!((entries.len(), pages), (1, 1));
    assert_eq!(scan(&server, "tags:brass-pen-????", None).0.len(), 4);
    assert_eq!(scan(&server, "", Some(KeyKind::Set)).0.len(), 48);
    assert!(
        scan(&server, "session:*", None)
            .0
            .iter()
            .all(|entry| { entry.kind == KeyKind::Hash && entry.expires_in.is_some() })
    );
    let query = KeyQuery {
        pattern: "a[bc]".to_owned(),
        kind: None,
        page_size: 9,
    };
    let result = server.scan(&place(), &query, None, &Control::default());
    let Err(Error::Syntax(problem)) = result else {
        panic!("the server does not know the pattern");
    };
    assert_eq!(problem.range, 1..2);
}

#[test]
fn a_large_value_has_parts() {
    let server = KeyServer::new();
    let events = name("events");
    let read = |after| {
        let content = server.read(&place(), &events, after, &Control::default());
        content.unwrap().unwrap()
    };
    let first = read(None);
    let second = read(first.next.as_ref());
    let (KeyItems::Stream(first), KeyItems::Stream(second)) = (first.items, second.items) else {
        panic!("the key is not a stream");
    };
    assert_eq!(first.len(), 100);
    assert!(first[99].id > second[0].id, "the newest entry is the first");
    let missing = server.read(&place(), &name("none"), None, &Control::default());
    assert_eq!(missing, Ok(None));
}

#[test]
fn the_changes_are_one_transaction_with_a_way_back() {
    let server = KeyServer::new();
    let changes = [
        KeyChange::Create {
            name: name("a key"),
            items: KeyItems::Set(vec![b"1".into(), b"2".into()]),
            expires_in: Some(Duration::from_secs(60)),
        },
        KeyChange::SetMember {
            name: name("a key"),
            member: b"\xff".into(),
            is_member: true,
        },
        KeyChange::Rename {
            name: name("page:home"),
            to: name("page:start"),
        },
        KeyChange::Delete {
            name: name("queue:emails"),
        },
    ];
    let plan = Keys::plan(&server, &changes);
    assert!(plan.is_atomic);
    assert_eq!(
        plan.commands,
        [
            "MULTI",
            r#"SADD "a key" 1 2"#,
            r#"PEXPIRE "a key" 60000"#,
            r#"SADD "a key" "\xff""#,
            "RENAMENX page:home page:start",
            "UNLINK queue:emails",
            "EXEC",
        ]
    );
    let queue = server.items("queue:emails");
    let report = apply(&server, &changes).unwrap();
    assert_eq!(report.applied, 4);
    assert_eq!(server.items("a key").unwrap().len(), 3);
    assert_eq!(server.items("queue:emails"), None);
    assert!(server.items("page:start").is_some());

    apply(&server, &report.undo).unwrap();
    assert_eq!(server.items("a key"), None);
    assert_eq!(server.items("queue:emails"), queue);
    assert!(server.items("page:home").is_some());
}

#[test]
fn a_conflict_discards_all_changes_of_the_keys() {
    let server = KeyServer::new();
    let Some(KeyItems::Text(before)) = server.items("page:home") else {
        panic!("the key is not a text");
    };
    server.put("page:home", KeyItems::Text(b"new".into()));
    let push = KeyChange::Push {
        name: name("queue:emails"),
        item: b"x".into(),
        is_first: true,
    };
    let text = KeyChange::SetText {
        name: name("page:home"),
        before,
        after: b"mine".into(),
    };
    let count = server.items("queue:emails").unwrap().len();
    let error = apply(&server, &[push.clone(), text]).unwrap_err();
    assert_eq!(error, Error::Conflict("the key page:home".to_owned()));
    assert_eq!(server.items("queue:emails").unwrap().len(), count);
    server.delete("queue:emails");
    assert!(matches!(apply(&server, &[push]), Err(Error::Conflict(_))));
}

#[test]
fn every_kind_of_value_changes() {
    let server = KeyServer::new();
    let pair = |field: &str, value: &str| (field.into(), value.into());
    server.put("h", KeyItems::Hash(vec![pair("a", "1")]));
    server.put(
        "l",
        KeyItems::List(vec![b"1".into(), b"2".into(), b"3".into()]),
    );
    server.put(
        "z",
        KeyItems::SortedSet(vec![(b"m".into(), "1".to_owned())]),
    );
    server.put("j", KeyItems::Json(Data::parse("{\"a\": 1}").unwrap()));
    server.put("s", KeyItems::Stream(Vec::new()));
    let changes = [
        KeyChange::SetField {
            name: name("h"),
            field: b"a".into(),
            before: Some(b"1".into()),
            after: Some(b"2".into()),
            source: Some(b"a".into()),
        },
        KeyChange::SetItem {
            name: name("l"),
            index: 0,
            before: b"1".into(),
            after: None,
        },
        KeyChange::SetScore {
            name: name("z"),
            member: b"m".into(),
            before: Some("1".to_owned()),
            after: Some("2.5".to_owned()),
        },
        KeyChange::SetJson {
            name: name("j"),
            before: Data::parse("{\"a\": 1}").unwrap(),
            after: Data::parse("[]").unwrap(),
        },
        KeyChange::AddEntry {
            name: name("s"),
            fields: vec![pair("f", "v")],
        },
        KeyChange::SetExpiry {
            name: name("j"),
            expires_in: Some(Duration::from_secs(5)),
        },
    ];
    let keys = ["h", "l", "z", "j", "s"];
    let before = keys.map(|key| server.items(key));
    let report = apply(&server, &changes).unwrap();
    let after = keys.map(|key| server.items(key));
    for (key, (before, after)) in keys.iter().zip(before.iter().zip(&after)) {
        assert_ne!(before, after, "{key}");
    }
    apply(&server, &report.undo).unwrap();
    assert_eq!(keys.map(|key| server.items(key)), before);

    // The server has no command that inserts an element in the middle.
    let removal = KeyChange::SetItem {
        name: name("l"),
        index: 1,
        before: b"2".into(),
        after: None,
    };
    assert!(apply(&server, &[removal]).unwrap().undo.is_empty());
}

#[test]
fn a_new_key_needs_a_free_name() {
    let server = KeyServer::new();
    let create = KeyChange::Create {
        name: name("page:home"),
        items: KeyItems::Text(Vec::new()),
        expires_in: None,
    };
    let error = apply(&server, &[create]).unwrap_err().to_string();
    assert!(error.contains("exists already"), "{error}");
}

#[test]
fn a_database_describes_its_prefixes() {
    let server = KeyServer::new();
    let structure = server.structure(&place(), &Control::default()).unwrap();
    let titles = structure.listings.iter().map(|list| list.title.as_str());
    assert_eq!(
        titles.collect::<Vec<_>>(),
        ["Statistics", "Name prefixes", "Types"]
    );
    assert_eq!(structure.listings[1].rows[0][0], "session:");
}
