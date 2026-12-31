//! Lists and describes the places.

use yorozu_core::{Control, Data, DataStore, Listing, Place, PlaceKind, Structure};

use super::{TestServer, index};

fn describe(store: &DataStore, place: &Place) -> Structure {
    let structure = store.structure(place, &Control::default());
    structure.unwrap_or_else(|error| panic!("{error}"))
}

fn listing<'a>(structure: &'a Structure, title: &str) -> &'a Listing {
    let mut listings = structure.listings.iter();
    listings.find(|listing| listing.title == title).unwrap()
}

fn setting<'a>(structure: &'a Structure, name: &str) -> &'a str {
    let mut rows = listing(structure, "Settings").rows.iter();
    rows.find(|row| row[0] == name).map_or("", |row| &row[1])
}

#[test]
#[ignore = "needs a server, see docs/development.md"]
fn a_store_lists_the_places() {
    let server = TestServer::shared();
    let store = server.open();
    let info = store.info();
    assert_eq!(info.product, "OpenSearch");
    assert!(info.version.contains('.'), "{}", info.version);

    server.send("PUT", "/listed", r#"{"aliases": {"listed-alias": {}}}"#);
    server.fill("listed", (0..3).map(|n| (n.to_string(), "{}".to_owned())));
    server.send(
        "PUT",
        "/listed-hidden",
        r#"{"settings": {"index.hidden": true}}"#,
    );
    server.send("PUT", "/listed-closed", "{}");
    server.send("POST", "/listed-closed/_close", "");
    let template = r#"{"index_patterns": ["listed-stream"], "data_stream": {}}"#;
    server.send("PUT", "/_index_template/listed", template);
    server.send("PUT", "/_data_stream/listed-stream", "");
    let places = store.places(None, &Control::default()).unwrap();
    let find = |name: &str| {
        let mut entries = places.iter();
        let entry = entries
            .find(|entry| entry.place.name().starts_with(name))
            .unwrap();
        (entry.place.kind, entry.count, entry.is_system)
    };
    assert_eq!(find("listed"), (PlaceKind::Index, Some(3), false));
    assert_eq!(find("listed-alias"), (PlaceKind::Alias, None, false));
    assert_eq!(find("listed-hidden"), (PlaceKind::Index, Some(0), true));
    assert_eq!(find("listed-closed"), (PlaceKind::Index, None, false));
    assert_eq!(
        find("listed-stream"),
        (PlaceKind::DataStream, Some(0), false)
    );
    assert_eq!(find(".ds-listed-stream"), (PlaceKind::Index, Some(0), true));
    let inner = store
        .places(Some(&places[0].place), &Control::default())
        .unwrap();
    assert!(inner.is_empty());

    let closed = describe(&store, &index("listed-closed"));
    assert_eq!(setting(&closed, "State"), "close");
}

#[test]
#[ignore = "needs a server, see docs/development.md"]
fn an_index_with_nested_documents_has_no_count() {
    let server = TestServer::shared();
    let store = server.open();
    // The server does not name a nested field without inner fields.
    let mappings = r#""mappings": {"properties": {"items": {"type": "nested",
        "properties": {"a": {"type": "integer"}}}}}"#;
    server.send("PUT", "/nested", &format!("{{{mappings}}}"));
    let content = r#"{"items": [{"a": 1}, {"a": 2}]}"#;
    server.fill("nested", [("1".to_owned(), content.to_owned())]);
    server.send("PUT", "/nested-not", "{}");
    server.fill("nested-not", [("1".to_owned(), "{}".to_owned())]);
    let template = format!(
        r#"{{"index_patterns": ["nested-stream"], "data_stream": {{}}, "template": {{{mappings}}}}}"#
    );
    server.send("PUT", "/_index_template/nested", &template);
    server.send("PUT", "/_data_stream/nested-stream", "");

    let places = store.places(None, &Control::default()).unwrap();
    let count = |name: &str| {
        let mut entries = places.iter();
        let entry = entries.find(|entry| entry.place.name() == name);
        entry.unwrap().count
    };
    assert_eq!(count("nested"), None);
    assert_eq!(count("nested-stream"), None);
    assert_eq!(count("nested-not"), Some(1));

    // The server names the indexes only if one of them does not have the field.
    let ask = |indexes: &str| {
        let path = format!(
            "/{indexes}/_field_caps?fields=*&include_unmapped=true&filter_path=fields.*.nested"
        );
        let answer = server.send("GET", &path, "");
        let field = answer.get("fields").and_then(|fields| fields.get("items"));
        let field = field.and_then(|kinds| kinds.get("nested")).cloned();
        field.unwrap_or_else(|| panic!("{answer:?}"))
    };
    let names = Data::Array(vec![Data::text("nested")]);
    assert_eq!(ask("nested,nested-not").get("indices"), Some(&names));
    assert_eq!(ask("nested").get("indices"), None);
}

