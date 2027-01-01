//! The changes of the keys, their conflicts, and how to undo them.

use std::{thread, time::Duration};

use yorozu_core::{Control, DataStore, Error, KeyChange, KeyItems, KeyName};

use super::{
    Product, TestServer, apply, content, elements, for_both, place, run,
    transactions::open_without, try_apply, value,
};

for_both!(
    each_change_has_an_undo,
    a_new_key_has_each_type,
    a_changed_value_is_a_conflict,
    two_users_lose_no_change,
    several_changes_are_one_transaction,
    a_change_keeps_the_expiry,
    a_list_can_get_other_elements,
    the_expiry_of_a_field_stays_or_prevents_the_change,
    a_new_name_of_a_field_keeps_the_expiry,
    a_change_without_an_exact_undo_gives_none,
    a_plan_runs_in_the_console,
);

pub fn bytes(text: &str) -> Vec<u8> {
    text.as_bytes().to_vec()
}

pub fn name(text: &str) -> KeyName {
    KeyName::new(text)
}

pub fn set_text(key: &str, before: &str, after: &str) -> KeyChange {
    KeyChange::SetText {
        name: name(key),
        before: bytes(before),
        after: bytes(after),
    }
}

pub fn set_field(key: &str, field: &str, before: Option<&str>, after: Option<&str>) -> KeyChange {
    KeyChange::SetField {
        name: name(key),
        field: bytes(field),
        before: before.map(bytes),
        after: after.map(bytes),
        source: before.and(after).map(|_| bytes(field)),
    }
}

fn set_item(key: &str, index: u64, before: &str, after: Option<&str>) -> KeyChange {
    KeyChange::SetItem {
        name: name(key),
        index,
        before: bytes(before),
        after: after.map(bytes),
    }
}

pub fn set_score(key: &str, member: &str, before: Option<&str>, after: Option<&str>) -> KeyChange {
    KeyChange::SetScore {
        name: name(key),
        member: bytes(member),
        before: before.map(str::to_owned),
        after: after.map(str::to_owned),
    }
}

fn set_member(key: &str, member: &str, is_member: bool) -> KeyChange {
    KeyChange::SetMember {
        name: name(key),
        member: bytes(member),
        is_member,
    }
}

pub fn push(key: &str, item: &str, is_first: bool) -> KeyChange {
    KeyChange::Push {
        name: name(key),
        item: bytes(item),
        is_first,
    }
}

/// Sorts the elements that have no order.
fn sorted(mut items: KeyItems) -> KeyItems {
    match &mut items {
        KeyItems::Set(items) => items.sort(),
        KeyItems::Hash(items) => items.sort(),
        _ => {}
    }
    items
}

/// Creates one key of each type.
fn fill(store: &DataStore) {
    for text in [
        "SET text one",
        "RPUSH list a b a c",
        "SADD set a b",
        "ZADD zset 1 a 2.5 b",
        "HSET hash f v g w",
        "XADD stream 5-1 f v",
    ] {
        run(store, text);
    }
}

