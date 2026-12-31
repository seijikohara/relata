use super::*;

fn index() -> Place {
    Place::new(PlaceKind::Index, ["orders"])
}

fn parse(text: &str) -> Data {
    Data::parse(text).unwrap()
}

fn saved(place: &Place, hit: &str) -> Document {
    document(place, &mut parse(hit))
}

fn replace_text(before: Document, after: &str) -> Result<Vec<String>, Error> {
    let after = parse(after);
    write_changes(&index(), &[DocumentChange::Replace { before, after }])
}

const HIT: &str = r#"{"_index": "orders", "_id": "a/1", "_score": null, "_seq_no": 12,
    "_primary_term": 1, "_routing": "mina k", "_source": {"n": 1.10, "a": {"b": [1]}},
    "sort": [4]}"#;

#[test]
fn a_document_starts_with_its_identifiers() {
    let document = saved(&index(), HIT);
    assert_eq!(
        document.id.to_text(),
        r#"{"_id": "a/1", "_routing": "mina k"}"#
    );
    assert_eq!(document.version.as_deref(), Some("12/1"));
    assert_eq!(
        document.value.to_text(),
        r#"{"_id": "a/1", "_routing": "mina k", "n": 1.10, "a": {"b": [1]}}"#
    );
    let alias = Place::new(PlaceKind::Alias, ["shop"]);
    let document = saved(&alias, HIT);
    assert_eq!(
        document.id.to_text(),
        r#"{"_index": "orders", "_id": "a/1", "_routing": "mina k"}"#
    );
    let start = r#"{"_index": "orders", "_id": "a/1", "_routing": "mina k", "n""#;
    assert!(document.value.to_text().starts_with(start));

    let hit = r#"{"_index": "orders", "_id": "1", "_source": {"a": 1, "_inference_fields": {}}}"#;
    assert_eq!(
        saved(&index(), hit).value.to_text(),
        r#"{"_id": "1", "a": 1}"#
    );
    let hit = r#"{"_index": "orders", "_id": "1"}"#;
    assert_eq!(saved(&index(), hit).value.to_text(), r#"{"_id": "1"}"#);
}

#[test]
fn a_document_without_a_routing_keeps_its_short_identifier() {
    let hit = r#"{"_index": "orders", "_id": "a/1", "_seq_no": 1, "_primary_term": 1,
        "_source": {}}"#;
    assert_eq!(saved(&index(), hit).id, Data::text("a/1"));
    let alias = Place::new(PlaceKind::Alias, ["shop"]);
    assert_eq!(
        saved(&alias, hit).id.to_text(),
        r#"{"_index": "orders", "_id": "a/1"}"#
    );
}

#[test]
fn the_identifier_decides_about_the_routing() {
    let alias = Place::new(PlaceKind::Alias, ["shop"]);
    let hit = r#"{"_index": "orders", "_id": "a/1", "_seq_no": 1, "_primary_term": 1,
        "_source": {}}"#;
    for place in [index(), alias] {
        // Without the routing, the server would delete the document of another shard.
        for (hit, end) in [(HIT, "&routing=mina%20k"), (hit, "&if_primary_term=1")] {
            let delete = DocumentChange::Delete(saved(&place, hit));
            let requests = write_changes(&place, &[delete]).unwrap();
            assert!(requests[0].ends_with(end), "{requests:?}");
        }
    }
}

#[test]
fn a_change_contains_the_version_that_the_user_saw() {
    let document = saved(&index(), HIT);
    let after = r#"{"_id": "a/1", "_routing": "mina k", "n": 2, "a": {"b": [1]}}"#;
    let request = "PUT /orders/_doc/a%2F1?if_seq_no=12&if_primary_term=1&routing=mina%20k\n\
                   {\n  \"n\": 2,\n  \"a\": {\"b\": [1]}\n}";
    assert_eq!(replace_text(document.clone(), after).unwrap(), [request]);
    let delete = DocumentChange::Delete(document.clone());
    assert_eq!(
        write_changes(&index(), &[delete]).unwrap(),
        ["DELETE /orders/_doc/a%2F1?if_seq_no=12&if_primary_term=1&routing=mina%20k"]
    );
    // The same content needs no request.
    let same = document.value.to_text();
    assert!(replace_text(document.clone(), &same).unwrap().is_empty());
    let unknown = Document {
        version: None,
        ..document
    };
    assert!(replace_text(unknown, after).is_err());
}

