//! Pictures of the tab with the keys of a Redis database.

use gpui_kit::Focusable as _;
use yorozu::ui::keys::KeysTab;
use yorozu_core::KeyItems;

use super::*;

/// The largest number of requests that a search of the sample needs.
const SEARCHES: usize = 3;

impl Scene<'_> {
    fn open_keys(&mut self) -> Result<KeyServer> {
        let server = KeyServer::new();
        let place = Place::new(PlaceKind::KeySpace, ["0"]);
        self.open_store(SESSIONS, server.clone(), &place)?;
        Ok(server)
    }

    /// Changes the tab with the keys.
    fn keys(
        &mut self,
        act: impl FnOnce(&mut KeysTab, &mut Window, &mut Context<KeysTab>),
    ) -> Result<()> {
        let tab = self.cx.update(|cx| self.shell.read(cx).keys().cloned());
        let tab = tab.context("The tab shows no keys")?;
        self.update(|window, cx| tab.update(cx, |tab, cx| act(tab, window, cx)))
    }

    fn search_keys(&mut self, pattern: &'static str) -> Result<()> {
        self.press("cmd-f cmd-a")?;
        self.write(pattern)?;
        self.press("enter")?;
        for _ in 0..SEARCHES {
            self.update(|window, cx| {
                if window.try_find("more-keys").is_some() {
                    window.click("more-keys", cx);
                }
            })?;
        }
        Ok(())
    }

    fn open_key(&mut self, name: &'static str) -> Result<()> {
        self.search_keys(name)?;
        self.update(|window, cx| window.click(("key", 0_usize), cx))
    }

    fn select_element(&mut self, row: usize, column: usize) -> Result<()> {
        self.keys(|tab, window, cx| {
            tab.grid().update(cx, |grid, cx| {
                grid.select(row, column, cx);
                grid.focus_handle(cx).focus(window, cx);
            });
        })
    }

    fn show_groups(&mut self) -> Result<()> {
        self.update(|window, cx| window.within("list-view").click(1_usize, cx))
    }

    pub fn keys_hash(&mut self) -> Result<()> {
        self.open_keys()?;
        self.open_key("config:shop")?;
        self.select_element(1, 1)
    }

    pub fn keys_session(&mut self) -> Result<()> {
        self.open_keys()?;
        self.search_keys("session:*")?;
        self.update(|window, cx| window.click(("key", 2_usize), cx))
    }

    pub fn keys_tree(&mut self) -> Result<()> {
        self.open_keys()?;
        self.search_keys("*")?;
        self.show_groups()?;
        self.update(|window, cx| window.click(("key", 1_usize), cx))?;
        self.press("right down")
    }

    /// Adds, changes, and deletes elements, but not in the database.
    pub fn keys_changes(&mut self) -> Result<()> {
        self.open_keys()?;
        self.open_key("ranking:products")?;
        self.select_element(1, 1)?;
        self.press("enter cmd-a")?;
        self.write("99.5")?;
        self.press("enter")?;
        self.select_element(3, 0)?;
        self.press("cmd-backspace")?;
        self.click("add-element")?;
        self.write("paper-lantern-green")?;
        self.press("tab")?;
        self.write("12")?;
        self.click("perform")
    }
}

impl Scene<'_> {
    pub fn keys_review(&mut self) -> Result<()> {
        self.keys_changes()?;
        self.press("cmd-s")
    }

    pub fn keys_document(&mut self) -> Result<()> {
        self.open_keys()?;
        self.search_keys("cart:*")?;
        self.update(|window, cx| window.click(("key", 3_usize), cx))
    }

    pub fn keys_document_text(&mut self) -> Result<()> {
        self.keys_document()?;
        self.click("edit-value")
    }

    pub fn keys_text(&mut self) -> Result<()> {
        self.open_keys()?;
        self.open_key("page:home")
    }

    pub fn keys_text_editor(&mut self) -> Result<()> {
        self.keys_text()?;
        self.click("edit-value")?;
        self.press("cmd-a")?;
        self.write("a\\x")?;
        self.click("accept-text")
    }

    pub fn keys_bytes(&mut self) -> Result<()> {
        let server = self.open_keys()?;
        let bytes = (0..=u8::MAX).rev().cycle().take(600).collect();
        server.put("image:logo", KeyItems::Text(bytes));
        self.open_key("image:logo")
    }

    pub fn keys_stream(&mut self) -> Result<()> {
        self.open_keys()?;
        self.open_key("events")?;
        self.select_element(0, 1)?;
        self.click("filter-elements")?;
        self.write("a")
    }

    pub fn keys_unknown(&mut self) -> Result<()> {
        let server = self.open_keys()?;
        server.put("filter:names", KeyItems::Unknown);
        self.open_key("filter:names")
    }

    pub fn keys_problem(&mut self) -> Result<()> {
        self.open_keys()?;
        self.search_keys("[")
    }

    pub fn keys_new(&mut self) -> Result<()> {
        self.keys_text()?;
        self.click("new-key")?;
        self.write("page:home")
    }

    pub fn keys_expiry(&mut self) -> Result<()> {
        self.keys_session()?;
        self.click("change-expiry")
    }

    pub fn keys_group_deletion(&mut self) -> Result<()> {
        self.keys_tree()?;
        self.press("up cmd-backspace")
    }

    pub fn keys_password(&mut self) -> Result<()> {
        self.press("cmd-n")?;
        self.write("redis://:secret@db.example.com:6379/0")
    }
}
