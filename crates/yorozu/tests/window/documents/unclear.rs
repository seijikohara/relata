//! The changes after an answer without a clear end.

use super::*;

const PRODUCTS: &str = "products";

fn products() -> Place {
    collection(PRODUCTS)
}

fn open(desk: &mut Desk<'_>) -> (DocumentServer, Vec<Data>) {
    let server = desk.open_catalog();
    desk.open_place(CATALOG, &products());
    let documents = server.documents_of(&products());
    (server, documents)
}

fn id_of(document: &Data) -> &Data {
    document.get("_id").unwrap()
}

fn lost() -> Error {
    Error::ConnectionLost("The server closed the connection.".to_owned())
}

impl Desk<'_> {
    /// Sends the changes. The server performs `act`, and does not answer.
    fn lose_the_answer(&mut self, server: &DocumentServer, act: impl FnOnce()) {
        self.press("cmd-s");
        server.fail_next(Request::Apply, lost());
        act();
        self.click("apply-changes");
        self.click("close-changes");
    }

    /// Adds a document with an identifier to the changes.
    fn add_lamp(&mut self) {
        self.click("add-document");
        self.press("cmd-a");
        self.write("{\"name\": \"Lamp\", \"_id\": \"new\", \"price\": 1.50}");
        self.press("cmd-enter");
    }

    pub(super) fn is_unclear(&mut self) -> bool {
        let work = self.document_work();
        work.is_some_and(|work| work.contains("possibly has them"))
    }
}

#[gpui_kit::test]
fn an_update_on_the_server_leaves_the_list(cx: &mut TestAppContext) {
    let mut desk = Desk::new(cx);
    let (server, documents) = open(&mut desk);
    desk.edit_document(0, "stock", "77");
    desk.lose_the_answer(&server, || {
        server.change(
            &products(),
            id_of(&documents[0]),
            "stock",
            Data::integer(77),
        );
    });
    assert_eq!(desk.pending_documents(), None);
    assert_eq!(desk.notice_count(), 1);
    assert_eq!(desk.document_value(0, "stock"), Some(Data::integer(77)));
    // The earlier states contain the change, so they cannot return.
    desk.press("cmd-z");
    assert_eq!(desk.pending_documents(), None);

    // The next change starts from the present content.
    desk.edit_document(0, "stock", "78");
    desk.press("cmd-s");
    desk.click("apply-changes");
    let stock = server.documents_of(&products())[0].get("stock").cloned();
    assert_eq!(stock, Some(Data::integer(78)));
}

#[gpui_kit::test]
fn an_update_that_the_server_does_not_have_is_clear(cx: &mut TestAppContext) {
    let mut desk = Desk::new(cx);
    let (server, _) = open(&mut desk);
    desk.edit_document(0, "stock", "77");
    desk.lose_the_answer(&server, || {});
    assert_eq!(
        desk.pending_documents().unwrap(),
        "1 change in products: 1 updated"
    );
    assert!(!desk.is_unclear());
    assert_eq!(desk.notice_count(), 0);
}

#[gpui_kit::test]
fn an_update_with_the_value_of_another_user_stays_unclear(cx: &mut TestAppContext) {
    let mut desk = Desk::new(cx);
    let (server, documents) = open(&mut desk);
    desk.edit_document(0, "stock", "77");
    desk.lose_the_answer(&server, || {
        server.change(&products(), id_of(&documents[0]), "stock", Data::integer(5));
    });
    assert!(desk.pending_documents().is_some());
    assert!(desk.is_unclear());
    assert_eq!(desk.notice_count(), 0);
}

#[gpui_kit::test]
fn a_new_document_on_the_server_has_one_row(cx: &mut TestAppContext) {
    let mut desk = Desk::new(cx);
    let (server, documents) = open(&mut desk);
    desk.add_lamp();
    desk.lose_the_answer(&server, || {
        // The server moves the identifier, and writes the number in its own way.
        let stored = "{\"_id\": \"new\", \"name\": \"Lamp\", \"price\": 1.5}";
        server.put(&products(), Data::parse(stored).unwrap());
    });
    assert_eq!(desk.pending_documents(), None);
    assert_eq!(desk.document_count(), documents.len() + 1);
    // The selection follows the document to its place in the order.
    let (row, _) = desk.of_grid(Grid::selected_cell).unwrap();
    assert_eq!(desk.document_value(row, "_id"), Some(Data::text("new")));
}

