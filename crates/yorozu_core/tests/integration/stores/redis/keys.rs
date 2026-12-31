//! The list of the keys, and their values.

use std::{collections::HashSet, time::Duration};

use yorozu_core::{
    Control, Data, DataStore, Error, KeyEntry, KeyItems, KeyKind, KeyName, KeyPage, KeyQuery,
};

use super::{Product, TestServer, apply, content, elements, for_both, place, run};
use crate::servers::program;

for_both!(
    a_list_describes_the_keys,
    a_large_database_has_pages,
    a_large_value_has_parts,
    a_name_can_have_any_bytes,
    an_expired_key_disappears,
);

fn query(pattern: &str, kind: Option<KeyKind>) -> KeyQuery {
    KeyQuery {
        pattern: pattern.to_owned(),
        kind,
        page_size: 100,
    }
}

fn scan(store: &DataStore, query: &KeyQuery) -> KeyPage {
    let keys = store.keys().unwrap();
    keys.scan(&place(0), query, None, &Control::default())
        .unwrap()
}

/// Reads all pages, and returns the entries and the number of pages.
fn scan_all(store: &DataStore, query: &KeyQuery) -> (Vec<KeyEntry>, usize) {
    let keys = store.keys().unwrap();
    let (mut entries, mut after, mut pages) = (Vec::new(), None, 0);
    loop {
        let page = keys
            .scan(&place(0), query, after.as_ref(), &Control::default())
            .unwrap();
        entries.extend(page.entries);
        pages += 1;
        after = page.next;
        if after.is_none() {
            return (entries, pages);
        }
    }
}

/// Reads all parts of a value, and returns the number of elements in each part.
fn read_all(store: &DataStore, name: &str) -> Vec<KeyItems> {
    let (name, keys) = (KeyName::new(name), store.keys().unwrap());
    let (mut parts, mut after) = (Vec::new(), None);
    loop {
        let part = keys
            .read(&place(0), &name, after.as_ref(), &Control::default())
            .unwrap()
            .unwrap();
        parts.push(part.items);
        after = part.next;
        if after.is_none() {
            return parts;
        }
    }
}

fn a_list_describes_the_keys(product: Product) {
    let server = TestServer::start(product, &[]);
    let store = server.open();
    for text in [
        "SET text hello",
        "RPUSH list a b",
        "SADD set a b c",
        "ZADD zset 1 a 2.5 b",
        "HSET hash f v g w",
        "XADD stream 5-1 f v",
        "PEXPIRE text 100000",
    ] {
        run(&store, text);
    }
    let page = scan(&store, &query("", None));
    assert_eq!((page.next, page.examined), (None, 6));
    for (name, kind, length) in [
        ("text", KeyKind::Text, 5),
        ("list", KeyKind::List, 2),
        ("set", KeyKind::Set, 3),
        ("zset", KeyKind::SortedSet, 2),
        ("hash", KeyKind::Hash, 2),
        ("stream", KeyKind::Stream, 1),
    ] {
        let entry = page
            .entries
            .iter()
            .find(|key| key.name == KeyName::new(name));
        let entry = entry.unwrap();
        assert_eq!((entry.kind, entry.length), (kind, Some(length)));
        assert!(entry.memory.unwrap() > 0);
        assert_eq!(entry.expires_in.is_some(), name == "text");
        let found = scan(&store, &query("", Some(kind))).entries;
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].name, entry.name);
    }
    let names = |pattern: &str, kind| -> HashSet<String> {
        let entries = scan(&store, &query(pattern, kind)).entries;
        entries.iter().map(|entry| entry.name.to_string()).collect()
    };
    assert_eq!(
        names("*set", None),
        HashSet::from(["set".into(), "zset".into()])
    );
    assert_eq!(names("list", None), HashSet::from(["list".into()]));
    assert_eq!(names("list", Some(KeyKind::Hash)), HashSet::new());
    assert_eq!(names("missing", None), HashSet::new());

    let pair = |name: &str, value: &str| (name.as_bytes().to_vec(), value.as_bytes().to_vec());
    let hash = vec![pair("f", "v"), pair("g", "w")];
    assert_eq!(elements(&store, "hash"), KeyItems::Hash(hash));
    let scores = vec![(b"a".to_vec(), "1".into()), (b"b".to_vec(), "2.5".into())];
    assert_eq!(elements(&store, "zset"), KeyItems::SortedSet(scores));
    assert_eq!(elements(&store, "text"), KeyItems::Text(b"hello".into()));
    let KeyItems::Stream(entries) = elements(&store, "stream") else {
        panic!("the key is no stream");
    };
    assert_eq!(
        (entries[0].id.as_str(), &entries[0].fields),
        ("5-1", &vec![pair("f", "v")])
    );
}

