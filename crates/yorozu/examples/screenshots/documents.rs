//! Pictures of the tab with documents, nodes, and relationships.

use gpui_kit::Focusable as _;
use yorozu::ui::documents::{DocumentsTab, View as DocumentsView};

use super::*;

const LAMP: &str = "\
{
  \"name\": \"Lamp\",
  \"color\": \"moss\",
  \"price\": 48,
  \"size\": { \"width\": 20, \"height\": 35 }
}";

impl Scene<'_> {
    fn open_collection(&mut self, name: &str) -> Result<()> {
        let place = Place::new(PlaceKind::Collection, ["shop", name]);
        self.open_store(CATALOG, DocumentServer::new(), &place)
    }

    pub fn open_graph(&mut self, kind: PlaceKind, name: &str) -> Result<()> {
        let place = Place::new(kind, ["neo4j", name]);
        self.open_store(RECOMMENDATIONS, GraphServer::new(), &place)
    }

    /// Changes the tab with the documents.
    pub fn documents(
        &mut self,
        act: impl FnOnce(&mut DocumentsTab, &mut Window, &mut Context<DocumentsTab>),
    ) -> Result<()> {
        let tab = self
            .cx
            .update(|cx| self.shell.read(cx).documents().cloned());
        let tab = tab.context("The tab shows no documents")?;
        self.update(|window, cx| tab.update(cx, |tab, cx| act(tab, window, cx)))
    }

    /// Selects a value, and returns the position of its column.
    fn select_value(&mut self, row: usize, title: &str) -> Result<usize> {
        let mut column = None;
        self.documents(|tab, window, cx| {
            tab.grid().update(cx, |grid, cx| {
                column = grid.titles(cx).iter().position(|name| name == title);
                if let Some(column) = column {
                    grid.select(row, column, cx);
                    grid.focus_handle(cx).focus(window, cx);
                }
            });
        })?;
        column.with_context(|| format!("The table has no column {title}"))
    }

    pub fn select_document(&mut self, row: usize, title: &str) -> Result<()> {
        self.select_value(row, title).map(|_| ())
    }

    pub fn change_document(&mut self, row: usize, title: &str, text: &'static str) -> Result<()> {
        self.select_document(row, title)?;
        self.press("enter cmd-a")?;
        self.write(text)?;
        self.press("enter")
    }

    pub fn documents_table(&mut self) -> Result<()> {
        self.open_collection("orders")?;
        self.click("count")?;
        // The table does not scroll to a column at the left.
        self.select_document(2, "number")
    }

    /// Adds, changes, and deletes products, but not in the database.
    pub fn documents_changes(&mut self) -> Result<()> {
        self.open_collection("products")?;
        self.change_document(1, "price", "19.90")?;
        self.select_document(4, "name")?;
        self.press("cmd-backspace")?;
        self.click("add-document")?;
        self.press("cmd-a")?;
        self.write(LAMP)?;
        self.press("cmd-enter")?;
        self.select_document(1, "price")
    }

    pub fn documents_review(&mut self) -> Result<()> {
        self.documents_changes()?;
        self.press("cmd-s")
    }

    pub fn documents_text(&mut self) -> Result<()> {
        self.open_collection("products")?;
        self.select_document(3, "name")?;
        self.click("edit-document")?;
        self.press("cmd-a")?;
        self.write("{ \"_id\": 1, \"name\": \"Lamp\" }")?;
        self.press("cmd-enter")
    }

    pub fn documents_problem(&mut self) -> Result<()> {
        self.open_collection("orders")?;
        self.click("condition")?;
        self.write("{ status: 'open', total: { $gt: }")
    }

    pub fn documents_wrong_value(&mut self) -> Result<()> {
        self.open_collection("products")?;
        self.change_document(2, "stock", "many")
    }

    pub fn documents_structure(&mut self) -> Result<()> {
        self.open_collection("orders")?;
        self.documents(|tab, window, cx| tab.show(DocumentsView::Structure, window, cx))
    }

    pub fn documents_empty(&mut self) -> Result<()> {
        self.open_collection("products")?;
        self.click("condition")?;
        self.write("{ name: 'Nothing' }")?;
        self.press("enter")
    }

    pub fn documents_menu(&mut self) -> Result<()> {
        self.open_graph(PlaceKind::Label, "Customer")?;
        let row = 3;
        let column = self.select_value(row, "name")?;
        let cell = ("table-cell", ((row as u64) << 32) | column as u64);
        if !self.update(|window, _| window.try_find(cell).is_some())? {
            // In a narrow window, the identifiers leave no space for the other columns. The
            // panel gives its space to the table.
            self.update(|window, cx| window.dispatch_action(Box::new(ToggleInspector), cx))?;
            self.update(|_, _| {})?;
            self.select_document(row, "name")?;
        }
        self.update(|window, cx| window.right_click(cell, cx))
    }

    pub fn documents_nodes(&mut self) -> Result<()> {
        self.open_graph(PlaceKind::Label, "Customer")?;
        self.select_document(1, "name")
    }

    pub fn documents_relationship(&mut self) -> Result<()> {
        self.open_graph(PlaceKind::RelationshipType, "BOUGHT")?;
        self.click("add-document")?;
        self.click("accept-value")
    }

    pub fn documents_export(&mut self) -> Result<()> {
        self.open_collection("orders")?;
        self.press("shift-cmd-e")
    }
}
