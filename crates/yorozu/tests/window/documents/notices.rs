//! Several notices at the same time.

use super::*;

const PRODUCTS: &str = "products";

/// Opens the products, and returns the server with the identifier of the first product.
fn open(desk: &mut Desk<'_>) -> (DocumentServer, Data) {
    let server = desk.open_catalog();
    let place = collection(PRODUCTS);
    desk.open_place(CATALOG, &place);
    let id = server.documents_of(&place)[0].get("_id").unwrap().clone();
    (server, id)
}

fn stock(server: &DocumentServer, row: usize) -> Option<Data> {
    let documents = server.documents_of(&collection(PRODUCTS));
    documents[row].get("stock").cloned()
}

impl Desk<'_> {
    /// Moves the pointer over the notices, because only one of them is completely visible
    /// before that. Then performs the command of the only notice with a button.
    fn continue_from_the_notices(&mut self) {
        self.act(|window, cx| window.hover("continue", cx));
        self.click("continue");
    }
}

#[gpui_kit::test]
fn a_later_notice_keeps_the_way_back(cx: &mut TestAppContext) {
    let mut desk = Desk::new(cx);
    let (server, id) = open(&mut desk);
    let old = stock(&server, 1);
    desk.edit_document(1, "stock", "77");
    desk.press("cmd-s");
    desk.click("apply-changes");
    assert_eq!(stock(&server, 1), Some(Data::integer(77)));

    // The accepted text gets a notice of its own.
    desk.select_document(0, "stock");
    server.change(&collection(PRODUCTS), &id, "stock", Data::integer(5));
    desk.type_during_the_reading("78");
    desk.press("enter");
    assert_eq!(desk.notice_count(), 2);
    desk.continue_from_the_notices();
    desk.click("apply-changes");
    assert_eq!(stock(&server, 1), old);
}

#[gpui_kit::test]
fn a_later_notice_keeps_the_text_of_the_user(cx: &mut TestAppContext) {
    let mut desk = Desk::new(cx);
    let server = desk.open_catalog();
    // Only a place with several pages has a command that counts.
    let orders = collection("orders");
    desk.open_place(CATALOG, &orders);
    desk.select_document(0, "number");
    let id = desk.document_value(0, "_id").unwrap();
    server.delete(&orders, &id);
    desk.type_during_the_reading("many of them");
    assert_eq!(desk.notice_count(), 1);
    let lost = Error::ConnectionLost("The server closed the connection.".to_owned());
    server.fail_next(Request::Count, lost);
    desk.click("count");
    assert_eq!(desk.notice_count(), 2);
    // The text has no time limit.
    for _ in 0..20 {
        desk.finish();
    }
    desk.continue_from_the_notices();
    let copied = desk.cx.read_from_clipboard().unwrap().text().unwrap();
    assert_eq!(copied, "many of them");
}

#[gpui_kit::test]
fn the_next_result_replaces_the_earlier_way_back(cx: &mut TestAppContext) {
    let mut desk = Desk::new(cx);
    let (server, _) = open(&mut desk);
    let old = stock(&server, 1);
    for (row, text) in [(0, "77"), (1, "78")] {
        desk.edit_document(row, "stock", text);
        desk.press("cmd-s");
        desk.click("apply-changes");
    }
    assert_eq!(desk.notice_count(), 1);
    desk.click("continue");
    desk.click("apply-changes");
    assert_eq!(stock(&server, 0), Some(Data::integer(77)));
    assert_eq!(stock(&server, 1), old);
    // The message about the way back offers nothing more.
    assert_eq!(desk.notice_count(), 1);
    assert!(!desk.has_element("continue"));
}
