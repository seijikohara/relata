//! Pictures of a search engine.

use yorozu::ui::documents::View as DocumentsView;

use super::*;

const REQUESTS: &str = "\
// The open orders with the highest total
GET /orders/_search
{
  \"query\": { \"term\": { \"status\": \"open\" } },
  \"sort\": [{ \"total\": \"desc\" }],
  \"size\": 20
}

GET /_cat/indices
";
const UNKNOWN_QUERY: &str = "\
GET /orders/_search
{
  \"query\": {
    \"terminal\": { \"status\": \"open\" }
  }
}
";

impl Scene<'_> {
    fn open_search(&mut self, kind: PlaceKind, name: &str) -> Result<()> {
        let place = Place::new(kind, [name]);
        self.open_store(SEARCH, SearchServer::new(), &place)
    }

    /// Opens a console with a text, and presses keys.
    fn search_console(&mut self, text: &'static str, keys: &'static str) -> Result<()> {
        self.open_search(PlaceKind::Index, "products")?;
        self.open_console(SEARCH, text, keys)
    }

    pub fn search_documents(&mut self) -> Result<()> {
        self.open_search(PlaceKind::Alias, "orders")?;
        self.click("condition")?;
        self.write("status:open AND total:>100")?;
        self.press("enter")?;
        self.select_document(2, "number")
    }

    pub fn search_query(&mut self) -> Result<()> {
        self.open_search(PlaceKind::Index, "orders-2026")?;
        self.click("condition")?;
        self.write("{\"range\": {\"total\": {\"gt\": 100}}}")?;
        self.press("enter")?;
        self.click("condition")?;
        self.press("cmd-a")?;
        self.write("(status:open")
    }

    /// Orders the documents by a field that contains only words.
    pub fn search_order(&mut self) -> Result<()> {
        self.open_search(PlaceKind::Index, "orders-2026")?;
        self.click("order")?;
        self.write("note")?;
        self.press("enter")
    }

    pub fn search_review(&mut self) -> Result<()> {
        self.open_search(PlaceKind::Index, "products")?;
        self.change_document(1, "price", "19.90")?;
        self.select_document(4, "name")?;
        self.press("cmd-backspace")?;
        self.click("add-document")?;
        self.press("cmd-a")?;
        self.write("{\"name\": \"Lamp\", \"color\": \"moss\", \"price\": 48.00}")?;
        self.press("cmd-enter cmd-s")
    }

    pub fn search_structure(&mut self) -> Result<()> {
        self.open_search(PlaceKind::Index, "products")?;
        self.documents(|tab, window, cx| tab.show(DocumentsView::Structure, window, cx))
    }

    pub fn search_stream(&mut self) -> Result<()> {
        self.open_search(PlaceKind::DataStream, "page-views")?;
        self.select_document(1, "path")
    }

    pub fn search_requests(&mut self) -> Result<()> {
        self.search_console(REQUESTS, "shift-cmd-enter")
    }

    pub fn search_indexes(&mut self) -> Result<()> {
        self.search_console("GET /_cat/indices", "cmd-enter")
    }

    pub fn search_problem(&mut self) -> Result<()> {
        self.search_console(UNKNOWN_QUERY, "shift-cmd-enter")
    }

    pub fn search_danger(&mut self) -> Result<()> {
        self.search_console("DELETE /products", "cmd-enter")
    }

    pub fn search_examples(&mut self) -> Result<()> {
        self.search_console("", "cmd-up")
    }

    pub fn search_connection(&mut self) -> Result<()> {
        self.press("cmd-n")?;
        let url = "http://elastic:key@search.example.com:9200/shop".to_owned();
        self.update(|_, cx| cx.write_to_clipboard(gpui_kit::ClipboardItem::new_string(url)))?;
        self.press("cmd-v")
    }
}
