//! The tab with the keys of a Redis database.

mod changes;
mod files;
mod lifetime;
mod menu;
mod password;
mod targets;
mod values;

use std::{
    ops::{Deref, DerefMut},
    time::Duration,
};

use yorozu::ui::keys::KeysTab;
use yorozu_core::{Error, KeyItems, Place, PlaceKind, StreamEntry};

use super::{
    demo::stores::{KeyServer, Request, SESSIONS},
    *,
};

/// More rows than the window shows.
const ROWS: usize = 80;

/// The window with a tab for keys. The methods can have the names of the helpers for other
/// tabs.
struct Browser<'a>(Desk<'a>);

impl<'a> Deref for Browser<'a> {
    type Target = Desk<'a>;

    fn deref(&self) -> &Desk<'a> {
        &self.0
    }
}

impl DerefMut for Browser<'_> {
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.0
    }
}

impl<'a> Browser<'a> {
    fn new(cx: &'a mut TestAppContext) -> Self {
        Self(Desk::new(cx))
    }
}

impl Browser<'_> {
    /// Connects to the server, and opens its first database.
    fn open_keys(&mut self) -> KeyServer {
        let server = self.open_sessions();
        self.open_database();
        server
    }

    fn open_database(&mut self) {
        self.open_place(SESSIONS, &Place::new(PlaceKind::KeySpace, ["0"]));
    }

    fn keys(&mut self) -> Entity<KeysTab> {
        let tab = self.cx.update(|cx| self.shell.read(cx).keys().cloned());
        tab.expect("the tab shows keys")
    }

    /// Reads the keys whose names meet a condition.
    fn search(&mut self, pattern: &str) {
        self.press("cmd-f");
        self.write(pattern);
        self.press("enter");
    }

    /// Searches all keys of the database.
    fn search_all(&mut self, pattern: &str) {
        self.search(pattern);
        while self.has("more-keys") {
            self.click("more-keys");
        }
    }

    fn label(&mut self, id: impl Into<ElementId>) -> Option<String> {
        let id = id.into();
        self.act(|window, _| {
            let element = window.try_find(id)?;
            element.label().map(ToString::to_string)
        })
    }

    fn has(&mut self, id: &'static str) -> bool {
        self.act(|window, _| window.try_find(id).is_some())
    }

    /// Lets the time pass.
    fn wait(&mut self, seconds: u64) {
        self.cx
            .executor()
            .advance_clock(Duration::from_secs(seconds));
        self.cx.run_until_parked();
    }

    /// Returns the visible rows of the list.
    fn key_rows(&mut self) -> Vec<String> {
        self.act(|window, _| {
            let rows = (0..ROWS).filter_map(|row| window.try_find(("key", row)));
            rows.filter_map(|row| row.label().map(ToString::to_string))
                .collect()
        })
    }

    fn key_row(&mut self, name: &str) -> usize {
        let rows = self.key_rows();
        let row = rows.iter().position(|row| {
            let mut parts = row.split(',');
            parts.next() == Some(name)
        });
        row.unwrap_or_else(|| panic!("{name} is not in {rows:?}"))
    }

    /// Searches for a key, and selects it.
    fn open_key(&mut self, name: &str) {
        self.search_all(name);
        self.click(("key", 0_usize));
        assert_eq!(self.label("key-name").as_deref(), Some(name));
    }

    /// Returns the texts of the elements with a mark for the changes.
    fn elements(&mut self) -> Vec<String> {
        let tab = self.keys();
        self.cx.update(|cx| {
            let rows = tab.read(cx).grid().read(cx).rows(cx);
            rows.iter()
                .map(|row| {
                    let values: Vec<String> = row.values.iter().map(ToString::to_string).collect();
                    format!("{:?} {}", row.mark, values.join("|"))
                })
                .collect()
        })
    }

    /// Selects a cell of the elements.
    fn select_element(&mut self, row: usize, column: usize) {
        let tab = self.keys();
        self.act(|window, cx| {
            let grid = tab.read(cx).grid().clone();
            grid.update(cx, |grid, cx| grid.select(row, column, cx));
            gpui_kit::Focusable::focus_handle(&grid, cx).focus(window, cx);
        });
    }

    /// Replaces the text of a cell like a user.
    fn edit_element(&mut self, row: usize, column: usize, text: &str) {
        self.select_element(row, column);
        self.press("enter");
        self.press("cmd-a");
        self.write(text);
        self.press("enter");
    }

    /// Replaces the text of the open key.
    fn edit_text(&mut self, text: &str) {
        self.click("edit-value");
        self.press("cmd-a");
        self.write(text);
        self.click("accept-text");
    }

    /// Shows the names in groups, like a click on "Tree".
    fn show_tree(&mut self) {
        self.select_tab("list-view", 1);
    }

    /// Clicks a choice of a bar.
    fn select_tab(&mut self, bar: &'static str, index: usize) {
        self.act(|window, cx| window.within(bar).click(index, cx));
    }

    /// Returns the commands for the collected changes.
    fn pending(&mut self) -> Vec<String> {
        let tab = self.keys();
        let mut commands = self.cx.update(|cx| tab.read(cx).commands());
        // Every plan is one transaction.
        commands.retain(|command| !matches!(command.as_str(), "MULTI" | "EXEC"));
        commands
    }

    fn unfinished_keys(&mut self) -> Option<String> {
        let tab = self.keys();
        self.cx.update(|cx| tab.read(cx).unfinished_work(cx))
    }

    /// Reviews the changes, and sends them.
    fn apply(&mut self) {
        self.press("cmd-s");
        self.click("apply-changes");
    }
}

