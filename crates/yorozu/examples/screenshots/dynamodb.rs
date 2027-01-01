//! Pictures of DynamoDB.

use yorozu::ui::documents::View as DocumentsView;

use super::*;

const STATEMENTS: &str = "\
-- The open orders with a high total
SELECT \"customer\", \"placed_at\", \"total\", \"note\"
FROM \"orders\".\"by-status\"
WHERE \"status\" = 'open' AND \"total\" > 100;

ListTables
";
const WRONG_STATEMENT: &str = "SELECT * FORM \"orders\"";

impl Scene<'_> {
    fn open_archive(&mut self, kind: PlaceKind, names: &[&str]) -> Result<()> {
        let place = Place::new(kind, names.iter().copied());
        self.open_store(ARCHIVE, ArchiveServer::new(), &place)
    }

    /// Opens a console with a text, and presses keys.
    fn archive_console(&mut self, text: &'static str, keys: &'static str) -> Result<()> {
        self.open_archive(PlaceKind::Table, &["orders"])?;
        self.open_console(ARCHIVE, text, keys)
    }

    /// Shows the tree of an item. The table has the items of the same customer together.
    pub fn archive_items(&mut self) -> Result<()> {
        self.open_archive(PlaceKind::Table, &["orders"])?;
        self.select_document(2, "status")
    }

    pub fn archive_index(&mut self) -> Result<()> {
        self.open_archive(PlaceKind::SecondaryIndex, &["orders", "by-status"])?;
        self.click("condition")?;
        self.write("\"status\" = 'open'")?;
        self.press("enter")
    }

    pub fn archive_review(&mut self) -> Result<()> {
        self.open_archive(PlaceKind::Table, &["customers"])?;
        self.change_document(1, "city", "Osaka")?;
        self.select_document(4, "name")?;
        self.press("cmd-backspace")?;
        self.click("add-document")?;
        self.press("cmd-a")?;
        self.write("{\"id\": 900, \"name\": \"Noor Haddad\", \"tags\": StringSet([\"new\"])}")?;
        self.press("cmd-enter cmd-s")
    }

    pub fn archive_structure(&mut self) -> Result<()> {
        self.open_archive(PlaceKind::Table, &["orders"])?;
        self.documents(|tab, window, cx| tab.show(DocumentsView::Structure, window, cx))
    }

    pub fn archive_console_result(&mut self) -> Result<()> {
        self.archive_console(STATEMENTS, "shift-cmd-enter")
    }

    pub fn archive_console_problem(&mut self) -> Result<()> {
        self.archive_console(WRONG_STATEMENT, "cmd-enter")
    }

    pub fn archive_console_examples(&mut self) -> Result<()> {
        self.archive_console("", "cmd-up")
    }

    pub fn archive_connection(&mut self) -> Result<()> {
        let id = ARCHIVE.to_owned().into();
        self.shell(|shell, window, cx| shell.edit_connection(&id, window, cx))
    }
}