fn each_change_has_an_undo(product: Product) {
    let server = TestServer::start(product, &[]);
    let store = server.open();
    fill(&store);
    run(&store, "SET alone 1 PX 1000000");
    run(&store, "RPUSH single x");
    // Each command shows the state of the key without a dependence on an order.
    for (change, state, expected) in [
        (set_text("text", "one", "two"), "GET text", "\"two\""),
        (set_text("text", "one", ""), "GET text", "\"\""),
        (
            set_field("hash", "f", Some("v"), Some("x")),
            "HGET hash f",
            "\"x\"",
        ),
        (
            set_field("hash", "n", None, Some("x")),
            "HGET hash n",
            "\"x\"",
        ),
        (
            set_field("hash", "f", Some("v"), None),
            "HEXISTS hash f",
            "0",
        ),
        (
            set_item("list", 1, "b", Some("x")),
            "LINDEX list 1",
            "\"x\"",
        ),
        (set_item("list", 0, "a", None), "LINDEX list 0", "\"b\""),
        (set_item("list", 3, "c", None), "LLEN list", "3"),
        (push("list", "x", true), "LINDEX list 0", "\"x\""),
        (push("list", "x", false), "LINDEX list -1", "\"x\""),
        (set_member("set", "c", true), "SISMEMBER set c", "1"),
        (set_member("set", "a", false), "SISMEMBER set a", "0"),
        (
            set_score("zset", "a", Some("1"), Some("-0.5")),
            "ZRANK zset a",
            "0",
        ),
        (
            set_score("zset", "c", None, Some("0.1")),
            "ZRANK zset c",
            "0",
        ),
        (set_score("zset", "b", Some("2.5"), None), "ZCARD zset", "1"),
        (
            KeyChange::AddEntry {
                name: name("stream"),
                fields: vec![(bytes("n"), bytes("m"))],
            },
            "XLEN stream",
            "2",
        ),
        (
            KeyChange::SetExpiry {
                name: name("text"),
                expires_in: Some(Duration::from_secs(1000)),
            },
            // The remaining time is not exact.
            "EVAL \"local t = redis.call('PTTL', 'text') \
             return t > 900000 and t <= 1000000 and 1 or 0\" 0",
            "1",
        ),
        (
            KeyChange::Rename {
                name: name("text"),
                to: name("new"),
            },
            "GET new",
            "\"one\"",
        ),
        (KeyChange::Delete { name: name("zset") }, "EXISTS zset", "0"),
        (
            KeyChange::Delete {
                name: name("alone"),
            },
            "EXISTS alone",
            "0",
        ),
        // The server deletes a key without elements.
        (set_item("single", 0, "x", None), "EXISTS single", "0"),
    ] {
        let read = || {
            let keys = ["text", "list", "set", "zset", "hash", "alone", "single"];
            keys.map(|key| sorted(elements(&store, key)))
        };
        let before = read();
        let undo = apply(&store, std::slice::from_ref(&change));
        assert_eq!(value(&store, state).to_text(), expected, "{change:?}");
        assert_eq!(undo.len(), 1, "{change:?}");
        apply(&store, &undo);
        assert_eq!(read(), before, "{change:?}");
        assert_eq!(value(&store, "XLEN stream").as_integer(), Some(1));
        assert_eq!(value(&store, "TTL text").as_integer(), Some(-1));
        let time = value(&store, "TTL alone").as_integer().unwrap();
        assert!((900..=1000).contains(&time), "{time}");
        assert_eq!(value(&store, "EXISTS new").as_integer(), Some(0));
    }
}

fn a_new_key_has_each_type(product: Product) {
    let server = TestServer::start(product, &[]);
    let store = server.open();
    let entry = |id: &str| yorozu_core::StreamEntry {
        id: id.to_owned(),
        fields: vec![(bytes("f"), bytes("v"))],
    };
    for items in [
        KeyItems::Text(b"a\xff\"\n".to_vec()),
        KeyItems::List(vec![bytes("b"), bytes("a"), bytes("b")]),
        KeyItems::Set(vec![bytes("a")]),
        KeyItems::SortedSet(vec![
            (bytes("a"), "0.1".into()),
            (bytes("b"), "1e300".into()),
        ]),
        KeyItems::Hash(vec![(bytes("f"), bytes("v")), (bytes("g"), bytes(""))]),
        KeyItems::Stream(vec![entry("7-1"), entry("5-1")]),
    ] {
        let create = KeyChange::Create {
            name: name("key"),
            items: items.clone(),
            expires_in: Some(Duration::from_secs(1000)),
        };
        let undo = apply(&store, std::slice::from_ref(&create));
        let found = content(&store, &name("key")).unwrap();
        assert_eq!(found.items, items);
        assert!(found.entry.expires_in.unwrap() > Duration::from_secs(900));
        // The key exists now.
        assert!(matches!(
            try_apply(&store, &[create]),
            Err(Error::NotPossible(_))
        ));
        assert_eq!(undo, [KeyChange::Delete { name: name("key") }]);
        let undo = apply(&store, &undo);
        assert_eq!(content(&store, &name("key")), None);
        apply(&store, &undo);
        assert_eq!(elements(&store, "key"), items);
        run(&store, "DEL key");
    }
}

fn a_changed_value_is_a_conflict(product: Product) {
    let server = TestServer::start(product, &[]);
    let (store, other) = (server.open(), server.open());
    fill(&store);
    for text in [
        "SET text two",
        "LSET list 1 x",
        "ZADD zset 7 a",
        "HSET hash f x",
        "HSET hash n x",
    ] {
        run(&other, text);
    }
    let missing = KeyChange::Delete { name: name("gone") };
    for change in [
        set_text("text", "one", "three"),
        set_item("list", 1, "b", Some("y")),
        set_item("list", 9, "b", None),
        set_score("zset", "a", Some("1"), Some("3")),
        set_field("hash", "f", Some("v"), None),
        set_field("hash", "n", None, Some("y")),
        set_text("gone", "one", "two"),
        // The key has another type now.
        set_text("hash", "one", "two"),
        missing,
    ] {
        let error = try_apply(&store, std::slice::from_ref(&change)).unwrap_err();
        assert!(matches!(error, Error::Conflict(_)), "{change:?} {error:?}");
        // The first change is possible, and must not happen.
        let error = try_apply(&store, &[set_member("set", "z", true), change]).unwrap_err();
        assert!(matches!(error, Error::Conflict(_)), "{error:?}");
        assert_eq!(value(&store, "SCARD set").as_integer(), Some(2));
    }
    let rename = KeyChange::Rename {
        name: name("text"),
        to: name("hash"),
    };
    let error = try_apply(&store, &[rename]).unwrap_err();
    assert!(matches!(error, Error::NotPossible(_)), "{error:?}");
    let error = try_apply(&store, &[set_score("zset", "b", Some("2.5"), Some("x"))]).unwrap_err();
    assert!(matches!(error, Error::NotPossible(_)), "{error:?}");

    store.set_allows_changes(false);
    assert!(store.permit().is_err());
}

