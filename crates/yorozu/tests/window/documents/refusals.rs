//! The documents that the user cannot change.

use super::*;

const PRODUCTS: &str = "products";

impl Desk<'_> {
    /// Returns the reason against changes in the panel of the selected document.
    fn refusal(&mut self) -> Option<String> {
        self.act(|window, _| {
            let reason = window.try_find("document-refusal")?;
            reason.label().map(ToString::to_string)
        })
    }
}

#[gpui_kit::test]
fn a_document_without_an_identifier_keeps_the_selection(cx: &mut TestAppContext) {
    let mut desk = Desk::new(cx);
    let server = desk.open_catalog();
    server.remove_identifiers(&collection(PRODUCTS));
    desk.open_place(CATALOG, &collection(PRODUCTS));
    desk.select_document(5, "name");
    desk.press("cmd-r");
    let selected = desk.of_grid(Grid::selected_cell);
    assert_eq!(selected.map(|(row, _)| row), Some(5));

    // The app cannot find the same document on the server, so it accepts no change.
    let reason = desk.refusal().unwrap();
    assert!(reason.contains("no field _id"), "{reason}");
    assert!(!desk.has_element("edit-document"));
    desk.edit_document(5, "name", "Lamp");
    desk.press("cmd-backspace");
    assert_eq!(desk.pending_documents(), None);
    // A copy gets an identifier.
    desk.select_document(5, "name");
    desk.press("cmd-d");
    assert_eq!(
        desk.pending_documents().unwrap(),
        "1 change in products: 1 added"
    );
}

#[gpui_kit::test]
fn a_document_with_a_reason_does_not_stop_the_others(cx: &mut TestAppContext) {
    let mut desk = Desk::new(cx);
    let server = desk.open_catalog();
    let place = collection(PRODUCTS);
    let id = server.documents_of(&place)[0].get("_id").unwrap().clone();
    let old = Data::typed("DBPointer", [Data::text("products")]);
    server.change(&place, &id, "origin", old);
    desk.open_place(CATALOG, &place);
    desk.select_document(0, "name");
    let reason = desk.refusal().unwrap();
    assert!(reason.contains("DBPointer"), "{reason}");
    assert!(!desk.has_element("edit-document"));
    desk.edit_document(0, "name", "Lamp");
    desk.press("cmd-backspace");
    assert_eq!(desk.pending_documents(), None);

    desk.select_document(1, "name");
    assert_eq!(desk.refusal(), None);
    assert!(desk.has_element("edit-document"));
    desk.edit_document(1, "name", "Lamp");
    desk.select_document(2, "name");
    desk.press("cmd-backspace");
    assert_eq!(
        desk.pending_documents().unwrap(),
        "2 changes in products: 1 updated, 1 deleted"
    );
}

#[gpui_kit::test]
fn a_reason_of_the_place_is_above_the_table(cx: &mut TestAppContext) {
    let mut desk = Desk::new(cx);
    desk.open_catalog();
    let view = Place::new(PlaceKind::View, ["shop", "order_totals"]);
    desk.open_place(CATALOG, &view);
    desk.select_document(0, "_id");
    assert_eq!(desk.refusal(), None);
    assert!(!desk.has_element("edit-document"));
}
