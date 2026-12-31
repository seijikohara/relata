use yorozu_core::{Data, KeyEntry, KeyKind, ServerError, StreamEntry, TypeName};

use super::*;

fn text(items: KeyItems, expires_in: Option<Duration>) -> serde_json::Value {
    let mut file = Vec::new();
    let content = KeyContent {
        entry: KeyEntry {
            name: KeyName(b"a\xff".to_vec()),
            kind: match items {
                KeyItems::Unknown => KeyKind::Unknown(TypeName::new("TSDB-TYPE")),
                _ => items.kind(),
            },
            expires_in,
            length: None,
            memory: None,
        },
        items,
        next: None,
    };
    write_key(&mut file, &content).unwrap();
    serde_json::from_slice(&file).unwrap()
}

fn value(items: KeyItems) -> String {
    text(items, None)["value"].to_string()
}

#[test]
fn a_key_has_its_name_its_type_and_its_time() {
    let key = text(
        KeyItems::Text(b"x\"\n".to_vec()),
        Some(Duration::from_millis(1_500)),
    );
    assert_eq!(key["key"]["base64"], "Yf8=");
    assert_eq!(key["type"], "string");
    assert_eq!(key["ttl"], 2);
    assert_eq!(key["value"], "x\"\n");
    let key = text(KeyItems::Unknown, None);
    assert_eq!(key["type"], "TSDB-TYPE");
    assert!(key["ttl"].is_null());
    assert!(key["value"].is_null());
}

#[test]
fn every_type_has_a_form() {
    let pair = |name: &[u8], value: &[u8]| (name.to_vec(), value.to_vec());
    assert_eq!(
        value(KeyItems::Set(vec![b"a".to_vec(), b"\xfb\xff\xfe".to_vec()])),
        r#"["a",{"base64":"+//+"}]"#
    );
    let scores = vec![
        (b"a".to_vec(), "1.5".to_owned()),
        (b"b".to_vec(), "inf".to_owned()),
    ];
    assert_eq!(
        value(KeyItems::SortedSet(scores)),
        r#"[{"value":"a","score":1.5},{"value":"b","score":"inf"}]"#
    );
    assert_eq!(
        value(KeyItems::Hash(vec![pair(b"f", b"1")])),
        r#"{"f":"1"}"#
    );
    assert_eq!(
        value(KeyItems::Hash(vec![pair(b"\xff", b"1")])),
        r#"[{"name":{"base64":"/w=="},"value":"1"}]"#
    );
    let entry = StreamEntry {
        id: "1-0".to_owned(),
        fields: vec![pair(b"f", b"1"), pair(b"f", b"2")],
    };
    assert_eq!(
        value(KeyItems::Stream(vec![entry])),
        r#"[{"id":"1-0","fields":[{"name":"f","value":"1"},{"name":"f","value":"2"}]}]"#
    );
    let document = Data::Object(vec![("a".to_owned(), Data::Number("1.50".to_owned()))]);
    assert_eq!(value(KeyItems::Json(document)), r#"{"a":1.50}"#);
}

#[test]
fn a_refusal_names_its_key() {
    let error = |code: &str| {
        Error::Server(ServerError {
            code: code.to_owned(),
            message: "No permissions to access a key".to_owned(),
            ..ServerError::default()
        })
    };
    assert_eq!(
        name_key(error("NOPERM"), &KeyName::new("salary")).to_string(),
        "The key salary: No permissions to access a key (NOPERM)"
    );
    let other = Error::ConnectionLost("the end".to_owned());
    assert_eq!(name_key(other.clone(), &KeyName::new("salary")), other);
}

#[test]
fn a_failure_keeps_the_earlier_file() {
    let folder = tempfile::tempdir().unwrap();
    let path = folder.path().join("keys.json");
    write_bytes(b"earlier", &path, &Control::default()).unwrap();
    let result: Result<(), Error> = replace_file(&path, &Control::default(), |file| {
        write(file, b"new")?;
        Err(Error::ConnectionLost(String::new()))
    });
    assert_eq!(result, Err(Error::ConnectionLost(String::new())));
    assert_eq!(std::fs::read(&path).unwrap(), b"earlier");
    assert_eq!(std::fs::read_dir(folder.path()).unwrap().count(), 1);
}

#[test]
fn a_stop_after_the_last_part_leaves_no_file() {
    let folder = tempfile::tempdir().unwrap();
    let control = Control::default();
    control.cancel();
    let result = write_bytes(b"new", &folder.path().join("value.txt"), &control);
    assert_eq!(result, Err(Error::Canceled));
    assert_eq!(std::fs::read_dir(folder.path()).unwrap().count(), 0);
}