/// Two users read and replace the same number, so a change between the comparison and the
/// transaction occurs often.
fn two_users_lose_no_change(product: Product) {
    const CHANGES: usize = 100;
    let server = TestServer::start(product, &[]);
    let store = server.open();
    run(&store, "SET number 0");
    let increase = || {
        let store = server.open();
        let (mut done, mut conflicts) = (0, 0);
        while done < CHANGES {
            let KeyItems::Text(before) = elements(&store, "number") else {
                panic!("the key is no text");
            };
            let number: usize = String::from_utf8(before.clone()).unwrap().parse().unwrap();
            let change = KeyChange::SetText {
                name: name("number"),
                before,
                after: (number + 1).to_string().into_bytes(),
            };
            match try_apply(&store, &[change]) {
                Ok(report) => {
                    assert_eq!((report.applied, report.failure), (1, None));
                    done += 1;
                }
                Err(Error::Conflict(_)) => conflicts += 1,
                Err(error) => panic!("{error}"),
            }
        }
        conflicts
    };
    let conflicts: usize = thread::scope(|scope| {
        let users = [scope.spawn(increase), scope.spawn(increase)];
        users.map(|user| user.join().unwrap()).iter().sum()
    });
    assert_eq!(elements(&store, "number"), KeyItems::Text(bytes("200")));
    assert!(conflicts > 0);
}

fn several_changes_are_one_transaction(product: Product) {
    let server = TestServer::start(product, &[]);
    let store = server.open();
    fill(&store);
    let changes = [
        set_text("text", "one", "two"),
        set_text("text", "two", "three"),
        set_item("list", 0, "a", None),
        set_item("list", 0, "b", Some("x")),
        push("list", "z", true),
        set_field("hash", "f", Some("v"), None),
        set_field("hash", "f", None, Some("again")),
        KeyChange::Rename {
            name: name("text"),
            to: name("moved"),
        },
        set_text("moved", "three", "four"),
    ];
    let undo = apply(&store, &changes);
    assert_eq!(elements(&store, "moved"), KeyItems::Text(bytes("four")));
    let list = ["z", "x", "a", "c"].map(bytes).to_vec();
    assert_eq!(elements(&store, "list"), KeyItems::List(list));
    assert_eq!(undo.len(), changes.len());
    apply(&store, &undo);
    assert_eq!(elements(&store, "text"), KeyItems::Text(bytes("one")));
    let list = ["a", "b", "a", "c"].map(bytes).to_vec();
    assert_eq!(elements(&store, "list"), KeyItems::List(list));
    assert_eq!(content(&store, &name("moved")), None);
}

/// The server deletes a list without elements, so the app replaces the first one.
fn a_list_can_get_other_elements(product: Product) {
    let server = TestServer::start(product, &[]);
    let store = server.open();
    run(&store, "RPUSH list a b c");
    run(&store, "PEXPIRE list 1000000");
    let before = elements(&store, "list");
    let undo = apply(
        &store,
        &[
            set_item("list", 2, "c", None),
            set_item("list", 1, "b", None),
            set_item("list", 0, "a", Some("x")),
            push("list", "y", true),
        ],
    );
    let items = KeyItems::List(vec![bytes("y"), bytes("x")]);
    assert_eq!(elements(&store, "list"), items);
    let has_time = "EVAL \"return redis.call('PTTL', 'list') > 900000 and 1 or 0\" 0";
    assert_eq!(value(&store, has_time).to_text(), "1");
    apply(&store, &undo);
    assert_eq!(elements(&store, "list"), before);
    assert_eq!(value(&store, has_time).to_text(), "1");
}

