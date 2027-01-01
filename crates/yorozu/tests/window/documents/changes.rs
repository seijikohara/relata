//! The changes of documents, and their way to the server.

use super::*;

const PRODUCTS: &str = "products";

impl Desk<'_> {
    fn open_products(&mut self) -> DocumentServer {
        let server = self.open_catalog();
        self.open_place(CATALOG, &collection(PRODUCTS));
        server
    }

    /// Opens the text of the selected document, and replaces it.
    pub(super) fn write_text(&mut self, text: &str) {
        self.press("cmd-a");
        self.write(text);
        self.press("cmd-enter");
    }
}

/// Returns the value of a field on the server.
fn on_server(server: &DocumentServer, row: usize, name: &str) -> Option<Data> {
    let documents = server.documents_of(&collection(PRODUCTS));
    documents[row].get(name).cloned()
}

#[gpui_kit::test]
fn a_change_waits_for_the_review(cx: &mut TestAppContext) {
    let mut desk = Desk::new(cx);
    let server = desk.open_products();
    let before = on_server(&server, 0, "stock").unwrap();
    desk.edit_document(0, "stock", "77");
    desk.edit_document(1, "name", "77");
    assert_eq!(desk.document_value(0, "stock"), Some(Data::integer(77)));
    assert_eq!(desk.document_value(1, "name"), Some(Data::text("77")));
    assert_eq!(on_server(&server, 0, "stock"), Some(before));
    assert_eq!(
        desk.pending_documents().unwrap(),
        "2 changes in products: 2 updated"
    );
    let work = desk.document_work().unwrap();
    assert!(work.contains("does not have them yet"), "{work}");

    desk.press("cmd-s");
    desk.click("copy-commands");
    let commands = desk.cx.read_from_clipboard().unwrap().text().unwrap();
    assert!(commands.contains("77"), "{commands}");
    desk.click("apply-changes");
    assert_eq!(on_server(&server, 0, "stock"), Some(Data::integer(77)));
    assert_eq!(on_server(&server, 1, "name"), Some(Data::text("77")));
    assert_eq!(desk.pending_documents(), None);
    assert_eq!(desk.document_work(), None);
}

#[gpui_kit::test]
fn a_field_keeps_the_type_of_the_value(cx: &mut TestAppContext) {
    let mut desk = Desk::new(cx);
    desk.open_products();
    desk.edit_document(0, "price", "19.90");
    let price = desk.document_value(0, "price").unwrap();
    assert_eq!(price.type_name(), "NumberDecimal");
    // A wrong text stays in the field, and stops the other commands.
    desk.edit_document(1, "stock", "many");
    let problem = desk.of_grid(Grid::problem).unwrap();
    assert!(problem.starts_with("Write a number."), "{problem}");
    desk.press("cmd-r");
    assert!(desk.of_grid(Grid::problem).is_some());
    desk.press("escape");
    assert!(desk.of_grid(Grid::problem).is_none());
    assert_eq!(
        desk.pending_documents().unwrap(),
        "1 change in products: 1 updated"
    );
}

#[gpui_kit::test]
fn the_steps_go_back_and_return(cx: &mut TestAppContext) {
    let mut desk = Desk::new(cx);
    desk.open_products();
    let count = desk.document_count();
    desk.select_document(0, "name");
    desk.press("cmd-d");
    assert_eq!(desk.document_count(), count + 1);
    // The copy has an identifier of its own before the review.
    let id = desk.document_value(count, "_id").unwrap();
    assert_eq!(id.type_name(), "ObjectId");
    assert_ne!(desk.document_value(0, "_id"), Some(id));
    desk.select_document(0, "name");
    desk.press("cmd-backspace");
    desk.select_document(1, "name");
    desk.press("alt-cmd-backspace");
    assert_eq!(desk.document_value(1, "name"), Some(Data::Null));
    assert_eq!(
        desk.pending_documents().unwrap(),
        "3 changes in products: 1 added, 1 updated, 1 deleted"
    );
    desk.press("cmd-z");
    desk.press("cmd-z");
    assert_eq!(
        desk.pending_documents().unwrap(),
        "1 change in products: 1 added"
    );
    desk.press("shift-cmd-z");
    assert_eq!(
        desk.pending_documents().unwrap(),
        "2 changes in products: 1 added, 1 deleted"
    );
    // The same command keeps a deleted document.
    desk.select_document(0, "name");
    desk.press("cmd-backspace");
    desk.click("discard");
    assert_eq!(desk.pending_documents(), None);
    desk.press("cmd-z");
    assert_eq!(
        desk.pending_documents().unwrap(),
        "1 change in products: 1 added"
    );
}

