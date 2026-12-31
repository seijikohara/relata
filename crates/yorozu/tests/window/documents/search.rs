//! The documents of an index, of an alias, and of a data stream.

mod routing;
mod unclear;

use yorozu_core::Direction;

use super::{
    demo::stores::{Request, SEARCH, SearchServer},
    *,
};

const ORDERS: &str = "orders-2026";
const PRODUCTS: &str = "products";

fn index(name: &str) -> Place {
    Place::new(PlaceKind::Index, [name])
}

fn alias() -> Place {
    Place::new(PlaceKind::Alias, ["orders"])
}

fn stream() -> Place {
    Place::new(PlaceKind::DataStream, ["page-views"])
}

/// Returns a field of a document on the server.
fn on_server(server: &SearchServer, index: &str, id: &str, name: &str) -> Option<Data> {
    let (_, answer) = server.send("GET", &format!("/{index}/_doc/{id}"), "");
    answer.get("_source")?.get(name).cloned()
}

/// Adds a second index to the alias, so the alias has no index for new documents.
fn add_index(server: &SearchServer) {
    assert_eq!(server.send("PUT", "/orders-2027", "").0, 200);
    let actions = r#"{"actions": [{"add": {"index": "orders-2027", "alias": "orders"}}]}"#;
    assert_eq!(server.send("POST", "/_aliases", actions).0, 200);
}

impl Desk<'_> {
    fn open_index(&mut self, name: &str) -> SearchServer {
        let server = self.open_search();
        self.open_place(SEARCH, &index(name));
        server
    }

    fn reading_problem(&mut self) -> Option<String> {
        self.of_documents(|tab, _| tab.reading_problem().map(str::to_owned))
    }

    fn text_of(&mut self, row: usize, name: &str) -> String {
        let value = self.document_value(row, name);
        value.unwrap().as_text().unwrap().to_owned()
    }

    fn search_commands(&mut self) -> String {
        self.click("copy-commands");
        self.copied()
    }
}

#[gpui_kit::test]
fn an_index_opens_with_its_first_documents(cx: &mut TestAppContext) {
    let mut desk = Desk::new(cx);
    desk.open_index(ORDERS);
    assert_eq!(desk.document_count(), PAGE);
    assert_eq!(
        desk.document_titles()[..3],
        ["_id", "number", "status"].map(str::to_owned)
    );
    desk.select_document(PAGE - 1, "number");
    assert_eq!(desk.document_count(), 2 * PAGE);
    desk.click("count");
    assert_eq!(desk.of_documents(|tab, _| tab.total()), Some(2_400));

    // The documents of the other places also have the name of their index.
    for (place, name, count) in [
        (alias(), ORDERS, PAGE),
        (stream(), ".ds-page-views-000001", 180),
    ] {
        desk.open_place(SEARCH, &place);
        assert_eq!(desk.document_count(), count);
        assert_eq!(desk.document_titles()[..2], ["_id", "_index"]);
        assert_eq!(desk.text_of(0, "_index"), name);
        assert!(desk.has_element("add-document"));
    }
}