fn a_change_keeps_the_expiry(product: Product) {
    let server = TestServer::start(product, &[]);
    let store = server.open();
    run(&store, "SET text one EX 1000");
    run(&store, "HSET hash f v g w");
    run(&store, "EXPIRE hash 1000");
    apply(&store, &[set_text("text", "one", "two")]);
    apply(&store, &[set_field("hash", "f", Some("v"), Some("x"))]);
    for key in ["text", "hash"] {
        let time = value(&store, &format!("TTL {key}")).as_integer().unwrap();
        assert!((900..=1000).contains(&time), "{time}");
    }
    // The fields of a hash can have their own times.
    if product == Product::Redis {
        run(&store, "HEXPIRE hash 1000 FIELDS 1 g");
        apply(&store, &[set_field("hash", "g", Some("w"), Some("y"))]);
        run(&store, "RENAME hash other");
        let fill = "local t = redis.call('HTTL', 'other', 'FIELDS', 1, 'g') return t[1]";
        let time = value(&store, &format!("EVAL \"{fill}\" 0")).as_integer();
        assert!((900..=1000).contains(&time.unwrap()), "{time:?}");
    }
    let keep = KeyChange::SetExpiry {
        name: name("text"),
        expires_in: None,
    };
    apply(&store, &[keep]);
    assert_eq!(value(&store, "TTL text").as_integer(), Some(-1));
}

/// Returns the seconds until the server deletes a field.
fn field_time(store: &DataStore, key: &str, field: &str) -> i64 {
    let script = "return redis.call('HTTL', KEYS[1], 'FIELDS', 1, ARGV[1])[1]";
    let time = value(store, &format!("EVAL \"{script}\" 1 {key} {field}"));
    time.as_integer().unwrap()
}

fn the_expiry_of_a_field_stays_or_prevents_the_change(product: Product) {
    let server = TestServer::start(product, &["--rename-command", "COMMAND", ""]);
    let store = server.open();
    run(&store, "HSET hash f v g w");
    run(&store, "HEXPIRE hash 1000 FIELDS 1 f");
    // The second change replaces a value that the first one wrote.
    let changes = [
        set_field("hash", "f", Some("v"), Some("x")),
        set_field("hash", "f", Some("x"), Some("y")),
        set_field("hash", "n", None, Some("z")),
    ];
    let undo = apply(&store, &changes);
    assert_eq!(value(&store, "HGET hash f").as_text(), Some("y"));
    assert!((900..=1000).contains(&field_time(&store, "hash", "f")));
    assert_eq!(field_time(&store, "hash", "n"), -1);
    apply(&store, &undo);
    assert_eq!(value(&store, "HGET hash f").as_text(), Some("v"));
    assert!((900..=1000).contains(&field_time(&store, "hash", "f")));

    // The server does not tell this user whether the field has an expiry.
    let limited = open_without(&server, "hpexpiretime");
    let change = set_field("hash", "f", Some("v"), Some("x"));
    let error = try_apply(&limited, &[change]).unwrap_err();
    assert!(
        matches!(&error, Error::NotPossible(text) if text.contains("expiry")),
        "{error:?}"
    );
    assert_eq!(value(&store, "HGET hash f").as_text(), Some("v"));
    // A new field has no expiry that the change can remove.
    apply(&limited, &[set_field("hash", "n", None, Some("z"))]);
}

