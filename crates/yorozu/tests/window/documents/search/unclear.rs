//! The new documents after an answer without a clear end.

use super::*;

/// The identifier of the new document.
const NEW: &str = "new";
/// The content that the window sends.
const CONTENT: &str = r#"{"note": "Mine"}"#;
/// A condition that only the new document meets.
const ONLY_NEW: &str = r#"{"ids": {"values": ["new"]}}"#;

impl Desk<'_> {
    /// Sends the changes. The server performs `act`, and does not answer. The table then shows
    /// only the documents with the identifier.
    fn lose_the_new_document(&mut self, server: &SearchServer, act: impl FnOnce()) {
        self.press("cmd-s");
        let lost = Error::ConnectionLost("The server closed the connection.".to_owned());
        server.fail_next(Request::Apply, lost);
        act();
        self.click("apply-changes");
        self.click("close-changes");
        self.apply_text("condition", ONLY_NEW);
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
        (stream(), ".ds-page-views-000001", "", ""),
    ] {
        desk.open_place(SEARCH, &place);
        let text = format!(r#"{{"_id": "{NEW}", {address}"note": "Mine"}}"#);
        desk.add_text(&text);
        desk.lose_the_new_document(&server, || {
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
        desk.lose_the_new_document(&server, || {
            assert_eq!(server.send("PUT", other, CONTENT).0, 201);
        });
        // The table has the document of the server, and the new one of the user.
        assert_eq!(desk.document_count(), 2);
        let work = desk.document_work().unwrap();
        assert!(work.contains("possibly has them"), "{work}");
        desk.click("discard");
        let path = other.replace("_create", "_doc");
        assert_eq!(server.send("DELETE", &path, "").0, 200);
        desk.apply_text("condition", "");
    }
}

/// A field without an end moves to the document on the server.
#[gpui_kit::test]
fn an_open_field_of_a_new_document_follows_it(cx: &mut TestAppContext) {
    let mut desk = Desk::new(cx);
    let server = desk.open_search();
    desk.open_place(SEARCH, &alias());
    desk.apply_text("condition", ONLY_NEW);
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
    desk.type_during_the_reading("Next");
    assert_eq!(desk.pending_documents(), None);
    desk.press("enter");
    desk.press("cmd-s");
    desk.click("apply-changes");
    assert_eq!(
        on_server(&server, ORDERS, NEW, "note"),
        Some(Data::text("Next"))
    );
}