#[gpui_kit::test]
fn the_text_of_a_document_becomes_a_change(cx: &mut TestAppContext) {
    let mut desk = Desk::new(cx);
    let server = desk.open_products();
    desk.click("add-document");
    desk.write_text("{\"_id\": \"new\", \"name\": \"Lamp\", \"size\": {\"w\": 1}}");
    assert!(!desk.has_element("accept-value"));
    let row = desk.document_count() - 1;
    assert_eq!(desk.document_value(row, "name"), Some(Data::text("Lamp")));

    // A list has no field, so Return opens the text of the document.
    desk.select_document(0, "tags");
    desk.press("enter");
    assert!(desk.has_element("accept-value"));
    desk.press("escape");
    assert!(!desk.has_element("accept-value"));

    // The identifier cannot change. The text stays, and explains the reason.
    desk.click("edit-document");
    desk.write_text("{\"_id\": 1}");
    assert!(desk.has_element("accept-value"));
    let work = desk.document_work().unwrap();
    assert!(work.contains("1 added"), "{work}");
    desk.press("escape");
    desk.press("cmd-s");
    desk.click("apply-changes");
    let documents = server.documents_of(&collection(PRODUCTS));
    let lamp = documents
        .iter()
        .find(|product| product.get("name") == Some(&Data::text("Lamp")));
    assert_eq!(lamp.unwrap().get("_id"), Some(&Data::text("new")));
}

#[gpui_kit::test]
fn another_place_of_the_identifier_is_not_a_change(cx: &mut TestAppContext) {
    let mut desk = Desk::new(cx);
    let server = desk.open_products();
    let mut product = server.documents_of(&collection(PRODUCTS)).swap_remove(0);
    if let Data::Object(fields) = &mut product {
        fields.rotate_left(1);
    }
    desk.select_document(0, "name");
    desk.click("edit-document");
    desk.write_text(&product.to_text());
    assert!(!desk.has_element("accept-value"));
    assert_eq!(desk.pending_documents(), None);
}

#[gpui_kit::test]
fn the_review_shows_the_identifier_of_a_new_document(cx: &mut TestAppContext) {
    let mut desk = Desk::new(cx);
    let server = desk.open_products();
    desk.click("add-document");
    desk.write_text("{name: \"Lamp\", tags: [], at: new Date()}");
    let row = desk.document_count() - 1;
    let id = desk.document_value(row, "_id").unwrap();
    // A later change does not give the document another identifier.
    desk.edit_document(row, "name", "Lantern");
    assert_eq!(desk.document_value(row, "_id"), Some(id.clone()));
    let time = desk.document_value(row, "at").unwrap().to_text();
    assert!(time.starts_with("ISODate(\""), "{time}");

    desk.press("cmd-s");
    desk.click("copy-commands");
    let commands = desk.cx.read_from_clipboard().unwrap().text().unwrap();
    let id_text = id.to_text();
    assert!(
        commands.contains(&format!("{{\"_id\": {id_text}, \"name\": \"Lantern\"")),
        "{commands}"
    );
    desk.click("apply-changes");
    let documents = server.documents_of(&collection(PRODUCTS));
    let stored = documents.last().unwrap();
    assert_eq!(stored.get("_id"), Some(&id));
    assert_eq!(stored.get("at").unwrap().to_text(), time);
}

