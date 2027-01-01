//! Pictures of Cassandra.

use yorozu::ui::documents::View as DocumentsView;

use super::*;

const STATEMENTS: &str = "\
-- The newest orders of a customer
SELECT placed_at, number, status, total, categories
FROM shop.orders_by_customer
WHERE customer = 'a-42'
LIMIT 5;

DESCRIBE KEYSPACES;
";
const WIDE_DELETION: &str = "DELETE FROM shop.orders_by_customer WHERE customer = 'a-42'";

impl Scene<'_> {
    fn open_timeline(&mut self, kind: PlaceKind, name: &str) -> Result<()> {
        let place = Place::new(kind, ["shop", name]);
        self.open_store(TIMELINE, TimelineServer::new(), &place)
    }

    /// Opens a console with a text, and presses keys.
    fn timeline_console(&mut self, text: &'static str, keys: &'static str) -> Result<()> {
        self.open_timeline(PlaceKind::Table, "orders_by_customer")?;
        self.open_console(TIMELINE, text, keys)
    }

    /// Shows the values of a row in a tree.
    pub fn timeline_rows(&mut self) -> Result<()> {
        self.open_timeline(PlaceKind::Table, "orders_by_customer")?;
        self.select_document(2, "status")
    }

    pub fn timeline_view(&mut self) -> Result<()> {
        self.open_timeline(PlaceKind::View, "orders_by_status")?;
        self.click("condition")?;
        self.write("status = 'open' AND placed_at > '2026-12-01'")?;
        self.press("enter")
    }

    /// Shows the proposal for a condition without the primary key.
    pub fn timeline_filtering(&mut self) -> Result<()> {
        self.open_timeline(PlaceKind::Table, "orders_by_customer")?;
        self.click("condition")?;
        self.write("status = 'open'")?;
        self.press("enter")
    }

    pub fn timeline_review(&mut self) -> Result<()> {
        self.open_timeline(PlaceKind::Table, "customers")?;
        self.change_document(1, "city", "Osaka")?;
        self.select_document(4, "name")?;
        self.press("cmd-backspace")?;
        self.click("add-document")?;
        self.press("cmd-a")?;
        self.write("{\"id\": UUID(), \"name\": \"Noor Haddad\", \"created_at\": Timestamp()}")?;
        self.press("cmd-enter cmd-s")
    }

    pub fn timeline_structure(&mut self) -> Result<()> {
        self.open_timeline(PlaceKind::Table, "orders_by_customer")?;
        self.documents(|tab, window, cx| tab.show(DocumentsView::Structure, window, cx))
    }

    pub fn timeline_console_result(&mut self) -> Result<()> {
        self.timeline_console(STATEMENTS, "shift-cmd-enter")
    }

    pub fn timeline_console_danger(&mut self) -> Result<()> {
        self.timeline_console(WIDE_DELETION, "cmd-enter")
    }

    pub fn timeline_console_examples(&mut self) -> Result<()> {
        self.timeline_console("", "cmd-up")
    }

    pub fn timeline_connection(&mut self) -> Result<()> {
        let id = TIMELINE.to_owned().into();
        self.shell(|shell, window, cx| shell.edit_connection(&id, window, cx))
    }
}
