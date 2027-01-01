use super::*;
use crate::TypeName;

fn entry(kind: KeyKind, length: u64, memory: u64) -> KeyEntry {
    KeyEntry {
        name: KeyName::new("k"),
        kind,
        expires_in: None,
        length: Some(length),
        memory: Some(memory),
    }
}

fn bulk(text: &str) -> Value {
    Value::BulkString(text.into())
}

fn list(items: impl IntoIterator<Item = Value>) -> Value {
    Value::Array(items.into_iter().collect())
}

/// Returns the words of a request.
fn words(entry: &KeyEntry, position: &str) -> String {
    let request = request(entry, position).unwrap();
    let words = request.args_iter().map(|word| match word {
        redis::Arg::Simple(word) => String::from_utf8_lossy(word).into_owned(),
        _ => String::new(),
    });
    words.collect::<Vec<_>>().join(" ")
}

#[test]
fn a_part_has_a_size() {
    let small = |kind| entry(kind, 2_000, 20_000);
    assert_eq!(words(&small(KeyKind::Text), "0"), "GETRANGE k 0 1048575");
    assert_eq!(words(&small(KeyKind::List), "500"), "LRANGE k 500 999");
    assert_eq!(words(&small(KeyKind::Hash), "17"), "HSCAN k 17 COUNT 500");
    assert_eq!(
        words(&small(KeyKind::SortedSet), "0"),
        "ZRANGE k 0 499 WITHSCORES"
    );
    assert_eq!(
        words(&small(KeyKind::Stream), "0"),
        "XREVRANGE k + - COUNT 500"
    );
    for kind in [
        KeyKind::Unknown(TypeName::new("TSDB-TYPE")),
        KeyKind::Hidden,
    ] {
        assert_eq!(request(&small(kind), "0").map(|_| ()), None);
    }
    // An element has 4 MB.
    let large = entry(KeyKind::List, 10, 40 * 1024 * 1024);
    assert_eq!(words(&large, "0"), "LRANGE k 0 1");
}

#[test]
fn a_part_shows_where_the_next_one_starts() {
    let entry = entry(KeyKind::List, 3, 100);
    let answer = || list([bulk("a"), bulk("b")]);
    let (items, next) = part(&entry, "0", answer()).unwrap();
    assert_eq!(items, KeyItems::List(vec![b"a".into(), b"b".into()]));
    assert_eq!(next.as_deref(), Some("2"));
    assert_eq!(part(&entry, "1", answer()).unwrap().1, None);
    // The list became shorter.
    assert_eq!(part(&entry, "2", list([])).unwrap().1, None);
}

#[test]
fn both_protocols_give_the_same_elements() {
    let hash = entry(KeyKind::Hash, 1, 10);
    let expected = KeyItems::Hash(vec![(b"f".into(), b"v".into())]);
    let answer = list([bulk("0"), list([bulk("f"), bulk("v")])]);
    assert_eq!(part(&hash, "0", answer).unwrap(), (expected, None));

    let set = entry(KeyKind::SortedSet, 1, 10);
    let expected = KeyItems::SortedSet(vec![(b"m".into(), "0.1".to_owned())]);
    let old = list([bulk("m"), bulk("0.10000000000000001")]);
    let new = list([list([bulk("m"), Value::Double(0.1)])]);
    assert_eq!(part(&set, "0", old).unwrap().0, expected);
    assert_eq!(part(&set, "0", new).unwrap().0, expected);
}

#[test]
fn a_stream_continues_before_the_last_entry() {
    assert_eq!(previous("5-3").as_deref(), Some("5-2"));
    assert_eq!(previous("5-0"), Some(format!("4-{}", u64::MAX)));
    assert_eq!(previous("0-0"), None);
    let stream = entry(KeyKind::Stream, 1, 10);
    let answer = list([list([bulk("5-1"), list([bulk("f"), bulk("v")])])]);
    let (items, next) = part(&stream, "0", answer).unwrap();
    assert_eq!(
        items,
        KeyItems::Stream(vec![StreamEntry {
            id: "5-1".to_owned(),
            fields: vec![(b"f".into(), b"v".into())],
        }])
    );
    assert_eq!(next, None);
}

#[test]
fn a_document_with_other_bytes_cannot_change() {
    let text = "{\"a\": \"日本\"}";
    assert_eq!(exact_document(&bulk(text)), document(&bulk(text)));
    let answer = Value::BulkString(b"{\"a\": \"\xff\"}".to_vec());
    assert!(document(&answer).is_ok());
    let error = exact_document(&answer).unwrap_err();
    assert!(
        matches!(&error, Error::NotPossible(text) if text.contains("UTF-8")),
        "{error:?}"
    );
}

#[test]
fn a_document_keeps_its_digits() {
    let answer = bulk(r#"{"b":1.10,"a":[12345678901234567890]}"#);
    let (items, _) = part(&entry(KeyKind::Json, 0, 0), "0", answer).unwrap();
    let KeyItems::Json(document) = items else {
        panic!("{items:?} is no document");
    };
    assert_eq!(
        document.to_text(),
        r#"{"b": 1.10, "a": [12345678901234567890]}"#
    );
}