fn a_large_database_has_pages(product: Product) {
    let server = TestServer::start(product, &[]);
    let store = server.open();
    let fill = "for i = 1, 100000 do redis.call('SET', 'key:' .. i, i) end";
    run(&store, &format!("EVAL \"{fill}\" 0"));
    run(&store, "HSET needle f v");

    let (entries, pages) = scan_all(&store, &query("", None));
    let names: HashSet<&KeyName> = entries.iter().map(|entry| &entry.name).collect();
    assert_eq!(names.len(), 100_001);
    assert!(pages > 100);

    // The filters give a page after a part of the keys, even without a result.
    for query in [query("need*", None), query("", Some(KeyKind::Hash))] {
        let (entries, pages) = scan_all(&store, &query);
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].name, KeyName::new("needle"));
        assert!((1..100).contains(&pages), "{pages}");
    }
    let sample = store.structure(&place(0), &Control::default()).unwrap();
    let note = sample.listings[1].note.as_deref();
    assert_eq!(note, Some("The table comes from a sample of 2000 keys."));
}

fn a_large_value_has_parts(product: Product) {
    let server = TestServer::start(product, &[]);
    let store = server.open();
    run(&store, "SETRANGE text 2097151 x");
    let fill = "for i = 1, 1200 do local n = string.format('%04d', i) \
                redis.call('RPUSH', 'list', n) redis.call('ZADD', 'zset', i, n) \
                redis.call('SADD', 'set', 'm' .. n) redis.call('HSET', 'hash', n, i) \
                redis.call('XADD', 'stream', i .. '-0', 'n', n) end";
    run(&store, &format!("EVAL \"{fill}\" 0"));

    let parts = read_all(&store, "text");
    let sizes: Vec<usize> = parts
        .iter()
        .map(|part| match part {
            KeyItems::Text(text) => text.len(),
            _ => 0,
        })
        .collect();
    assert_eq!(sizes, [1024 * 1024; 2]);

    let mut list = Vec::new();
    for part in read_all(&store, "list") {
        let KeyItems::List(items) = part else {
            panic!("the key is no list");
        };
        assert!(items.len() <= 500);
        list.extend(items);
    }
    assert_eq!(list.len(), 1200);
    assert!(list.is_sorted());

    for name in ["zset", "set", "hash", "stream"] {
        let parts = read_all(&store, name);
        assert!(parts.len() > 1, "{name}");
        let names: HashSet<Vec<u8>> = parts
            .into_iter()
            .flat_map(|part| match part {
                KeyItems::SortedSet(items) => items.into_iter().map(|(item, _)| item).collect(),
                KeyItems::Set(items) => items,
                KeyItems::Hash(items) => items.into_iter().map(|(item, _)| item).collect(),
                KeyItems::Stream(items) => {
                    let ids = items.into_iter().map(|item| item.id.into_bytes());
                    ids.collect::<Vec<_>>()
                }
                other => panic!("{other:?}"),
            })
            .collect();
        assert_eq!(names.len(), 1200, "{name}");
    }

    // Another user replaces the value between two parts.
    let keys = store.keys().unwrap();
    let first = content(&store, &KeyName::new("list")).unwrap();
    run(&store, "DEL list");
    run(&store, "SET list text");
    let next = first.next.as_ref();
    let rest = keys.read(&place(0), &KeyName::new("list"), next, &Control::default());
    assert_eq!(rest, Err(Error::Conflict("the key list".to_owned())));
}