fn hash(server: &KeyServer, name: &str) -> Vec<(String, String)> {
    let Some(KeyItems::Hash(items)) = server.items(name) else {
        panic!("{name} is not a hash");
    };
    let text = |bytes: Vec<u8>| String::from_utf8(bytes).unwrap();
    let items = items.into_iter();
    items
        .map(|(name, value)| (text(name), text(value)))
        .collect()
}

#[gpui_kit::test]
fn the_list_shows_how_much_the_server_examined(cx: &mut TestAppContext) {
    let mut desk = Browser::new(cx);
    desk.open_keys();
    assert_eq!(
        desk.label("keys-footer").unwrap(),
        "500 keys, 500 of 1,200 examined"
    );
    desk.click("more-keys");
    assert_eq!(
        desk.label("keys-footer").unwrap(),
        "1,000 keys, 1,000 of 1,200 examined"
    );
    desk.click("more-keys");
    assert_eq!(
        desk.label("keys-footer").unwrap(),
        "1,200 keys, all examined"
    );
    assert!(!desk.has("more-keys"));
}

#[gpui_kit::test]
fn a_condition_can_need_another_request(cx: &mut TestAppContext) {
    let mut desk = Browser::new(cx);
    desk.open_keys();
    desk.search("tags:*");
    let summary = desk.label("keys-footer").unwrap();
    assert!(summary.contains("of 1,200 examined"), "{summary}");
    desk.search_all("tags:*");
    let summary = desk.label("keys-footer").unwrap();
    assert_eq!(summary, "48 keys, all examined");
    assert!(desk.key_rows().iter().all(|row| row.contains(", Set, ")));
}

#[gpui_kit::test]
fn the_keys_of_later_pages_stay_after_a_change(cx: &mut TestAppContext) {
    let mut desk = Browser::new(cx);
    desk.open_keys();
    // The key is not in the part that the server examines first.
    desk.search("*:home");
    assert!(desk.key_rows().is_empty());
    desk.search_all("*:home");
    let rows = desk.key_rows();
    desk.click(("key", 0_usize));
    desk.edit_text("changed");
    desk.apply();
    let names = |rows: &[String]| -> Vec<String> {
        let names = rows.iter().filter_map(|row| row.split(',').next());
        names.map(str::to_owned).collect()
    };
    assert!(!rows.is_empty());
    assert_eq!(names(&desk.key_rows()), names(&rows));
    assert!(!desk.has("more-keys"));
}

#[gpui_kit::test]
fn a_wrong_condition_keeps_the_keys(cx: &mut TestAppContext) {
    let mut desk = Browser::new(cx);
    desk.open_keys();
    let row = desk.key_rows().remove(0);
    let name = row.split(',').next().unwrap();
    desk.search("[");
    assert!(desk.has("retry"));
    assert_eq!(desk.key_row(name), 0);
    desk.press("cmd-a");
    desk.search("events");
    assert!(!desk.has("retry"));
    assert_eq!(desk.key_rows().len(), 1);
}

