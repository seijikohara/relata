//! Changes documents.

use yorozu_core::{
    ChangeReport, Control, Data, DataStore, Document, DocumentChange, DocumentQuery, Error, Place,
    PlaceKind,
};

use super::{TestServer, all, find, index, read};

fn parse(text: &str) -> Data {
    Data::parse(text).unwrap()
}

fn apply(
    store: &DataStore,
    place: &Place,
    changes: &[DocumentChange],
) -> Result<ChangeReport<DocumentChange>, Error> {
    let documents = store.documents().unwrap();
    documents.apply(place, changes, store.permit().unwrap(), &Control::default())
}

fn insert(store: &DataStore, text: &str) -> DocumentChange {
    let documents = store.documents().unwrap();
    DocumentChange::Insert(documents.settle(parse(text), true).unwrap())
}

/// Returns a change of the field `n` of a document.
fn set(before: &Document, n: i64) -> DocumentChange {
    let mut after = before.value.clone();
    if let Data::Object(fields) = &mut after {
        let (_, value) = fields.iter_mut().find(|(name, _)| name == "n").unwrap();
        *value = Data::integer(n);
    }
    DocumentChange::Replace {
        before: before.clone(),
        after,
    }
}

/// Returns the content of all documents in the order of their texts.
fn contents(store: &DataStore, place: &Place) -> Vec<String> {
    let documents = read(store, place, &all()).into_iter();
    let mut texts: Vec<String> = documents.map(|document| document.value.to_text()).collect();
    texts.sort_unstable();
    texts
}

