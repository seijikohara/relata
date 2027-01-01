//! The new documents after an answer without a clear end.

use super::*;

/// The identifier of the new document.
const NEW: &str = "new";
/// The content that the window sends.
const CONTENT: &str = r#"{"note": "Mine"}"#;

impl Desk<'_> {
    /// Sends the changes. The server performs `act`, and does not answer. The table then shows
    /// only the documents with the identifier.
    fn lose_the_document(&mut self, server: &SearchServer, id: &str, act: impl FnOnce()) {
        self.press("cmd-s");
        let lost = Error::ConnectionLost("The server closed the connection.".to_owned());
        server.fail_next(Request::Apply, lost);
        act();
        self.click("apply-changes");
        self.click("close-changes");
        self.show_only(id);
    }

    /// Shows only the documents with the identifier.
    fn show_only(&mut self, id: &str) {
        let condition = format!(r#"{{"ids": {{"values": ["{id}"]}}}}"#);
        self.apply_text("condition", &condition);
    }

    fn add_text(&mut self, text: &str) {
        self.click("add-document");
        self.write_text(text);
    }
}

#[gpui_kit::test]
fn a_new_document_on_the_server_leaves_the_list(cx: &mut TestAppContext) {
    let mut desk = Desk::new(cx);
    let server = desk.open_search();
    for (place, index, address, parameter) in [
        (index(PRODUCTS), PRODUCTS, "", ""),
        (alias(), ORDERS, "", ""),
        (alias(), ORDERS, r#""_routing": "mina", "#, "?routing=mina"),
        (alias(), ORDERS, r#""_index": "orders-2026", "#, ""),
        // The alias can add a routing.
        (alias(), ORDERS, "", "?routing=mina"),
        (stream(), ".ds-page-views-000001", "", ""),
    ] {
        desk.open_place(SEARCH, &place);
        let text = format!(r#"{{"_id": "{NEW}", {address}"note": "Mine"}}"#);
        desk.add_text(&text);
        desk.lose_the_document(&server, NEW, || {
            let path = format!("/{}/_create/{NEW}{parameter}", place.name());
            assert_eq!(server.send("PUT", &path, CONTENT).0, 201);
        });
        assert_eq!(desk.pending_documents(), None, "{place:?} {address}");
        assert_eq!(desk.document_count(), 1);

        // The next change starts from the document on the server.
        desk.edit_document(0, "note", "Next");
        desk.press("cmd-s");
        desk.click("apply-changes");
        assert_eq!(desk.pending_documents(), None);
        let path = format!("/{index}/_doc/{NEW}{parameter}");
        let (_, answer) = server.send("GET", &path, "");
        let note = answer.get("_source").unwrap().get("note").cloned();
        assert_eq!(note, Some(Data::text("Next")));
        assert_eq!(server.send("DELETE", &path, "").0, 200);
        desk.apply_text("condition", "");
    }
}

#[gpui_kit::test]
fn the_document_of_another_index_or_routing_stays_unclear(cx: &mut TestAppContext) {
    let mut desk = Desk::new(cx);
    let server = desk.open_search();
    add_index(&server);
    desk.open_place(SEARCH, &alias());
    for (address, other) in [
        (r#""_index": "orders-2027", "#, "/orders-2026/_create/new"),
        (
            r#""_index": "orders-2027", "_routing": "mina", "#,
            "/orders-2027/_create/new",
        ),
        (
            r#""_index": "orders-2027", "#,
            "/orders-2027/_create/new?routing=mina",
        ),
    ] {
        desk.add_text(&format!(r#"{{"_id": "{NEW}", {address}"note": "Mine"}}"#));
        desk.lose_the_document(&server, NEW, || {
            assert_eq!(server.send("PUT", other, CONTENT).0, 201);
        });
        // The table has the document of the server, and the new one of the user.
        assert_eq!(desk.document_count(), 2);
        assert!(desk.is_unclear(), "{address}");
        desk.click("discard");
        let path = other.replace("_create", "_doc");
        assert_eq!(server.send("DELETE", &path, "").0, 200);
        desk.apply_text("condition", "");
    }
}

/// Another index of an alias can contain a document with the same identifier and content.
#[gpui_kit::test]
fn a_document_from_before_the_request_is_not_the_new_one(cx: &mut TestAppContext) {
    let mut desk = Desk::new(cx);
    let server = desk.open_search();
    let path = format!("/{ORDERS}/_create/{NEW}");
    assert_eq!(server.send("PUT", &path, CONTENT).0, 201);
    desk.open_place(SEARCH, &alias());
    desk.show_only(NEW);
    assert_eq!(desk.document_count(), 1);
    desk.add_text(&format!(r#"{{"_id": "{NEW}", "note": "Mine"}}"#));
    // The server receives nothing, also after a second attempt.
    for _ in 0..2 {
        desk.lose_the_document(&server, NEW, || {});
        assert_eq!(desk.document_count(), 2);
        assert!(desk.is_unclear());
    }

    // The new document arrives in the other index.
    add_index(&server);
    desk.apply_text("condition", "");
    assert!(desk.is_unclear());
    let sent = || {
        let path = format!("/orders-2027/_create/{NEW}");
        assert_eq!(server.send("PUT", &path, CONTENT).0, 201);
    };
    desk.lose_the_document(&server, NEW, sent);
    assert_eq!(desk.pending_documents(), None);
    assert_eq!(desk.document_count(), 2);
    let index = (0..2).find(|row| desk.text_of(*row, "_index") == "orders-2027");
    desk.edit_document(index.unwrap(), "note", "Next");
    desk.press("cmd-s");
    desk.click("apply-changes");
    let note = |index| on_server(&server, index, NEW, "note");
    assert_eq!(note("orders-2027"), Some(Data::text("Next")));
    assert_eq!(note(ORDERS), Some(Data::text("Mine")));
}

/// The server selects the newest index, also if the copy names an earlier one.
#[gpui_kit::test]
fn a_copy_from_an_old_index_of_a_data_stream_leaves_the_list(cx: &mut TestAppContext) {
    const OLD: &str = ".ds-page-views-000001";
    let mut desk = Desk::new(cx);
    let server = desk.open_search();
    assert_eq!(server.send("POST", "/page-views/_rollover", "").0, 200);
    desk.open_place(SEARCH, &stream());
    assert_eq!(desk.text_of(0, "_index"), OLD);
    let original = desk.text_of(0, "_id");
    let (_, answer) = server.send("GET", &format!("/{OLD}/_doc/{original}"), "");
    let content = answer.get("_source").unwrap().to_text();
    desk.select_document(0, "path");
    desk.press("cmd-d");
    let copy = desk.document_count() - 1;
    let id = desk.text_of(copy, "_id");
    assert_ne!(id, original);
    desk.lose_the_document(&server, &id, || {
        let path = format!("/page-views/_create/{id}");
        assert_eq!(server.send("PUT", &path, &content).0, 201);
    });
    assert_eq!(desk.pending_documents(), None);
    assert_eq!(desk.document_count(), 1);
    assert_eq!(desk.text_of(0, "_index"), ".ds-page-views-000002");
}

/// An open field and an open text move to the document on the server.
#[gpui_kit::test]
fn the_edit_of_a_new_document_follows_it(cx: &mut TestAppContext) {
    edit_a_new_document(cx, |desk| {
        desk.type_during_the_reading("Next");
        assert_eq!(desk.pending_documents(), None);
        desk.press("enter");
    });
}

/// The alias adds the name of the index, which the text of the user does not contain.
#[gpui_kit::test]
fn the_text_of_a_new_document_keeps_its_address(cx: &mut TestAppContext) {
    edit_a_new_document(cx, |desk| {
        desk.during_the_reading(&[&|window, cx| window.click("edit-document", cx)]);
        assert_eq!(desk.pending_documents(), None);
        desk.write_text(&format!(r#"{{"_id": "{NEW}", "note": "Next"}}"#));
        assert!(!desk.has_element("accept-value"));
    });
}

/// The text of a copy names the index of the original, and the server selects the newest index.
#[gpui_kit::test]
fn the_text_of_a_copy_gets_the_index_of_the_server(cx: &mut TestAppContext) {
    let mut desk = Desk::new(cx);
    let server = desk.open_search();
    assert_eq!(server.send("POST", "/page-views/_rollover", "").0, 200);
    desk.open_place(SEARCH, &stream());
    let original = desk.text_of(0, "_id");
    let path = format!("/.ds-page-views-000001/_doc/{original}");
    let (_, answer) = server.send("GET", &path, "");
    let content = answer.get("_source").unwrap().to_text();
    desk.select_document(0, "path");
    desk.press("cmd-d");
    let copy = desk.document_count() - 1;
    let id = desk.text_of(copy, "_id");
    desk.press("cmd-s");
    let lost = || Error::ConnectionLost("The server closed the connection.".to_owned());
    server.fail_next(Request::Apply, lost());
    server.fail_next(Request::Read, lost());
    let path = format!("/page-views/_create/{id}");
    assert_eq!(server.send("PUT", &path, &content).0, 201);
    desk.click("apply-changes");
    desk.click("close-changes");
    assert!(desk.pending_documents().is_some());
    desk.select_document(copy, "path");
    desk.during_the_reading(&[&|window, cx| window.click("edit-document", cx)]);
    assert_eq!(desk.pending_documents(), None);
    desk.press("cmd-a");
    desk.press("cmd-c");
    let text = desk.copied();
    let edited = text.replace("\"path\": \"", "\"path\": \"/next");
    assert!(text.contains("-000001") && text != edited, "{text}");
    desk.write_text(&edited);
    assert!(!desk.has_element("accept-value"));
    desk.press("cmd-s");
    desk.click("apply-changes");
    assert_eq!(desk.pending_documents(), None);
    let path = on_server(&server, ".ds-page-views-000002", &id, "path");
    let path = path.unwrap().as_text().unwrap().to_owned();
    assert!(path.starts_with("/next"), "{path}");
}

/// Edits the note of a new document during the check of an unclear end.
fn edit_a_new_document(cx: &mut TestAppContext, edit: impl FnOnce(&mut Desk<'_>)) {
    let mut desk = Desk::new(cx);
    let server = desk.open_search();
    desk.open_place(SEARCH, &alias());
    desk.show_only(NEW);
    desk.add_text(&format!(r#"{{"_id": "{NEW}", "note": "Mine"}}"#));
    desk.press("cmd-s");
    let lost = || Error::ConnectionLost("The server closed the connection.".to_owned());
    server.fail_next(Request::Apply, lost());
    server.fail_next(Request::Read, lost());
    let path = format!("/{ORDERS}/_create/{NEW}");
    assert_eq!(server.send("PUT", &path, CONTENT).0, 201);
    desk.click("apply-changes");
    desk.click("close-changes");
    assert!(desk.pending_documents().is_some());
    desk.select_document(0, "note");
    edit(&mut desk);
    desk.press("cmd-s");
    desk.click("apply-changes");
    assert_eq!(
        on_server(&server, ORDERS, NEW, "note"),
        Some(Data::text("Next"))
    );
}
