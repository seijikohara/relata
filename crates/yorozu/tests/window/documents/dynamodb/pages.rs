//! A first page without items before a page with items.

use yorozu_core::{
    Backend, ChangePlan, ChangeReport, Console, Control, DocumentChange, DocumentPage,
    DocumentQuery, Documents, Error, Mark, Permit, PlaceEntry, ServerInfo, Structure,
    SyntaxProblem,
};

use super::*;

/// The account of the shop with a first page that contains no items.
#[derive(Clone, Debug)]
struct LateServer(ArchiveServer);

impl LateServer {
    fn items(&self) -> &dyn Documents {
        self.0.documents().unwrap()
    }
}

impl Backend for LateServer {
    fn info(&self) -> ServerInfo {
        self.0.info()
    }

    fn places(&self, parent: Option<&Place>, control: &Control) -> Result<Vec<PlaceEntry>, Error> {
        self.0.places(parent, control)
    }

    fn structure(&self, place: &Place, control: &Control) -> Result<Structure, Error> {
        self.0.structure(place, control)
    }

    fn documents(&self) -> Option<&dyn Documents> {
        Some(self)
    }

    fn console(&self) -> &dyn Console {
        self.0.console()
    }
}

impl Documents for LateServer {
    fn example(&self, place: &Place) -> String {
        self.items().example(place)
    }

    fn check(&self, filter: &str) -> Result<(), SyntaxProblem> {
        self.items().check(filter)
    }

    fn page(
        &self,
        place: &Place,
        query: &DocumentQuery,
        after: Option<&Mark>,
        control: &Control,
    ) -> Result<DocumentPage, Error> {
        let page = self.items().page(place, query, None, control)?;
        Ok(match after {
            Some(_) => DocumentPage { next: None, ..page },
            None => DocumentPage {
                documents: Vec::new(),
                next: Some(Mark("items".to_owned())),
                ..page
            },
        })
    }

    fn count(&self, place: &Place, filter: &str, control: &Control) -> Result<u64, Error> {
        self.items().count(place, filter, control)
    }

    fn plan(&self, place: &Place, changes: &[DocumentChange]) -> Result<ChangePlan, Error> {
        self.items().plan(place, changes)
    }

    fn apply(
        &self,
        place: &Place,
        changes: &[DocumentChange],
        permit: Permit,
        control: &Control,
    ) -> Result<ChangeReport<DocumentChange>, Error> {
        self.items().apply(place, changes, permit, control)
    }
}

impl Desk<'_> {
    /// Opens the orders, and adds an item whose key is not first.
    fn open_late_orders(&mut self) {
        self.show_store(ARCHIVE, &LateServer(ArchiveServer::new()));
        self.open_place(ARCHIVE, &table(ORDERS));
        assert_eq!(self.document_count(), 0);
        self.click("add-document");
        self.write_text(r#"{"total": 1, "placed_at": "2027-01-01", "customer": "7"}"#);
        let titles = self.document_titles();
        assert_eq!(titles, ["total", "placed_at", "customer"]);
    }
}

#[gpui_kit::test]
fn the_keys_become_the_first_columns_after_a_new_item(cx: &mut TestAppContext) {
    let mut desk = Desk::new(cx);
    desk.open_late_orders();
    desk.select_document(0, "placed_at");
    desk.click("load-more");
    let count = desk.document_count();
    assert_eq!(count, PAGE + 1);
    assert_eq!(
        desk.document_titles()[..3],
        ["customer", "placed_at", "total"]
    );
    // The selection follows its column and its item.
    let (row, column) = desk.of_grid(Grid::selected_cell).unwrap();
    assert_eq!((row, column), (count - 1, 1));
    // The key of a stored item cannot change.
    desk.select_document(0, "placed_at");
    desk.press("enter");
    assert!(desk.of_grid(Grid::field_text).is_none());
}

#[gpui_kit::test]
fn an_open_field_follows_its_key(cx: &mut TestAppContext) {
    let mut desk = Desk::new(cx);
    desk.open_late_orders();
    desk.select_document(0, "customer");
    desk.begin(|window, cx| window.click("load-more", cx));
    desk.begin(|window, cx| window.press("enter", cx));
    desk.begin(|window, cx| window.press("cmd-a", cx));
    desk.begin(|window, cx| window.input("8", cx));
    desk.finish();
    let row = desk.document_count() - 1;
    assert_eq!(row, PAGE);
    assert_eq!(desk.of_grid(Grid::field_cell), Some((row, 0)));
    assert_eq!(desk.of_grid(Grid::field_text).unwrap(), "8");
    desk.press("enter");
    let changed = Some(Data::text("8"));
    assert_eq!(desk.document_value(row, "customer"), changed);
    let placed_at = Some(Data::text("2027-01-01"));
    assert_eq!(desk.document_value(row, "placed_at"), placed_at);
    assert_eq!(desk.notice_count(), 0);
}