#[gpui_kit::test]
fn an_old_answer_does_not_replace_a_new_one(cx: &mut TestAppContext) {
    let mut desk = Browser::new(cx);
    desk.open_keys();
    // Both requests wait, and the first one can answer last.
    desk.press("cmd-f");
    desk.write("events");
    desk.begin(|window, cx| window.press("enter", cx));
    desk.begin(|window, cx| {
        window.press("cmd-a", cx);
        window.input("page:home", cx);
        window.press("enter", cx);
    });
    desk.finish();
    let rows = desk.key_rows();
    assert!(
        rows.len() == 1 && rows[0].starts_with("page:home"),
        "{rows:?}"
    );
    // The same is true for the values of two keys.
    desk.search("*o*:*e");
    let last = desk.key_rows()[0].clone();
    desk.begin(|window, cx| window.click(("key", 0_usize), cx));
    desk.begin(|window, cx| window.press("down", cx));
    desk.begin(|window, cx| window.press("up", cx));
    desk.finish();
    let name = desk.label("key-name").unwrap();
    assert!(last.starts_with(&format!("{name},")), "{name}, {last}");
}

#[gpui_kit::test]
fn the_user_can_stop_a_request(cx: &mut TestAppContext) {
    let mut desk = Browser::new(cx);
    desk.open_keys();
    desk.begin(|window, cx| window.press("cmd-r", cx));
    desk.begin(|window, cx| window.click("stop-keys", cx));
    desk.finish();
    assert!(desk.has("retry"));
    assert_eq!(
        desk.label("keys-footer").unwrap(),
        "500 keys, 500 of 1,200 examined"
    );
    desk.click("retry");
    assert!(!desk.has("retry"));
}

#[gpui_kit::test]
fn a_failure_offers_another_attempt(cx: &mut TestAppContext) {
    let mut desk = Browser::new(cx);
    let server = desk.open_keys();
    desk.search("page:home");
    server.fail_next(Request::Read, Error::ConnectionLost("the end".to_owned()));
    desk.click(("key", 0_usize));
    assert!(desk.has("retry-value"));
    desk.click("retry-value");
    assert!(!desk.has("retry-value"));
    assert!(
        desk.label("key-facts")
            .unwrap()
            .starts_with("Never expires")
    );
}

#[gpui_kit::test]
fn the_tree_groups_the_names(cx: &mut TestAppContext) {
    let mut desk = Browser::new(cx);
    desk.open_keys();
    desk.search("*:p*");
    while desk.has("more-keys") {
        desk.click("more-keys");
    }
    let count = desk.key_rows().len();
    desk.press("tab");
    desk.show_tree();
    let rows = desk.key_rows();
    assert!(rows.len() < count, "{rows:?}");
    let position = rows.iter().position(|row| row.starts_with("tags:, "));
    let position = position.unwrap();
    desk.click(("key", position));
    let open = desk.key_rows();
    assert!(open[position + 1].starts_with("tags:p"), "{open:?}");
    // The arrow closes the group again.
    desk.press("left");
    assert_eq!(desk.key_rows(), rows);
}

#[gpui_kit::test]
fn the_deletion_of_a_group_concerns_the_keys_that_the_app_read(cx: &mut TestAppContext) {
    let mut desk = Browser::new(cx);
    desk.open_keys();
    desk.show_tree();
    let rows = desk.key_rows();
    let position = rows.iter().position(|row| row.starts_with("stock:, "));
    let position = position.unwrap();
    let count: usize = rows[position]
        .split([',', ' '])
        .find_map(|part| part.parse().ok())
        .unwrap();
    assert!(count < 48, "{count}");
    desk.click(("key", position));
    desk.press("cmd-backspace");
    assert!(desk.pending().is_empty());
    desk.click("perform");
    assert_eq!(desk.pending().len(), count);
    assert!(desk.pending()[0].starts_with("UNLINK stock:"));
    // The same command keeps the keys.
    desk.press("cmd-backspace");
    assert!(desk.pending().is_empty());
}