#[gpui_kit::test]
fn the_review_shows_the_calculated_values_of_a_text(cx: &mut TestAppContext) {
    let mut desk = Desk::new(cx);
    let server = desk.open_products();
    let id = on_server(&server, 0, "_id").unwrap();
    desk.select_document(0, "name");
    desk.click("edit-document");
    desk.write_text(&format!(
        "{{_id: {}, lot: ObjectId(), at: new Date()}}",
        id.to_text()
    ));
    let lot = desk.document_value(0, "lot").unwrap().to_text();
    let time = desk.document_value(0, "at").unwrap().to_text();
    assert!(!lot.contains("()") && !time.contains("()"), "{lot} {time}");

    desk.press("cmd-s");
    let label = desk.act(|window, _| {
        let row = window.find(("change", 0_usize));
        row.label().map(ToString::to_string).unwrap()
    });
    desk.click("copy-commands");
    let commands = desk.cx.read_from_clipboard().unwrap().text().unwrap();
    for value in [&lot, &time] {
        assert!(label.contains(value.as_str()), "{label}");
        assert!(commands.contains(value.as_str()), "{commands}");
    }
    desk.click("apply-changes");
    assert_eq!(on_server(&server, 0, "lot").unwrap().to_text(), lot);
    assert_eq!(on_server(&server, 0, "at").unwrap().to_text(), time);
}

#[gpui_kit::test]
fn an_unfinished_text_is_unfinished_work(cx: &mut TestAppContext) {
    let mut desk = Desk::new(cx);
    desk.open_products();
    desk.select_document(0, "name");
    desk.click("edit-document");
    assert_eq!(desk.document_work(), None);
    desk.write("{");
    let work = desk.document_work().unwrap();
    assert!(work.contains("not a change yet"), "{work}");
    // Another row does not hide a wrong text.
    desk.select_document(3, "name");
    assert!(desk.has_element("accept-value"));
    let selected = desk.of_grid(Grid::selected_cell);
    assert_eq!(selected.map(|(row, _)| row), Some(0));
    desk.press("cmd-w");
    assert!(desk.has_element("perform"));
    desk.click("cancel");
    assert!(desk.has_element("accept-value"));
}

#[gpui_kit::test]
fn the_text_of_an_open_cell_is_unfinished_work(cx: &mut TestAppContext) {
    let mut desk = Desk::new(cx);
    desk.open_products();
    desk.select_document(0, "stock");
    desk.press("enter");
    assert_eq!(desk.document_work(), None);
    let stock = desk.of_grid(Grid::field_text).unwrap();
    desk.press("cmd-a");
    desk.write("77");
    let work = desk.document_work().unwrap();
    assert!(work.contains("not a change yet"), "{work}");
    desk.press("cmd-w");
    assert!(desk.has_element("perform"));
    desk.click("cancel");
    // The first text is not a change.
    desk.press("cmd-a");
    desk.write(&stock);
    assert_eq!(desk.document_work(), None);
    desk.press("escape");
    assert_eq!(desk.document_work(), None);
}

#[gpui_kit::test]
fn a_conflict_shows_the_present_value(cx: &mut TestAppContext) {
    let mut desk = Desk::new(cx);
    let server = desk.open_products();
    let id = on_server(&server, 0, "_id").unwrap();
    desk.edit_document(0, "stock", "77");
    server.change(&collection(PRODUCTS), &id, "stock", Data::integer(5));
    desk.press("cmd-s");
    desk.click("apply-changes");
    let label = desk.act(|window, _| {
        let row = window.find(("change", 0_usize));
        row.label().map(ToString::to_string).unwrap()
    });
    assert!(label.contains("The server has 5 now."), "{label}");
    desk.click("close-changes");
    // The change stays, so the user can read the documents again and decide.
    assert!(desk.pending_documents().is_some());
    desk.press("cmd-r");
    assert!(desk.pending_documents().is_some());
    desk.click("discard");
    assert_eq!(desk.document_value(0, "stock"), Some(Data::integer(5)));
}

