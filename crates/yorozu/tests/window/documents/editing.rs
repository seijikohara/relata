//! The editors while the server answers with other documents.

use gpui_kit::component::WindowExt as _;

use super::*;

const PRODUCTS: &str = "products";

/// Opens the products, and returns the server with the first product.
fn open(desk: &mut Desk<'_>) -> (DocumentServer, Data) {
    let server = desk.open_catalog();
    let place = collection(PRODUCTS);
    desk.open_place(CATALOG, &place);
    let first = server.documents_of(&place).remove(0);
    (server, first)
}

fn id_of(document: &Data) -> &Data {
    document.get("_id").unwrap()
}

/// Returns the product with an identifier from the server.
fn on_server(server: &DocumentServer, id: &Data) -> Option<Data> {
    let mut documents = server.documents_of(&collection(PRODUCTS)).into_iter();
    documents.find(|document| id_of(document) == id)
}

/// Something that the user does in the window.
type UserStep<'a> = &'a dyn Fn(&mut Window, &mut App);

impl Desk<'_> {
    /// Starts to read the documents again, and performs steps before the answer.
    fn during_the_reading(&mut self, steps: &[UserStep<'_>]) {
        self.begin(|window, cx| window.press("cmd-r", cx));
        for step in steps {
            self.begin(|window, cx| step(window, cx));
        }
        self.finish();
    }

    /// Replaces the text of the selected cell without an end before the answer.
    fn type_during_the_reading(&mut self, text: &str) {
        self.during_the_reading(&[
            &|window, cx| window.press("enter", cx),
            &|window, cx| window.press("cmd-a", cx),
            &|window, cx| window.input(text, cx),
        ]);
    }

    fn notice_count(&mut self) -> usize {
        self.act(|window, cx| window.notifications(cx).len())
    }

    fn change_label(&mut self) -> String {
        self.act(|window, _| {
            let row = window.find(("change", 0_usize));
            row.label().map(ToString::to_string).unwrap()
        })
    }
}

#[gpui_kit::test]
fn a_text_keeps_the_later_change_of_another_user(cx: &mut TestAppContext) {
    let mut desk = Desk::new(cx);
    let (server, first) = open(&mut desk);
    desk.select_document(0, "name");
    server.change(
        &collection(PRODUCTS),
        id_of(&first),
        "stock",
        Data::integer(5),
    );
    desk.during_the_reading(&[&|window, cx| window.click("edit-document", cx)]);
    assert_eq!(desk.document_value(0, "stock"), Some(Data::integer(5)));
    // The text still has the earlier number.
    let mut fields = first.fields().unwrap().clone();
    let name = fields.iter_mut().find(|(name, _)| name == "name").unwrap();
    name.1 = Data::text("Lamp");
    desk.press("cmd-a");
    desk.write(&Data::Object(fields).to_text());
    assert_eq!(desk.notice_count(), 0);
    desk.press("cmd-enter");
    assert!(!desk.has_element("accept-value"));
    assert_eq!(desk.notice_count(), 1);

    desk.press("cmd-s");
    let label = desk.change_label();
    assert!(label.contains("after: \"Lamp\""), "{label}");
    assert!(!label.contains("stock"), "{label}");
    desk.click("apply-changes");
    let stored = on_server(&server, id_of(&first)).unwrap();
    assert_eq!(stored.get("name"), Some(&Data::text("Lamp")));
    assert_eq!(stored.get("stock"), Some(&Data::integer(5)));
}

#[gpui_kit::test]
fn a_cell_conflicts_with_the_later_change_of_another_user(cx: &mut TestAppContext) {
    let mut desk = Desk::new(cx);
    let (server, first) = open(&mut desk);
    desk.select_document(0, "stock");
    server.change(
        &collection(PRODUCTS),
        id_of(&first),
        "stock",
        Data::integer(5),
    );
    desk.type_during_the_reading("77");
    desk.press("enter");
    assert_eq!(desk.document_value(0, "stock"), Some(Data::integer(77)));
    assert_eq!(desk.notice_count(), 1);
    desk.press("cmd-s");
    desk.click("apply-changes");
    let label = desk.change_label();
    assert!(label.contains("The server has 5 now."), "{label}");
    let stored = on_server(&server, id_of(&first)).unwrap();
    assert_eq!(stored.get("stock"), Some(&Data::integer(5)));
}

#[gpui_kit::test]
fn an_equal_document_needs_no_notice(cx: &mut TestAppContext) {
    let mut desk = Desk::new(cx);
    open(&mut desk);
    desk.select_document(0, "stock");
    desk.type_during_the_reading("77");
    desk.press("enter");
    assert_eq!(desk.document_value(0, "stock"), Some(Data::integer(77)));
    assert_eq!(desk.notice_count(), 0);
}

#[gpui_kit::test]
fn the_text_of_a_missing_document_becomes_a_change(cx: &mut TestAppContext) {
    let mut desk = Desk::new(cx);
    let (server, first) = open(&mut desk);
    desk.select_document(0, "stock");
    server.delete(&collection(PRODUCTS), id_of(&first));
    desk.type_during_the_reading("77");
    assert!(desk.of_grid(Grid::field_text).is_none());
    assert_eq!(desk.notice_count(), 1);
    assert_eq!(
        desk.pending_documents().unwrap(),
        "1 change in products: 1 updated"
    );
    desk.press("cmd-s");
    desk.click("apply-changes");
    let label = desk.change_label();
    assert!(label.contains("does not have it any more"), "{label}");
}

#[gpui_kit::test]
fn the_user_can_copy_a_wrong_text_of_a_missing_document(cx: &mut TestAppContext) {
    let mut desk = Desk::new(cx);
    let (server, first) = open(&mut desk);
    desk.select_document(0, "stock");
    server.delete(&collection(PRODUCTS), id_of(&first));
    desk.type_during_the_reading("many of them");
    assert!(desk.of_grid(Grid::field_text).is_none());
    assert_eq!(desk.pending_documents(), None);
    desk.click("continue");
    let copied = desk.cx.read_from_clipboard().unwrap().text().unwrap();
    assert_eq!(copied, "many of them");
}

#[gpui_kit::test]
fn an_open_text_of_a_missing_document_becomes_a_change(cx: &mut TestAppContext) {
    let mut desk = Desk::new(cx);
    let (server, first) = open(&mut desk);
    desk.select_document(0, "name");
    server.delete(&collection(PRODUCTS), id_of(&first));
    desk.during_the_reading(&[&|window, cx| window.click("edit-document", cx)]);
    assert!(desk.has_element("accept-value"));
    let id = id_of(&first).to_text();
    desk.press("cmd-a");
    desk.write(&format!("{{\"_id\": {id}, \"name\": \"Lamp\"}}"));
    desk.press("cmd-enter");
    assert!(!desk.has_element("accept-value"));
    assert_eq!(desk.notice_count(), 1);
    assert_eq!(
        desk.pending_documents().unwrap(),
        "1 change in products: 1 updated"
    );
}