#[gpui_kit::test]
fn several_keys_disappear_together(cx: &mut TestAppContext) {
    let mut desk = Browser::new(cx);
    let server = desk.open_keys();
    desk.search("tags:*");
    let rows = desk.key_rows();
    let names: Vec<&str> = rows
        .iter()
        .filter_map(|row| row.split(',').next())
        .collect();
    desk.click(("key", 0_usize));
    desk.press("shift-down");
    desk.press("shift-down");
    assert_eq!(desk.label("keys-footer").unwrap(), "3 keys selected");
    desk.press("cmd-backspace");
    assert_eq!(
        desk.unfinished_keys().unwrap(),
        "3 changes in database 0. The database does not have them yet."
    );
    assert!(desk.key_rows()[1].contains(", Deleted"));
    desk.apply();
    assert!(!desk.has("pending-changes"));
    assert!(names[..3].iter().all(|name| server.items(name).is_none()));
    assert!(server.items(names[3]).is_some());
    assert!(!desk.key_rows().iter().any(|row| row.starts_with(names[0])));
    assert_eq!(desk.unfinished_keys(), None);
}

#[gpui_kit::test]
fn a_hash_changes_after_the_review(cx: &mut TestAppContext) {
    let mut desk = Browser::new(cx);
    let server = desk.open_keys();
    desk.open_key("config:shop");
    let before = hash(&server, "config:shop");
    assert_eq!(before[0], ("currency".to_owned(), "EUR".to_owned()));
    desk.edit_element(0, 1, r"US\x44\n");
    desk.edit_element(1, 0, "free-from");
    desk.select_element(2, 0);
    desk.press("cmd-backspace");
    let elements = desk.elements();
    assert_eq!(elements[0], "Updated currency|USD\n");
    assert!(elements[1].starts_with("Deleted free-delivery-from|"));
    assert!(elements[2].starts_with("Deleted maintenance|"));
    assert!(elements[3].starts_with("Added free-from|"));
    // Nothing reaches the server before the review.
    assert_eq!(hash(&server, "config:shop"), before);
    let commands = desk.pending();
    assert_eq!(commands[0], r#"HSET config:shop currency "USD\n""#);
    assert_eq!(commands.len(), 4);

    desk.apply();
    let after = hash(&server, "config:shop");
    let names: Vec<&str> = after.iter().map(|(name, _)| name.as_str()).collect();
    assert_eq!(names, ["currency", "free-from"]);
    assert_eq!(after[0].1, "USD\n");
    assert_eq!(desk.elements().len(), 2);

    // The message offers the way back.
    desk.click("continue");
    desk.click("apply-changes");
    let mut restored = hash(&server, "config:shop");
    let mut expected = before;
    restored.sort();
    expected.sort();
    assert_eq!(restored, expected);
    assert_eq!(desk.elements().len(), 3);
}

#[gpui_kit::test]
fn the_steps_go_back_and_forth(cx: &mut TestAppContext) {
    let mut desk = Browser::new(cx);
    desk.open_keys();
    desk.open_key("config:shop");
    desk.edit_element(0, 1, "USD");
    desk.edit_element(0, 1, "JPY");
    assert_eq!(desk.pending(), ["HSET config:shop currency JPY"]);
    desk.press("cmd-z");
    assert_eq!(desk.pending(), ["HSET config:shop currency USD"]);
    desk.press("cmd-z");
    assert!(desk.pending().is_empty());
    assert!(desk.elements()[0].starts_with("None currency|EUR"));
    desk.press("shift-cmd-z");
    assert_eq!(desk.pending().len(), 1);
    desk.click("discard");
    assert!(!desk.has("pending-changes"));
    desk.press("cmd-z");
    assert_eq!(desk.pending().len(), 1);
    // The first value removes the change.
    desk.edit_element(0, 1, "EUR");
    assert!(desk.pending().is_empty());
}

#[gpui_kit::test]
fn a_wrong_value_stays_in_its_field(cx: &mut TestAppContext) {
    let mut desk = Browser::new(cx);
    desk.open_keys();
    desk.open_key("ranking:products");
    let before = desk.elements();
    desk.edit_element(0, 1, "many");
    assert!(desk.pending().is_empty());
    // The tab does not leave the value.
    desk.press("cmd-s");
    assert!(!desk.has("apply-changes"));
    desk.press("escape");
    assert_eq!(desk.elements(), before);
    desk.edit_element(0, 0, r"a\q");
    desk.press("escape");
    assert!(desk.pending().is_empty());
    desk.edit_element(0, 1, "7.25");
    assert!(desk.pending()[0].starts_with("ZADD ranking:products 7.25 "));
}
