//! The selection and the open field while the server answers with other columns.

use super::*;

const PRODUCTS: &str = "products";
/// A field that only the first product has.
const NOTE: &str = "note";

/// Opens the products after the first one got a note at the end, and returns the server with
/// the first product.
fn open(desk: &mut Desk<'_>) -> (DocumentServer, Data) {
    let server = desk.open_catalog();
    let place = collection(PRODUCTS);
    let id = server.documents_of(&place)[0].get("_id").unwrap().clone();
    server.change(&place, &id, NOTE, Data::text("fragile"));
    desk.open_place(CATALOG, &place);
    let first = server.documents_of(&place).remove(0);
    (server, first)
}

/// Returns a document with the last field directly after the identifier.
fn with_last_field_first(document: &Data) -> Data {
    let mut fields = document.fields().unwrap().clone();
    let last = fields.pop().unwrap();
    fields.insert(1, last);
    Data::Object(fields)
}

fn without(document: &Data, name: &str) -> Data {
    let mut fields = document.fields().unwrap().clone();
    fields.retain(|(field, _)| field != name);
    Data::Object(fields)
}

impl Desk<'_> {
    /// Returns the row and the title of the column of the selected cell.
    fn selected_name(&mut self) -> Option<(usize, String)> {
        let (row, column) = self.of_grid(Grid::selected_cell)?;
        Some((row, self.document_titles()[column].clone()))
    }
}

#[gpui_kit::test]
fn an_open_field_follows_its_column(cx: &mut TestAppContext) {
    let mut desk = Desk::new(cx);
    let (server, first) = open(&mut desk);
    desk.select_document(0, NOTE);
    server.replace(&collection(PRODUCTS), with_last_field_first(&first));
    desk.type_during_the_reading("heavy");
    assert_eq!(desk.document_titles()[1], NOTE);
    assert_eq!(desk.selected_name(), Some((0, NOTE.to_owned())));
    assert_eq!(desk.of_grid(Grid::field_text).unwrap(), "heavy");
    assert_eq!(desk.of_grid(Grid::field_cell), Some((0, 1)));
    assert_eq!(desk.pending_documents(), None);
    assert_eq!(desk.notice_count(), 0);

    // The user continues in the same field.
    desk.write(" load");
    desk.press("enter");
    let text = Some(Data::text("heavy load"));
    assert_eq!(desk.document_value(0, NOTE), text);
    let sku = first.get("sku").cloned();
    assert_eq!(desk.document_value(0, "sku"), sku);
}

#[gpui_kit::test]
fn a_field_without_its_column_offers_the_text(cx: &mut TestAppContext) {
    let mut desk = Desk::new(cx);
    let (server, first) = open(&mut desk);
    desk.select_document(0, NOTE);
    server.replace(&collection(PRODUCTS), without(&first, NOTE));
    desk.type_during_the_reading("heavy");
    assert!(!desk.document_titles().contains(&NOTE.to_owned()));
    assert!(desk.of_grid(Grid::field_text).is_none());
    assert_eq!(desk.pending_documents(), None);
    // A command for the row still concerns the same document.
    assert_eq!(desk.selected_name(), Some((0, "_id".to_owned())));
    desk.click("continue");
    let copied = desk.cx.read_from_clipboard().unwrap().text().unwrap();
    assert_eq!(copied, "heavy");
}

#[gpui_kit::test]
fn a_field_without_its_column_and_without_a_change_closes(cx: &mut TestAppContext) {
    let mut desk = Desk::new(cx);
    let (server, first) = open(&mut desk);
    desk.select_document(0, NOTE);
    server.replace(&collection(PRODUCTS), without(&first, NOTE));
    desk.type_during_the_reading("fragile");
    assert!(desk.of_grid(Grid::field_text).is_none());
    assert_eq!(desk.pending_documents(), None);
    assert_eq!(desk.notice_count(), 0);
}

#[gpui_kit::test]
fn the_selection_follows_its_column(cx: &mut TestAppContext) {
    let mut desk = Desk::new(cx);
    let (server, first) = open(&mut desk);
    desk.select_document(0, NOTE);
    server.replace(&collection(PRODUCTS), with_last_field_first(&first));
    desk.press("cmd-r");
    assert_eq!(desk.selected_name(), Some((0, NOTE.to_owned())));
    // The next command changes the field that the user selected.
    desk.press("alt-cmd-backspace");
    assert_eq!(desk.document_value(0, NOTE), Some(Data::Null));
    let sku = first.get("sku").cloned();
    assert_eq!(desk.document_value(0, "sku"), sku);
}

#[gpui_kit::test]
fn the_selection_of_a_missing_document_ends(cx: &mut TestAppContext) {
    let mut desk = Desk::new(cx);
    let (server, _) = open(&mut desk);
    let place = collection(PRODUCTS);
    desk.select_document(1, "name");
    server.delete(&place, server.documents_of(&place)[1].get("_id").unwrap());
    desk.press("cmd-r");
    assert_eq!(desk.selected_name(), None);
    // The next command does not concern the document that has the place now.
    desk.press("cmd-backspace");
    assert_eq!(desk.pending_documents(), None);
}