#[gpui_kit::test]
fn an_incomplete_change_leaves_the_list(cx: &mut TestAppContext) {
    let mut desk = Desk::new(cx);
    let server = desk.open_products();
    desk.edit_document(0, "stock", "77");
    desk.edit_document(1, "stock", "78");
    server.fail_next(
        Request::Apply,
        Error::Incomplete("The server did not answer.".to_owned()),
    );
    desk.press("cmd-s");
    desk.click("apply-changes");
    desk.click("close-changes");
    assert_eq!(
        desk.pending_documents().unwrap(),
        "1 change in products: 1 updated"
    );
    let stored = on_server(&server, 0, "stock");
    assert_eq!(desk.document_value(0, "stock"), stored);
    assert_eq!(desk.document_value(1, "stock"), Some(Data::integer(78)));
}

#[gpui_kit::test]
fn an_unclear_change_stays_in_the_list(cx: &mut TestAppContext) {
    let mut desk = Desk::new(cx);
    let server = desk.open_products();
    let id = on_server(&server, 1, "_id").unwrap();
    desk.edit_document(0, "stock", "77");
    server.change(&collection(PRODUCTS), &id, "stock", Data::integer(5));
    let lost = Error::ConnectionLost("The server closed the connection.".to_owned());
    server.fail_next(Request::Apply, lost);
    desk.press("cmd-s");
    desk.click("apply-changes");
    desk.click("close-changes");
    // The table shows the present content.
    assert_eq!(desk.document_value(1, "stock"), Some(Data::integer(5)));
    assert_eq!(
        desk.pending_documents().unwrap(),
        "1 change in products: 1 updated"
    );
    // The documents show that the server did not perform the change.
    let work = desk.document_work().unwrap();
    assert!(work.contains("does not have them yet"), "{work}");
    desk.press("cmd-s");
    desk.click("apply-changes");
    assert_eq!(on_server(&server, 0, "stock"), Some(Data::integer(77)));
    desk.edit_document(0, "stock", "78");
    let work = desk.document_work().unwrap();
    assert!(work.contains("does not have them yet"), "{work}");
}

#[gpui_kit::test]
fn a_protected_connection_asks_before_the_changes(cx: &mut TestAppContext) {
    let mut desk = Desk::new(cx);
    desk.protect(CATALOG);
    let server = desk.open_products();
    desk.edit_document(0, "stock", "77");
    desk.press("cmd-s");
    assert!(!desk.has_element("apply-changes"));
    desk.click("allow-changes");
    desk.write("Shop catalog");
    desk.press("enter");
    desk.click("apply-changes");
    assert_eq!(on_server(&server, 0, "stock"), Some(Data::integer(77)));
}

#[gpui_kit::test]
fn a_view_and_a_time_series_refuse_changes(cx: &mut TestAppContext) {
    let mut desk = Desk::new(cx);
    desk.open_catalog();
    let view = Place::new(PlaceKind::View, ["shop", "order_totals"]);
    desk.open_place(CATALOG, &view);
    assert!(desk.document_count() > 0);
    assert!(!desk.has_element("add-document"));
    let title = desk.document_titles()[1].clone();
    desk.edit_document(0, &title, "1");
    desk.press("cmd-backspace");
    desk.press("shift-cmd-n");
    assert_eq!(desk.pending_documents(), None);

    let series = Place::new(PlaceKind::TimeSeries, ["shop", "page_views"]);
    desk.open_place(CATALOG, &series);
    assert!(desk.has_element("add-document"));
    desk.select_document(0, "_id");
    desk.press("cmd-backspace");
    assert_eq!(desk.pending_documents(), None);
    desk.press("cmd-d");
    assert_eq!(
        desk.pending_documents().unwrap(),
        "1 change in page_views: 1 added"
    );
}