fn a_name_can_have_any_bytes(product: Product) {
    let server = TestServer::start(product, &[]);
    let store = server.open();
    run(&store, r#"SET "a\xff\x00\n b" "\x80\x81""#);
    let entries = scan(&store, &query("a*", None)).entries;
    assert_eq!(entries.len(), 1);
    assert_eq!(entries[0].name.0, b"a\xff\x00\n b");
    let content = content(&store, &entries[0].name).unwrap();
    assert_eq!(content.items, KeyItems::Text(b"\x80\x81".to_vec()));
}

fn an_expired_key_disappears(product: Product) {
    let server = TestServer::start(product, &[]);
    let store = server.open();
    run(&store, "SET short 1 PX 100");
    run(&store, "SET long 1 PX 100000");
    std::thread::sleep(Duration::from_millis(200));
    assert_eq!(content(&store, &KeyName::new("short")), None);
    let entry = content(&store, &KeyName::new("long")).unwrap().entry;
    let time = entry.expires_in.unwrap();
    assert!(time > Duration::from_secs(90) && time <= Duration::from_secs(100));
    let names = scan(&store, &query("", None)).entries;
    assert_eq!(names.len(), 1);
}

#[test]
#[ignore = "needs a server, see docs/development.md"]
fn a_document_keeps_its_expiry() {
    let folder = program("YOROZU_TEST_REDIS_MODULES");
    let module = folder.join("rejson.so");
    let server = TestServer::start(Product::Redis, &["--loadmodule", module.to_str().unwrap()]);
    let store = server.open();
    let name = KeyName::new("doc");
    let before = Data::parse(r#"{"b": 1.5, "a": [1, null, "日本"]}"#).unwrap();
    let undo = apply(
        &store,
        &[yorozu_core::KeyChange::Create {
            name: name.clone(),
            items: KeyItems::Json(before.clone()),
            expires_in: Some(Duration::from_secs(1000)),
        }],
    );
    assert_eq!(undo.len(), 1);
    let entry = content(&store, &name).unwrap();
    assert_eq!(entry.entry.kind, KeyKind::Json);
    assert_eq!(entry.items, KeyItems::Json(before.clone()));
    assert_eq!(
        scan(&store, &query("", Some(KeyKind::Json))).entries.len(),
        1
    );

    let after = Data::parse("[1, 2]").unwrap();
    let change = yorozu_core::KeyChange::SetJson {
        name: name.clone(),
        before: before.clone(),
        after: after.clone(),
    };
    let undo = apply(&store, std::slice::from_ref(&change));
    let entry = content(&store, &name).unwrap();
    assert_eq!(entry.items, KeyItems::Json(after));
    assert!(entry.entry.expires_in.unwrap() > Duration::from_secs(900));
    let error = super::try_apply(&store, &[change]).unwrap_err();
    assert_eq!(error, Error::Conflict("the key doc".to_owned()));
    apply(&store, &undo);
    assert_eq!(elements(&store, "doc"), KeyItems::Json(before.clone()));

    // The server writes some numbers in another form.
    let set = |before: &Data, after: &str| yorozu_core::KeyChange::SetJson {
        name: name.clone(),
        before: before.clone(),
        after: Data::parse(after).unwrap(),
    };
    let first = Data::parse("[1e3, 1.50]").unwrap();
    let undo = apply(
        &store,
        &[set(&before, "[1e3, 1.50]"), set(&first, "{\"n\": 2.0e2}")],
    );
    assert_eq!(undo.len(), 2);
    apply(&store, &undo);
    let entry = content(&store, &name).unwrap();
    assert_eq!(entry.items, KeyItems::Json(before));
    assert!(entry.entry.expires_in.unwrap() > Duration::from_secs(900));
}