#[test]
#[ignore = "needs a server, see docs/development.md"]
fn each_change_has_a_reversal() {
    let server = TestServer::shared();
    let store = server.open();
    let place = index("changed");
    // An automatic refresh would hide a missing one.
    let settings = r#"{"settings": {"refresh_interval": "-1"}}"#;
    server.send("PUT", "/changed", settings);
    server.fill(
        "changed",
        [
            ("1", r#"{"n": 1, "price": 12345678901234567890.10}"#),
            ("2", r#"{"n": 2}"#),
        ]
        .map(|(id, text)| (id.to_owned(), text.to_owned())),
    );
    let start = contents(&store, &place);
    let one = find(&store, &place, "1").unwrap();
    let two = find(&store, &place, "2").unwrap();
    let changes = [
        insert(&store, "{n: 3}"),
        insert(&store, r#"{_id: "受注/№ 7?#%", _routing: "a b", n: 7}"#),
        set(&one, 10),
        DocumentChange::Delete(two),
    ];
    let report = apply(&store, &place, &changes).unwrap();
    assert_eq!((report.applied, &report.failure), (4, &None));
    let changed = contents(&store, &place);
    assert_eq!(changed.len(), 3);
    assert!(changed.contains(&r#"{"_id": "1", "n": 10, "price": 12345678901234567890.10}"#.into()));
    let japanese = r#"{"_id": "受注/№ 7?#%", "_routing": "a b", "n": 7}"#;
    assert!(changed.contains(&japanese.to_owned()), "{changed:?}");

    let undone = apply(&store, &place, &report.undo).unwrap();
    assert_eq!((undone.applied, &undone.failure), (4, &None));
    assert_eq!(contents(&store, &place), start);
    let repeated = apply(&store, &place, &undone.undo).unwrap();
    assert_eq!((repeated.applied, &repeated.failure), (4, &None));
    assert_eq!(contents(&store, &place), changed);

    let same = DocumentChange::Replace {
        after: one.value.clone(),
        before: one,
    };
    let report = apply(&store, &place, &[same]).unwrap();
    assert_eq!((report.applied, report.undo.len()), (1, 0));
}

/// Adds a document with an identifier that the index already contains. Returns the routing,
/// which selects another shard.
fn add_twin(server: &TestServer, index: &str, id: &str, content: &str) -> String {
    let mut routings = (0..100).map(|n| format!("r{n}"));
    let is_added = |routing: &String| {
        let path = format!("/{index}/_create/{id}?refresh=true&routing={routing}");
        match server.try_send("PUT", &path, content) {
            (201, _) => true,
            // The routing selects the shard of the first document.
            (409, _) => false,
            answer => panic!("{answer:?}"),
        }
    };
    routings.find(is_added).unwrap()
}

#[test]
#[ignore = "needs a server, see docs/development.md"]
fn a_change_concerns_only_the_document_with_the_routing() {
    let server = TestServer::shared();
    let store = server.open();
    let body = r#"{"settings": {"number_of_shards": 5}, "aliases": {"twin-alias": {}}}"#;
    server.send("PUT", "/twins", body);
    server.fill("twins", [("1".to_owned(), r#"{"n": 1}"#.to_owned())]);
    let routing = add_twin(&server, "twins", "1", r#"{"n": 2}"#);
    let plain = "{bool: {must_not: [{exists: {field: '_routing'}}]}}".to_owned();
    let routed = format!("{{term: {{_routing: '{routing}'}}}}");
    for place in [index("twins"), Place::new(PlaceKind::Alias, ["twin-alias"])] {
        // The conditions are the ones of the window for a conflict.
        let read_one = |filter: &String| {
            let filter = format!("{{bool: {{filter: [{{ids: {{values: ['1']}}}}, {filter}]}}}}");
            let mut found = read(&store, &place, &DocumentQuery { filter, ..all() });
            assert_eq!(found.len(), 1, "{found:?}");
            found.remove(0)
        };
        let start = contents(&store, &place);
        assert_eq!(start.len(), 2);
        for (own, other) in [(&plain, &routed), (&routed, &plain)] {
            let rest = read_one(other).value.to_text();
            for is_deletion in [true, false] {
                let present = read_one(own);
                assert_ne!(present.id, read_one(other).id);
                let change = match is_deletion {
                    true => DocumentChange::Delete(present),
                    false => set(&present, 7),
                };
                let report = apply(&store, &place, &[change]).unwrap();
                assert_eq!((report.applied, &report.failure), (1, &None));
                assert_eq!(read_one(other).value.to_text(), rest);
                let count = if is_deletion { 1 } else { 2 };
                assert_eq!(contents(&store, &place).len(), count);
                let undone = apply(&store, &place, &report.undo).unwrap();
                assert_eq!((undone.applied, &undone.failure), (1, &None));
                assert_eq!(contents(&store, &place), start);
            }
            // The version of the other document is no protection for a missing document.
            let present = read_one(own);
            let deletion = DocumentChange::Delete(present.clone());
            let report = apply(&store, &place, &[deletion]).unwrap();
            for change in [set(&present, 5), DocumentChange::Delete(present)] {
                let error = apply(&store, &place, &[change]).unwrap_err();
                assert!(matches!(error, Error::Conflict(_)), "{error:?}");
            }
            assert_eq!(read_one(other).value.to_text(), rest);
            apply(&store, &place, &report.undo).unwrap();
        }
    }
}

#[test]
#[ignore = "needs a server, see docs/development.md"]
fn a_change_of_another_user_is_a_conflict() {
    let server = TestServer::shared();
    let store = server.open();
    let place = index("contested");
    server.send("PUT", "/contested", "{}");
    server.fill(
        "contested",
        (1..=3).map(|n| (n.to_string(), format!("{{\"n\": {n}}}"))),
    );
    let [one, two, three] = ["1", "2", "3"].map(|id| find(&store, &place, id).unwrap());
    server.send("PUT", "/contested/_doc/2?refresh=true", r#"{"n": 20}"#);
    server.send("DELETE", "/contested/_doc/3?refresh=true", "");
    for change in [
        set(&two, 5),
        DocumentChange::Delete(two.clone()),
        set(&three, 5),
        DocumentChange::Delete(three),
    ] {
        let error = apply(&store, &place, &[change]).unwrap_err();
        assert!(matches!(error, Error::Conflict(_)), "{error:?}");
    }
    let report = apply(
        &store,
        &place,
        &[set(&one, 5), set(&two, 5), insert(&store, "{n: 9}")],
    );
    let report = report.unwrap();
    assert_eq!(report.applied, 1);
    assert_eq!(
        report.failure,
        Some(Error::Conflict("the document \"2\"".to_owned()))
    );
    let expected = [r#"{"_id": "1", "n": 5}"#, r#"{"_id": "2", "n": 20}"#];
    assert_eq!(contents(&store, &place), expected);
    apply(&store, &place, &report.undo).unwrap();
    assert_eq!(contents(&store, &place)[0], r#"{"_id": "1", "n": 1}"#);

    let error = apply(&store, &place, &[insert(&store, r#"{_id: "1"}"#)]).unwrap_err();
    assert!(error.to_string().contains("already contains"), "{error}");
    let error = apply(&store, &place, &[insert(&store, r#"{n: {a: 1}}"#)]).unwrap_err();
    assert!(matches!(error, Error::Server(_)), "{error:?}");
}

#[test]
#[ignore = "needs a server, see docs/development.md"]
fn a_new_index_with_the_same_name_is_a_conflict() {
    let server = TestServer::shared();
    let store = server.open();
    let place = index("renewed");
    let create = |n: i64| {
        server.send(
            "PUT",
            "/renewed",
            r#"{"settings": {"number_of_shards": 1}}"#,
        );
        server.fill("renewed", [("1".to_owned(), format!("{{\"n\": {n}}}"))]);
    };
    create(1);
    let old = find(&store, &place, "1").unwrap();
    server.send("DELETE", "/renewed", "");
    create(100);
    let new = find(&store, &place, "1").unwrap();
    // The conditions of the server cannot see the difference.
    assert_eq!(old.version, new.version);
    for change in [set(&old, 5), DocumentChange::Delete(old)] {
        let error = apply(&store, &place, &[change]).unwrap_err();
        assert_eq!(error, Error::Conflict("the document \"1\"".to_owned()));
    }
    assert_eq!(contents(&store, &place), [r#"{"_id": "1", "n": 100}"#]);
    let report = apply(&store, &place, &[set(&new, 5)]).unwrap();
    assert_eq!((report.applied, report.failure), (1, None));
}

#[test]
#[ignore = "needs a server, see docs/development.md"]
fn a_content_that_the_server_changes_has_a_reversal() {
    let server = TestServer::shared();
    let store = server.open();
    let place = index("processed");
    let pipeline = r#"{"processors": [{"set": {"field": "copy", "value": "{{n}}"}}]}"#;
    server.send("PUT", "/_ingest/pipeline/processed", pipeline);
    let settings = r#"{"settings": {"index.default_pipeline": "processed"}}"#;
    server.send("PUT", "/processed", settings);
    server.fill("processed", [("1".to_owned(), r#"{"n": 1}"#.to_owned())]);
    let start = contents(&store, &place);
    let one = find(&store, &place, "1").unwrap();
    let changes = [set(&one, 2), insert(&store, r#"{_id: "2", n: 3}"#)];
    let report = apply(&store, &place, &changes).unwrap();
    assert_eq!((report.applied, &report.failure), (2, &None));
    assert!(contents(&store, &place)[0].contains(r#""copy": "2""#));
    let undone = apply(&store, &place, &report.undo).unwrap();
    assert_eq!((undone.applied, &undone.failure), (2, &None));
    assert_eq!(contents(&store, &place), start);
}

#[test]
#[ignore = "needs a server, see docs/development.md"]
fn an_alias_with_a_routing_has_a_reversal() {
    let server = TestServer::shared();
    let store = server.open();
    let body = r#"{"settings": {"number_of_shards": 5},
        "aliases": {"routed": {"routing": "north 1"}}}"#;
    server.send("PUT", "/routed-1", body);
    let place = Place::new(PlaceKind::Alias, ["routed"]);
    // Without the routing, most of the documents belong to another shard.
    let changes: Vec<DocumentChange> = (0..8)
        .map(|n| insert(&store, &format!("{{_id: \"{n}\", n: {n}}}")))
        .collect();
    let report = apply(&store, &place, &changes).unwrap();
    assert_eq!((report.applied, &report.failure), (8, &None));
    let changed = contents(&store, &place);
    assert_eq!(changed.len(), 8);
    assert!(
        changed[0].contains(r#""_routing": "north 1""#),
        "{changed:?}"
    );
    let undone = apply(&store, &place, &report.undo).unwrap();
    assert_eq!((undone.applied, &undone.failure), (8, &None));
    assert!(contents(&store, &place).is_empty());
    let repeated = apply(&store, &place, &undone.undo).unwrap();
    assert_eq!((repeated.applied, &repeated.failure), (8, &None));
    assert_eq!(contents(&store, &place), changed);
}

#[test]
#[ignore = "needs a server, see docs/development.md"]
fn a_document_of_an_alias_and_of_a_data_stream_can_change() {
    let server = TestServer::shared();
    let store = server.open();
    for name in ["part-1", "part-2"] {
        server.send("PUT", &format!("/{name}"), "{}");
        server.fill(name, [("x".to_owned(), r#"{"n": 1}"#.to_owned())]);
    }
    server.send(
        "POST",
        "/_aliases",
        r#"{"actions": [{"add": {"index": "part-1", "alias": "parts"}},
            {"add": {"index": "part-2", "alias": "parts", "is_write_index": true}}]}"#,
    );
    let template = r#"{"index_patterns": ["measures*"], "data_stream": {}}"#;
    server.send("PUT", "/_index_template/measures", template);
    server.send("PUT", "/_data_stream/measures", "");
    let content = r#"{"@timestamp": "2026-12-31T00:00:00Z", "n": 1}"#;
    server.send("PUT", "/measures/_create/x?refresh=true", content);

    for (place, new) in [
        (Place::new(PlaceKind::Alias, ["parts"]), "{n: 5}"),
        (
            Place::new(PlaceKind::DataStream, ["measures"]),
            r#"{"@timestamp": "2026-12-31T01:00:00Z", n: 5}"#,
        ),
    ] {
        let start = contents(&store, &place);
        let documents = read(&store, &place, &all());
        let first = &documents[0];
        let changes = [set(first, 7), insert(&store, new)];
        let report = apply(&store, &place, &changes).unwrap();
        assert_eq!((report.applied, &report.failure), (2, &None), "{place:?}");
        let changed = contents(&store, &place);
        assert_eq!(changed.len(), start.len() + 1);
        assert_eq!(
            changed
                .iter()
                .filter(|text| text.contains("\"n\": 7"))
                .count(),
            1
        );
        let undone = apply(&store, &place, &report.undo).unwrap();
        assert_eq!((undone.applied, &undone.failure), (2, &None), "{place:?}");
        assert_eq!(contents(&store, &place), start);

        let document = read(&store, &place, &all()).remove(0);
        let report = apply(&store, &place, &[DocumentChange::Delete(document)]).unwrap();
        assert_eq!(contents(&store, &place).len(), start.len() - 1);
        let undone = apply(&store, &place, &report.undo).unwrap();
        assert_eq!((undone.applied, &undone.failure), (1, &None), "{place:?}");
        assert_eq!(contents(&store, &place), start);
    }
}

#[test]
#[ignore = "needs a server, see docs/development.md"]
fn only_the_newest_index_of_a_data_stream_gets_its_documents_back() {
    let server = TestServer::shared();
    let store = server.open();
    let template = r#"{"index_patterns": ["rolled*"], "data_stream": {}}"#;
    server.send("PUT", "/_index_template/rolled", template);
    server.send("PUT", "/_data_stream/rolled", "");
    let content = r#"{"@timestamp": "2026-12-31T00:00:00Z", "n": 1}"#;
    for id in ["old", "new"] {
        let path = format!("/rolled/_create/{id}?refresh=true");
        server.send("PUT", &path, content);
        if id == "old" {
            server.send("POST", "/rolled/_rollover", "");
        }
    }
    let place = Place::new(PlaceKind::DataStream, ["rolled"]);
    let start = contents(&store, &place);
    assert_eq!(start.len(), 2);
    let new = find(&store, &place, "new").unwrap();
    let report = apply(&store, &place, &[DocumentChange::Delete(new)]).unwrap();
    assert_eq!((report.applied, report.undo.len()), (1, 1));
    let undone = apply(&store, &place, &report.undo).unwrap();
    assert_eq!((undone.applied, &undone.failure), (1, &None));
    assert_eq!(contents(&store, &place), start);
    // The server would store the document in the newest index.
    let old = find(&store, &place, "old").unwrap();
    let report = apply(&store, &place, &[DocumentChange::Delete(old)]).unwrap();
    assert_eq!((report.applied, report.undo.len()), (1, 0));
    assert_eq!(contents(&store, &place).len(), 1);
}

#[test]
#[ignore = "needs a server, see docs/development.md"]
fn an_index_of_a_data_stream_gets_no_document_back() {
    let server = TestServer::shared();
    let store = server.open();
    let template = r#"{"index_patterns": ["held*"], "data_stream": {}}"#;
    server.send("PUT", "/_index_template/held", template);
    server.send("PUT", "/_data_stream/held", "");
    let content = r#"{"@timestamp": "2026-12-31T00:00:00Z", "n": 1}"#;
    server.send("PUT", "/held/_create/1?refresh=true", content);
    let stream = Place::new(PlaceKind::DataStream, ["held"]);
    let document = find(&store, &stream, "1").unwrap();
    let name = document.value.get("_index").unwrap().as_text().unwrap();
    let answer = server.send("GET", &format!("/{name}"), "");
    let owner = answer.get(name).unwrap().get("data_stream");
    assert_eq!(owner, Some(&Data::text("held")));

    let place = index(name);
    let document = find(&store, &place, "1").unwrap();
    let report = apply(&store, &place, &[DocumentChange::Delete(document)]).unwrap();
    assert_eq!((report.applied, &report.failure), (1, &None));
    assert!(report.undo.is_empty(), "{:?}", report.undo);
    assert!(contents(&store, &place).is_empty());
    // The server refuses the request that would restore the document.
    let path = format!("/{name}/_create/1");
    let (status, answer) = server.try_send("PUT", &path, content);
    assert!(status >= 400, "{status} {answer}");
}

#[test]
#[ignore = "needs a server, see docs/development.md"]
fn an_index_without_its_content_protects_the_documents() {
    let server = TestServer::shared();
    let store = server.open();
    for (name, source) in [
        ("sourceless", r#"{"enabled": false}"#),
        ("partial", r#"{"excludes": ["secret"]}"#),
    ] {
        let place = index(name);
        let mapping = format!("{{\"mappings\": {{\"_source\": {source}}}}}");
        server.send("PUT", &format!("/{name}"), &mapping);
        let content = r#"{"n": 1, "secret": 2}"#.to_owned();
        server.fill(name, [("1".to_owned(), content)]);
        let document = find(&store, &place, "1").unwrap();
        assert!(document.value.get("secret").is_none());
        let after = parse(r#"{"_id": "1", "n": 2}"#);
        let change = DocumentChange::Replace {
            before: document.clone(),
            after,
        };
        let error = apply(&store, &place, &[change]).unwrap_err();
        assert!(matches!(error, Error::NotPossible(_)), "{error:?}");
        let report = apply(&store, &place, &[DocumentChange::Delete(document)]).unwrap();
        assert_eq!((report.applied, report.undo.len()), (1, 0));
    }
}

#[test]
#[ignore = "needs a server, see docs/development.md"]
fn a_missing_index_stays_missing() {
    let server = TestServer::shared();
    let store = server.open();
    let error = apply(&store, &index("absent"), &[insert(&store, "{n: 1}")]).unwrap_err();
    let Error::Server(problem) = &error else {
        panic!("{error:?}");
    };
    assert_eq!(problem.code, "index_not_found_exception");
    assert_eq!(server.try_send("GET", "/absent", "").0, 404);
}

#[test]
#[ignore = "needs a server, see docs/development.md"]
fn a_protected_connection_gives_no_permit() {
    let server = TestServer::shared();
    let mut profile = server.profile(|_| {});
    profile.is_protected = true;
    let store = super::try_open(profile, "").unwrap();
    server.send("PUT", "/protected", "{}");
    server.fill("protected", [("1".to_owned(), r#"{"n": 1}"#.to_owned())]);
    assert_eq!(read(&store, &index("protected"), &all()).len(), 1);
    assert_eq!(store.permit().unwrap_err(), Error::Protected);
}