#[gpui_kit::test]
fn a_condition_is_a_text_or_json(cx: &mut TestAppContext) {
    let mut desk = Desk::new(cx);
    desk.open_index(ORDERS);
    desk.apply_text("condition", "status:open AND total:>100");
    let found = desk.document_count();
    assert!(found > 0 && found < PAGE, "{found}");
    for row in 0..found {
        assert_eq!(desk.text_of(row, "status"), "open");
    }
    desk.apply_text("condition", r#"{"term": {"status": "paid"}}"#);
    assert_eq!(desk.text_of(0, "status"), "paid");

    // The window finds an open bracket without the server.
    desk.apply_text("condition", "(status:open");
    let problem = desk.query_problem().unwrap();
    assert!(problem.contains("parenthesis"), "{problem}");
    desk.apply_text("condition", r#"{"terminal": {"status": "paid"}}"#);
    let problem = desk.reading_problem().unwrap();
    assert!(problem.contains("unknown query [terminal]"), "{problem}");
    assert_eq!(desk.text_of(0, "status"), "paid");
}

#[gpui_kit::test]
fn a_header_explains_why_it_gives_no_order(cx: &mut TestAppContext) {
    let mut desk = Desk::new(cx);
    desk.open_index(ORDERS);
    let column = |desk: &mut Desk<'_>, name: &str| {
        let titles = desk.document_titles();
        titles.iter().position(|title| title == name).unwrap()
    };
    let total = column(&mut desk, "total");
    desk.click_sort(total);
    let order = desk.of_documents(|tab, _| tab.query().1.to_vec());
    assert_eq!(order, [("total".to_owned(), Direction::Descending)]);
    assert_eq!(desk.reading_problem(), None);
    let first = desk.document_value(0, "number");

    desk.apply_text("order", "");
    // The table scrolls to the selected value.
    desk.select_document(0, "note");
    let note = column(&mut desk, "note");
    desk.click_sort(note);
    let problem = desk.reading_problem().unwrap();
    assert!(
        problem.starts_with("The server cannot order the documents by note."),
        "{problem}"
    );
    // The documents stay, and another order works again.
    assert_eq!(desk.document_count(), PAGE);
    desk.apply_text("order", "total desc");
    assert_eq!(desk.reading_problem(), None);
    assert_eq!(desk.document_value(0, "number"), first);
}

#[gpui_kit::test]
fn the_changes_of_an_index_go_to_the_server_and_back(cx: &mut TestAppContext) {
    let mut desk = Desk::new(cx);
    let server = desk.open_index(PRODUCTS);
    let (first, second) = (desk.text_of(0, "_id"), desk.text_of(1, "_id"));
    let stock = on_server(&server, PRODUCTS, &first, "stock");
    desk.edit_document(0, "stock", "77");
    desk.select_document(1, "name");
    desk.press("cmd-backspace");
    desk.click("add-document");
    desk.write_text(r#"{"name": "Lamp", "price": 12345678901234567890.10}"#);
    // The window shows the identifier before the server stores the document.
    let row = desk.document_count() - 1;
    let new = desk.text_of(row, "_id");
    assert_eq!(new.len(), 20);
    assert_eq!(
        desk.pending_documents().unwrap(),
        "3 changes in products: 1 added, 1 updated, 1 deleted"
    );

    desk.press("cmd-s");
    let commands = desk.search_commands();
    let update = format!("PUT /products/_doc/{first}?if_seq_no=");
    assert!(commands.contains(&update), "{commands}");
    let deletion = format!("\n\nDELETE /products/_doc/{second}?if_seq_no=");
    assert!(commands.contains(&deletion), "{commands}");
    assert!(
        commands.contains(&format!("PUT /products/_create/{new}\n{{")),
        "{commands}"
    );
    assert!(commands.contains("12345678901234567890.10"), "{commands}");
    desk.click("apply-changes");
    let value = |id: &str, name| on_server(&server, PRODUCTS, id, name);
    assert_eq!(value(&first, "stock"), Some(Data::integer(77)));
    assert_eq!(value(&second, "name"), None);
    let price = Data::Number("12345678901234567890.10".to_owned());
    assert_eq!(value(&new, "price"), Some(price));
    // The table shows the new content.
    assert_eq!(desk.pending_documents(), None);
    assert_eq!(desk.document_count(), 48);

    desk.click("continue");
    desk.click("apply-changes");
    assert_eq!(value(&first, "stock"), stock);
    assert!(value(&second, "name").is_some());
    assert_eq!(value(&new, "name"), None);
}

#[gpui_kit::test]
fn a_conflict_shows_the_present_value_of_each_place(cx: &mut TestAppContext) {
    let mut desk = Desk::new(cx);
    let server = desk.open_search();
    for (place, index) in [(index(ORDERS), ORDERS), (alias(), ORDERS)] {
        desk.open_place(SEARCH, &place);
        let id = desk.text_of(0, "_id");
        desk.edit_document(0, "note", "Mine");
        let path = format!("/{index}/_doc/{id}");
        let theirs = format!(r#"{{"note": "Theirs {}"}}"#, place.name());
        assert_eq!(server.send("PUT", &path, &theirs).0, 200);
        desk.press("cmd-s");
        desk.click("apply-changes");
        let label = desk.change_label();
        let expected = format!("The server has \"Theirs {}\" now.", place.name());
        assert!(label.contains(&expected), "{label}");
        desk.click("close-changes");
        desk.click("discard");
    }
}

/// A search shows an earlier content until the server refreshes the index.
#[gpui_kit::test]
fn only_the_new_content_ends_the_doubt_about_a_change(cx: &mut TestAppContext) {
    let mut desk = Desk::new(cx);
    let server = desk.open_index(PRODUCTS);
    let (first, second) = (desk.text_of(0, "_id"), desk.text_of(1, "_id"));
    let is_unclear = |desk: &mut Desk<'_>| {
        let work = desk.document_work().unwrap();
        work.contains("possibly has them")
    };
    desk.edit_document(0, "stock", "77");
    desk.edit_document(1, "stock", "78");
    let (_, stored) = server.send("GET", &format!("/{PRODUCTS}/_doc/{first}"), "");
    let content = stored.get("_source").unwrap().to_text();
    let stock = stored.get("_source").unwrap().get("stock").unwrap();
    let content = content.replace(&format!("\"stock\": {}", stock.to_text()), "\"stock\": 77");
    assert!(content.contains("77"), "{content}");
    desk.press("cmd-s");
    let lost = Error::ConnectionLost("The server closed the connection.".to_owned());
    server.fail_next(Request::Apply, lost);
    let path = format!("/{PRODUCTS}/_doc/{first}");
    assert_eq!(server.send("PUT", &path, &content).0, 200);
    desk.click("apply-changes");
    desk.click("close-changes");
    assert_eq!(
        desk.pending_documents().unwrap(),
        "1 change in products: 1 updated"
    );
    assert!(is_unclear(&mut desk));
    desk.press("cmd-r");
    assert!(is_unclear(&mut desk));
    // The version of the document protects the second attempt.
    desk.press("cmd-s");
    desk.click("apply-changes");
    let stock = on_server(&server, PRODUCTS, &second, "stock");
    assert_eq!(stock, Some(Data::integer(78)));
    assert_eq!(desk.pending_documents(), None);
}

#[gpui_kit::test]
fn the_fields_with_the_address_do_not_change(cx: &mut TestAppContext) {
    let mut desk = Desk::new(cx);
    desk.open_search();
    desk.open_place(SEARCH, &alias());
    for name in ["_id", "_index"] {
        // A new notice replaces the previous one, so the previous one ends first.
        desk.cx.executor().advance_clock(Duration::from_secs(10));
        desk.cx.run_until_parked();
        assert_eq!(desk.notice_count(), 0);
        desk.select_document(0, name);
        desk.press("enter");
        assert_eq!(desk.of_grid(Grid::field_text), None, "{name}");
        assert_eq!(desk.notice_count(), 1, "{name}");
    }
    assert_eq!(desk.pending_documents(), None);
}

#[gpui_kit::test]
fn a_document_gets_no_new_routing(cx: &mut TestAppContext) {
    let mut desk = Desk::new(cx);
    let server = desk.open_index(PRODUCTS);
    let path = format!("/{PRODUCTS}/_doc/lamp?routing=mina");
    assert_eq!(server.send("PUT", &path, r#"{"name": "Lamp"}"#).0, 201);
    desk.press("cmd-r");
    let last = desk.document_count() - 1;
    assert_eq!(desk.text_of(last, "_routing"), "mina");
    // The first document has no value in the column.
    for row in [last, 0] {
        desk.select_document(row, "_routing");
        desk.press("enter");
        assert_eq!(desk.of_grid(Grid::field_text), None, "{row}");
    }
}

#[gpui_kit::test]
fn a_new_document_needs_a_place_and_a_new_identifier(cx: &mut TestAppContext) {
    let mut desk = Desk::new(cx);
    let server = desk.open_search();
    add_index(&server);
    desk.open_place(SEARCH, &alias());
    desk.click("add-document");
    desk.write_text(r#"{"_id": "new", "status": "open"}"#);
    desk.press("cmd-s");
    assert!(
        desk.search_commands()
            .starts_with("PUT /orders/_create/new\n")
    );
    desk.click("apply-changes");
    let label = desk.act(|window, _| {
        let failure = window.find("failure");
        failure.label().map(ToString::to_string).unwrap()
    });
    assert!(label.contains("no write index is defined"), "{label}");
    desk.click("close-changes");
    desk.click("discard");

    // The name of an index decides, and the server keeps the documents that exist.
    desk.click("add-document");
    desk.write_text(r#"{"_index": "orders-2027", "_id": "new", "status": "open"}"#);
    desk.press("cmd-s");
    desk.click("apply-changes");
    assert_eq!(
        on_server(&server, "orders-2027", "new", "status"),
        Some(Data::text("open"))
    );
}

#[gpui_kit::test]
fn a_data_stream_accepts_new_documents(cx: &mut TestAppContext) {
    let mut desk = Desk::new(cx);
    let server = desk.open_search();
    desk.open_place(SEARCH, &stream());
    desk.click("add-document");
    desk.write_text(r#"{"_id": "v", "@timestamp": "2026-12-31T00:00:00Z", "path": "/"}"#);
    desk.press("cmd-s");
    assert!(
        desk.search_commands()
            .starts_with("PUT /page-views/_create/v\n")
    );
    desk.click("apply-changes");
    let stored = on_server(&server, ".ds-page-views-000001", "v", "path");
    assert_eq!(stored, Some(Data::text("/")));
}

#[gpui_kit::test]
fn only_a_deletion_from_the_newest_index_of_a_data_stream_has_an_undo(cx: &mut TestAppContext) {
    const NEWEST: &str = ".ds-page-views-000002";
    let mut desk = Desk::new(cx);
    let server = desk.open_search();
    assert_eq!(server.send("POST", "/page-views/_rollover", "").0, 200);
    let content = r#"{"@timestamp": "2026-12-31T00:00:00Z", "path": "/"}"#;
    assert_eq!(server.send("PUT", "/page-views/_create/v", content).0, 201);
    desk.open_place(SEARCH, &stream());
    let count = desk.document_count();
    let last = count - 1;
    assert_eq!(desk.text_of(last, "_index"), NEWEST);
    let delete = |desk: &mut Desk<'_>, row: usize| {
        desk.select_document(row, "path");
        desk.press("cmd-backspace");
        desk.press("cmd-s");
        desk.click("apply-changes");
        assert_eq!(desk.pending_documents(), None);
        assert_eq!(desk.document_count(), count - 1);
        desk.has_element("continue")
    };
    assert!(delete(&mut desk, last));
    desk.click("continue");
    desk.click("apply-changes");
    let path = on_server(&server, NEWEST, "v", "path");
    assert_eq!(path, Some(Data::text("/")));
    assert!(!delete(&mut desk, 0));
}

#[gpui_kit::test]
fn a_value_becomes_a_query(cx: &mut TestAppContext) {
    let mut desk = Desk::new(cx);
    desk.open_index(PRODUCTS);
    let color = desk.document_value(2, "color").unwrap();
    desk.choose(2, "color", 4);
    assert_eq!(
        desk.condition(),
        format!(r#"{{"match_phrase": {{"color": {}}}}}"#, color.to_text())
    );
    let found = desk.document_count();
    assert!(found > 0 && found < 48, "{found}");
    for row in 0..found {
        assert_eq!(desk.document_value(row, "color"), Some(color.clone()));
    }
    let id = desk.text_of(0, "_id");
    desk.choose(0, "_id", 4);
    desk.click("perform");
    assert_eq!(desk.document_count(), 1);
    assert_eq!(desk.text_of(0, "_id"), id);
    // JSON has no types of MongoDB.
    desk.choose(0, "_id", 8);
    let copied: serde_json::Value = serde_json::from_str(&desk.copied()).unwrap();
    assert_eq!(copied["_id"], serde_json::json!(id));
}

#[gpui_kit::test]
fn a_file_contains_the_documents_of_an_index(cx: &mut TestAppContext) {
    let mut desk = Desk::new(cx);
    let server = desk.open_search();
    let digits = r#"{"name": "Lamp", "price": 12345678901234567890.10}"#;
    assert_eq!(server.send("PUT", "/products/_doc/lamp", digits).0, 201);
    desk.open_place(SEARCH, &index(PRODUCTS));
    let lines = desk.write_documents("products.ndjson", 1);
    assert_eq!(lines.lines().count(), 49);
    let lamp = lines.lines().find(|line| line.contains("Lamp")).unwrap();
    assert!(lamp.contains("12345678901234567890.10"), "{lamp}");
    desk.open_place(SEARCH, &alias());
    desk.apply_text("condition", "status:open");
    let json: Vec<serde_json::Value> =
        serde_json::from_str(&desk.write_documents("open.json", 0)).unwrap();
    assert!(!json.is_empty() && json.len() < 2_400);
    for document in &json {
        assert_eq!(document["_index"], ORDERS);
        assert_eq!(document["status"], "open");
    }
}

#[gpui_kit::test]
fn a_place_of_a_search_engine_describes_its_structure(cx: &mut TestAppContext) {
    let mut desk = Desk::new(cx);
    desk.open_index(PRODUCTS);
    let tab = desk.documents();
    desk.act(|window, cx| tab.update(cx, |tab, cx| tab.show(View::Structure, window, cx)));
    desk.click("copy-definition");
    let text = desk.copied();
    assert!(text.contains("PUT /products"), "{text}");
}
