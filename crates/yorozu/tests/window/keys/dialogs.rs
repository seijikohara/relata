//! The dialogs for a key.

use super::*;

#[gpui_kit::test]
fn the_key_tab_visits_the_fields_of_a_new_key(cx: &mut TestAppContext) {
    let mut desk = Browser::new(cx);
    desk.open_keys();
    desk.click("new-key");
    // The last field accepts the key Tab as a part of its text.
    assert_eq!(desk.walk(3), ["session:42", "Text", "Value"]);
    desk.press("escape");
    desk.open_key("queue:emails");
    desk.click("add-element");
    assert_eq!(desk.walk(4), ["Value", "At the end", "Cancel", "Add"]);
}

#[gpui_kit::test]
fn a_second_click_on_the_time_returns_to_its_field(cx: &mut TestAppContext) {
    let mut desk = Browser::new(cx);
    desk.open_keys();
    desk.open_key("page:home");
    desk.click("change-expiry");
    assert_eq!(desk.walk(3), ["Change", "Close", "Keep the key"]);
    desk.press("shift-tab");
    // The key Return selects the value again, and changes nothing.
    desk.press("enter");
    assert!(desk.has_dialog());
    desk.select_value("expiry-choice", 1);
    desk.write("2 h");
    desk.press("tab");
    desk.select_value("expiry-choice", 1);
    desk.press("cmd-a");
    desk.write("3 h");
    desk.click("perform");
    assert_eq!(desk.pending(), ["PEXPIRE page:home 10800000"]);
}

#[gpui_kit::test]
fn a_key_needs_a_name(cx: &mut TestAppContext) {
    let mut desk = Browser::new(cx);
    desk.open_keys();
    desk.open_key("config:shop");
    desk.click("rename-key");
    desk.press("cmd-a");
    desk.press("backspace");
    desk.press("enter");
    assert!(desk.has_dialog());
    assert!(desk.shows_text("Enter a name."));
    desk.write("config:store");
    desk.press("enter");
    assert!(!desk.has_dialog());
    assert_eq!(desk.pending(), ["RENAMENX config:shop config:store"]);
}

#[gpui_kit::test]
fn the_arrow_keys_select_a_value(cx: &mut TestAppContext) {
    let mut desk = Browser::new(cx);
    desk.open_keys();
    desk.open_key("page:home");
    desk.click("change-expiry");
    desk.walk(2);
    // The field for the time appears, and gets the focus.
    desk.press("right");
    desk.write("2 h");
    desk.press("enter");
    assert_eq!(desk.pending(), ["PEXPIRE page:home 7200000"]);
}