#[test]
#[ignore = "needs a server, see docs/development.md"]
fn the_definition_creates_the_same_index() {
    let server = TestServer::shared();
    let store = server.open();
    let body = r#"{
        "settings": {"index.number_of_shards": 2, "index.refresh_interval": "30s",
            "index.analysis.analyzer.quiet.type": "custom",
            "index.analysis.analyzer.quiet.tokenizer": "standard"},
        "mappings": {"dynamic": "strict", "properties": {
            "title": {"type": "text", "analyzer": "quiet",
                "fields": {"raw": {"type": "keyword", "ignore_above": 64}}},
            "customer": {"properties": {"since": {"type": "date", "format": "yyyy-MM-dd"}}}}},
        "aliases": {"described-alias": {"filter": {"term": {"title.raw": "a"}}, "routing": "r"}}}"#;
    server.send("PUT", "/described", body);
    let first = describe(&store, &index("described"));
    let titles: Vec<&str> = first
        .listings
        .iter()
        .map(|part| part.title.as_str())
        .collect();
    assert_eq!(titles, ["Fields", "Aliases", "Settings"]);
    assert_eq!(setting(&first, "Shards"), "2");
    assert_eq!(setting(&first, "Refresh interval"), "30s");
    assert_eq!(setting(&first, "State"), "open");
    let mut fields = listing(&first, "Fields").rows.clone();
    fields.sort_unstable();
    assert_eq!(fields[1], ["customer.since", "date", "format: yyyy-MM-dd"]);
    assert_eq!(
        fields[2],
        ["title", "text", "analyzer: quiet, also title.raw (keyword)"]
    );

    let definition = first.definition.clone().unwrap();
    let (line, body) = definition.split_once('\n').unwrap();
    let (method, path) = line.split_once(' ').unwrap();
    server.send("DELETE", "/described", "");
    server.send(method, path, body);
    assert_eq!(
        describe(&store, &index("described")).definition,
        Some(definition)
    );

    let alias = Place::new(PlaceKind::Alias, ["described-alias"]);
    let structure = describe(&store, &alias);
    assert_eq!(listing(&structure, "Indexes").rows[0][0], "described");
    assert_eq!(listing(&structure, "Aliases").rows.len(), 1);
    let definition = structure.definition.clone().unwrap();
    let (line, body) = definition.split_once('\n').unwrap();
    assert_eq!(line, "POST /_aliases");
    server.send("DELETE", "/described/_alias/described-alias", "");
    server.send("POST", "/_aliases", body);
    assert_eq!(describe(&store, &alias).definition, Some(definition));

    let template = r#"{"index_patterns": ["described-stream"], "data_stream": {}}"#;
    server.send("PUT", "/_index_template/described", template);
    server.send("PUT", "/_data_stream/described-stream", "");
    let stream = Place::new(PlaceKind::DataStream, ["described-stream"]);
    let structure = describe(&store, &stream);
    let part = &listing(&structure, "Indexes").rows[0];
    assert!(part[0].starts_with(".ds-described-stream-"), "{part:?}");
    assert_eq!(
        structure.definition.unwrap(),
        "PUT /_data_stream/described-stream"
    );
}
