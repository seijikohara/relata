//! The commands for the selected keys.

use super::*;

impl Browser<'_> {
    /// Clicks a row with the Command key.
    fn toggle_key(&mut self, name: &str) {
        let row = self.key_row(name);
        self.act(|window, cx| {
            let options =
                gpui_kit::test::ClickOptions::new().with_modifiers(gpui_kit::Modifiers::command());
            window.click_with_options(("key", row), options, cx);
        });
    }

    /// Opens the menu of a row, and selects a command. The number starts with 1.
    fn select_command(&mut self, name: &str, number: usize) {
        let row = self.key_row(name);
        self.act(|window, cx| window.right_click(("key", row), cx));
        for _ in 0..number {
            self.press("down");
        }
        self.press("enter");
    }
}

/// Selects the second of two keys while the first one is open.
fn select_another_key<'a>(cx: &'a mut TestAppContext) -> (Browser<'a>, KeyServer) {
    let mut desk = Browser::new(cx);
    let server = desk.open_keys();
    for name in ["m:1", "m:2"] {
        server.put(name, KeyItems::Text(name.into()));
    }
    desk.search_all("m:*");
    let row = desk.key_row("m:1");
    desk.click(("key", row));
    desk.toggle_key("m:2");
    desk.toggle_key("m:1");
    assert_eq!(desk.label("key-name").as_deref(), Some("m:1"));
    (desk, server)
}

#[gpui_kit::test]
fn the_menu_changes_the_expiry_of_the_selected_key(cx: &mut TestAppContext) {
    let (mut desk, _) = select_another_key(cx);
    desk.select_command("m:2", 3);
    assert_eq!(desk.label("changed-key").as_deref(), Some("m:2"));
    desk.select_value("expiry-choice", 1);
    desk.write("5 s");
    desk.click("perform");
    assert_eq!(desk.pending(), ["PEXPIRE m:2 5000"]);
    assert_eq!(desk.label("key-name").as_deref(), Some("m:2"));
}

#[gpui_kit::test]
fn the_menu_renames_the_selected_key(cx: &mut TestAppContext) {
    let (mut desk, server) = select_another_key(cx);
    desk.select_command("m:2", 2);
    assert_eq!(desk.label("changed-key").as_deref(), Some("m:2"));
    desk.press("cmd-a");
    desk.write("m:3");
    desk.click("perform");
    assert_eq!(desk.pending(), ["RENAMENX m:2 m:3"]);
    desk.apply();
    assert!(server.items("m:2").is_none() && server.items("m:3").is_some());
    assert!(server.items("m:1").is_some());
}

#[gpui_kit::test]
fn a_wrong_value_of_the_open_key_stops_the_menu(cx: &mut TestAppContext) {
    let (mut desk, _) = select_another_key(cx);
    desk.click("edit-value");
    desk.write(r"\q");
    desk.select_command("m:2", 2);
    assert!(!desk.has("changed-key"));
    assert!(desk.has("accept-text"));
    assert_eq!(desk.label("key-name").as_deref(), Some("m:1"));
}

#[gpui_kit::test]
fn the_buttons_change_the_open_key(cx: &mut TestAppContext) {
    let (mut desk, _) = select_another_key(cx);
    desk.click("change-expiry");
    assert_eq!(desk.label("changed-key").as_deref(), Some("m:1"));
    desk.click("cancel");
    desk.click("rename-key");
    assert_eq!(desk.label("changed-key").as_deref(), Some("m:1"));
}

#[gpui_kit::test]
fn the_keys_of_the_menu_change_no_selected_key(cx: &mut TestAppContext) {
    let (mut desk, _) = select_another_key(cx);
    let row = desk.key_row("m:2");
    desk.press_in_menu(("key", row));
    assert!(desk.pending().is_empty(), "{:?}", desk.pending());
    assert_eq!(desk.label("key-name").as_deref(), Some("m:1"));
    assert!(!desk.has_dialog());
}

#[gpui_kit::test]
fn the_selected_key_stays_after_a_refresh(cx: &mut TestAppContext) {
    let (mut desk, server) = select_another_key(cx);
    let row = desk.key_row("m:1");
    desk.click(("key", row));
    server.put("m:0", KeyItems::Text(b"0".into()));
    desk.press("cmd-r");
    assert_ne!(desk.key_row("m:1"), row);
    desk.press("cmd-backspace");
    assert_eq!(desk.pending(), ["UNLINK m:1"]);
    desk.press("cmd-z");

    // Without the key, the next command concerns no other key.
    server.delete("m:1");
    desk.press("cmd-r");
    desk.press("cmd-backspace");
    assert!(desk.pending().is_empty(), "{:?}", desk.pending());
}