#[gpui_kit::test]
fn a_new_document_that_the_table_does_not_show_stays_unclear(cx: &mut TestAppContext) {
    let mut desk = Desk::new(cx);
    let (server, _) = open(&mut desk);
    desk.add_lamp();
    desk.lose_the_answer(&server, || {});
    assert_eq!(
        desk.pending_documents().unwrap(),
        "1 change in products: 1 added"
    );
    assert!(desk.is_unclear());
}

#[gpui_kit::test]
fn a_deletion_stays_in_the_list(cx: &mut TestAppContext) {
    let mut desk = Desk::new(cx);
    let (server, documents) = open(&mut desk);
    desk.select_document(0, "name");
    desk.press("cmd-backspace");
    desk.lose_the_answer(&server, || {
        server.delete(&products(), id_of(&documents[0]));
    });
    assert_eq!(
        desk.pending_documents().unwrap(),
        "1 change in products: 1 deleted"
    );
    assert!(desk.is_unclear());
    assert_eq!(desk.notice_count(), 0);
}

#[gpui_kit::test]
fn a_part_on_the_server_leaves_the_list(cx: &mut TestAppContext) {
    let mut desk = Desk::new(cx);
    let (server, documents) = open(&mut desk);
    for (row, text) in [(0, "77"), (1, "78"), (2, "79")] {
        desk.edit_document(row, "stock", text);
    }
    desk.lose_the_answer(&server, || {
        server.change(
            &products(),
            id_of(&documents[0]),
            "stock",
            Data::integer(77),
        );
    });
    assert_eq!(
        desk.pending_documents().unwrap(),
        "2 changes in products: 2 updated"
    );
    assert!(!desk.is_unclear());
    assert_eq!(desk.document_value(0, "stock"), Some(Data::integer(77)));
    assert_eq!(desk.document_value(1, "stock"), Some(Data::integer(78)));
    assert_eq!(desk.notice_count(), 1);
}

#[gpui_kit::test]
fn the_documents_from_before_the_attempt_prove_nothing(cx: &mut TestAppContext) {
    let mut desk = Desk::new(cx);
    let server = desk.open_catalog();
    let orders = collection("orders");
    desk.open_place(CATALOG, &orders);
    desk.edit_document(0, "number", "77");
    // The reading after the attempt fails, too.
    server.fail_next(Request::Read, lost());
    desk.lose_the_answer(&server, || {});
    assert!(desk.is_unclear());
    // The next page does not contain the changed document.
    desk.select_document(PAGE - 1, "number");
    desk.finish();
    assert_eq!(desk.document_count(), 2 * PAGE);
    assert!(desk.is_unclear());
    desk.press("cmd-r");
    assert!(!desk.is_unclear());
}

#[gpui_kit::test]
fn an_edit_during_the_check_starts_from_the_change(cx: &mut TestAppContext) {
    let mut desk = Desk::new(cx);
    let (server, documents) = open(&mut desk);
    let id = id_of(&documents[0]);
    desk.edit_document(0, "stock", "77");
    server.fail_next(Request::Read, lost());
    desk.lose_the_answer(&server, || {
        server.change(&products(), id, "stock", Data::integer(77));
    });
    assert!(desk.is_unclear());
    desk.select_document(0, "stock");
    desk.type_during_the_reading("78");
    assert_eq!(desk.pending_documents(), None);
    assert_eq!(desk.of_grid(Grid::field_text).unwrap(), "78");
    desk.press("enter");
    desk.press("cmd-s");
    desk.click("apply-changes");
    let stock = server.documents_of(&products())[0].get("stock").cloned();
    assert_eq!(stock, Some(Data::integer(78)));
}

#[gpui_kit::test(iterations = 20)]
fn a_reading_during_the_application_keeps_the_other_changes(cx: &mut TestAppContext) {
    let mut desk = Desk::new(cx);
    let (server, documents) = open(&mut desk);
    desk.edit_document(0, "stock", "77");
    desk.edit_document(1, "stock", "78");
    server.fail_next(Request::Read, lost());
    desk.lose_the_answer(&server, || {});
    assert!(desk.is_unclear());
    // The server performs the first change, and refuses the second one.
    let id = id_of(&documents[1]);
    server.change(&products(), id, "stock", Data::integer(5));
    desk.during_the_reading(&[&|window, cx| window.press("cmd-s", cx), &|window, cx| {
        window.click("apply-changes", cx)
    }]);
    let stocks = server.documents_of(&products()).into_iter().take(2);
    let stocks: Vec<_> = stocks
        .map(|product| product.get("stock").cloned())
        .collect();
    assert_eq!(stocks, [Some(Data::integer(77)), Some(Data::integer(5))]);
    assert_eq!(
        desk.pending_documents().unwrap(),
        "1 change in products: 1 updated"
    );
}