fn a_new_name_of_a_field_keeps_the_expiry(product: Product) {
    let server = TestServer::start(product, &[]);
    let store = server.open();
    run(&store, "HSET hash short 1 long 2 other 3");
    run(&store, "HEXPIRE hash 1000 FIELDS 1 short");
    // The name `to` can belong to a field that the user deleted.
    let rename = |from: &str, to: &str, old: Option<&str>, value: &str| {
        let change = KeyChange::SetField {
            name: name("hash"),
            field: bytes(to),
            before: old.map(bytes),
            after: Some(bytes(value)),
            source: Some(bytes(from)),
        };
        apply(
            &store,
            &[change, set_field("hash", from, Some(value), None)],
        )
    };
    let time = |field: &str| field_time(&store, "hash", field);
    let is_short = |time: i64| (900..=1000).contains(&time);

    // No change can restore the expiry of the earlier name.
    assert_eq!(rename("short", "brief", None, "1"), []);
    assert!(is_short(time("brief")));
    assert_eq!(value(&store, "HEXISTS hash short").as_integer(), Some(0));

    let undo = rename("long", "tall", None, "2");
    assert_eq!(time("tall"), -1);
    apply(&store, &undo);
    assert_eq!(value(&store, "HGET hash long").as_text(), Some("2"));
    assert_eq!(time("long"), -1);

    // The expiry belongs to the value, and not to the name.
    assert_eq!(rename("brief", "other", Some("3"), "1"), []);
    assert!(is_short(time("other")));
    assert_eq!(rename("long", "other", Some("1"), "2"), []);
    assert_eq!(time("other"), -1);
    let hash = KeyItems::Hash(vec![(bytes("other"), bytes("2"))]);
    assert_eq!(elements(&store, "hash"), hash);

    // Each value keeps its own expiry if two fields exchange their names.
    run(&store, "HSET pair short 1 long 2");
    run(&store, "HEXPIRE pair 1000 FIELDS 1 short");
    let give = |to: &str, old: Option<&str>, value: &str, from: Option<&str>| KeyChange::SetField {
        name: name("pair"),
        field: bytes(to),
        before: old.map(bytes),
        after: Some(bytes(value)),
        source: from.map(bytes),
    };
    let check = |expected: &[(&str, &str, bool)]| {
        let KeyItems::Hash(mut fields) = elements(&store, "pair") else {
            panic!("the key is no hash");
        };
        fields.sort();
        let values = expected.iter();
        let values = values.map(|(field, text, _)| (bytes(field), bytes(text)));
        assert_eq!(fields, values.collect::<Vec<_>>());
        for (field, _, expires) in expected {
            let time = field_time(&store, "pair", field);
            assert_eq!(is_short(time), *expires, "{field}: {time}");
        }
    };
    let exchange = [
        give("short", Some("1"), "2", Some("long")),
        give("long", Some("2"), "1", Some("short")),
    ];
    assert_eq!(apply(&store, &exchange), []);
    check(&[("long", "1", true), ("short", "2", false)]);

    // An added value does not get the expiry of the earlier value with the same name.
    let replaced = [
        give("long", Some("1"), "9", None),
        give("tall", None, "1", Some("long")),
    ];
    assert_eq!(apply(&store, &replaced), []);
    check(&[
        ("long", "9", false),
        ("short", "2", false),
        ("tall", "1", true),
    ]);
}

fn a_change_without_an_exact_undo_gives_none(product: Product) {
    let server = TestServer::start(product, &[]);
    let store = server.open();
    fill(&store);
    run(&store, "SET short x EX 1000");
    run(&store, "SETRANGE large 20000000 x");
    let remove = KeyChange::RemoveEntry {
        name: name("stream"),
        id: "5-1".to_owned(),
    };
    for change in [
        remove.clone(),
        set_item("list", 1, "b", None),
        KeyChange::SetExpiry {
            name: name("short"),
            expires_in: Some(Duration::from_secs(2000)),
        },
        KeyChange::Delete {
            name: name("large"),
        },
    ] {
        // One missing undo removes the complete list.
        let other = push("list", "x", false);
        assert_eq!(apply(&store, &[other, change]), []);
    }
    let list = ["a", "a", "c", "x", "x", "x", "x"].map(bytes).to_vec();
    assert_eq!(elements(&store, "list"), KeyItems::List(list));
    let error = try_apply(&store, &[remove]).unwrap_err();
    assert!(matches!(error, Error::Conflict(_)), "{error:?}");
}

fn a_plan_runs_in_the_console(product: Product) {
    let server = TestServer::start(product, &[]);
    let store = server.open();
    fill(&store);
    let odd = KeyName(b"a b\xff\n\"#".to_vec());
    let create = KeyChange::Create {
        name: odd.clone(),
        items: KeyItems::Hash(vec![(b"\x00 '".to_vec(), bytes("日本"))]),
        expires_in: None,
    };
    let changes = [
        create,
        set_text("text", "one", "two words"),
        set_item("list", 2, "a", None),
        KeyChange::Delete { name: name("zset") },
    ];
    let plan = store.keys().unwrap().plan(&changes);
    assert!(plan.is_atomic);
    let text = plan.commands.join("\n");
    let console = store.console();
    let commands = console.plan(&text, 0..text.len());
    assert!(!commands.is_empty(), "{text}");
    for command in commands {
        let permit = store.permit().ok();
        let place = place(0);
        let control = Control::default();
        console
            .run(&command, Some(&place), 10, permit, &control, &mut |_| {})
            .unwrap_or_else(|error| panic!("{error}\n{}", command.text));
    }
    let hash = KeyItems::Hash(vec![(b"\x00 '".to_vec(), bytes("日本"))]);
    assert_eq!(content(&store, &odd).unwrap().items, hash);
    assert_eq!(elements(&store, "text"), KeyItems::Text(bytes("two words")));
    let list = ["a", "b", "c"].map(bytes).to_vec();
    assert_eq!(elements(&store, "list"), KeyItems::List(list));
    assert_eq!(content(&store, &name("zset")), None);
}