#[test]
fn the_identifiers_cannot_change() {
    for after in [
        r#"{"_id": "2", "_routing": "mina k", "n": 1}"#,
        r#"{"_id": "a/1", "n": 1}"#,
        r#"{"_index": "other", "_id": "a/1", "_routing": "mina k", "n": 1}"#,
        r#"{"_routing": "mina k", "n": 1}"#,
    ] {
        let error = replace_text(saved(&index(), HIT), after).unwrap_err();
        assert!(error.to_string().contains("cannot change"), "{error}");
    }
}

#[test]
fn a_new_document_gets_an_identifier() {
    let settled = settle(parse("{n: 1}"), true).unwrap();
    let id = json::text_at(&settled, &["_id"]).unwrap().to_owned();
    assert_eq!(id.len(), 20);
    assert_eq!(id, encode(&id));
    assert_ne!(new_id(), id);
    assert_eq!(settle(settled.clone(), true), Ok(settled.clone()));
    assert_eq!(settle(parse("{n: 1}"), false), Ok(parse("{n: 1}")));
    let copy = settle(parse(r#"{_index: "a", _id: null, n: 1}"#), true).unwrap();
    let names: Vec<&str> = copy
        .fields()
        .unwrap()
        .iter()
        .map(|(name, _)| name.as_str())
        .collect();
    assert_eq!(names, ["_index", "_id", "n"]);
    for text in ["[1]", "{_id: 5}", "{_id: \"\"}", "{at: Date(\"2026\")}"] {
        assert!(settle(parse(text), true).is_err(), "{text}");
    }

    let insert = |place: &Place, value: &Data| {
        write_changes(place, &[DocumentChange::Insert(value.clone())])
    };
    let expected = format!("PUT /orders/_create/{id}\n{{\n  \"n\": 1\n}}");
    assert_eq!(insert(&index(), &settled).unwrap(), [expected]);
    assert!(insert(&index(), &parse("{n: 1}")).is_err());
    assert!(insert(&index(), &parse(r#"{_index: "a", _id: "1"}"#)).is_err());
}

#[test]
fn a_new_document_goes_to_the_right_name() {
    let value = parse(r#"{_index: ".ds-logs-1", _id: "1", n: 1}"#);
    for (kind, start) in [
        (PlaceKind::Alias, "PUT /.ds-logs-1/_create/1\n"),
        (PlaceKind::DataStream, "PUT /shop/_create/1\n"),
    ] {
        let place = Place::new(kind, ["shop"]);
        let change = DocumentChange::Insert(value.clone());
        let texts = write_changes(&place, &[change]).unwrap();
        assert!(texts[0].starts_with(start), "{}", texts[0]);
    }
}

#[test]
fn the_reversal_uses_the_new_version() {
    let answer = parse(
        r#"{"_index": "orders-2", "_id": "1", "_version": 2, "result": "updated",
            "_shards": {}, "_seq_no": 13, "_primary_term": 2}"#,
    );
    let alias = Place::new(PlaceKind::Alias, ["shop"]);
    let insert = DocumentChange::Insert(parse(r#"{_id: "1", n: 1}"#));
    let Some(DocumentChange::Delete(document)) = undo(&alias, &insert, Some(&answer), None) else {
        panic!("the reversal of a new document deletes it");
    };
    assert_eq!(document.version.as_deref(), Some("13/2"));
    assert_eq!(
        document.id.to_text(),
        r#"{"_index": "orders-2", "_id": "1"}"#
    );
    let value = r#"{"_index": "orders-2", "_id": "1", "n": 1}"#;
    assert_eq!(document.value.to_text(), value);

    let before = saved(&index(), HIT);
    let after = parse(r#"{"_id": "a/1", "_routing": "mina k", "n": 2}"#);
    let replace = DocumentChange::Replace {
        before: before.clone(),
        after: after.clone(),
    };
    let expected = DocumentChange::Replace {
        before: Document {
            id: before.id.clone(),
            value: after,
            version: Some("13/2".to_owned()),
        },
        after: before.value.clone(),
    };
    assert_eq!(
        undo(&index(), &replace, Some(&answer), None),
        Some(expected)
    );
    let delete = DocumentChange::Delete(before.clone());
    let expected = DocumentChange::Insert(before.value);
    assert_eq!(undo(&index(), &delete, Some(&answer), None), Some(expected));
}
