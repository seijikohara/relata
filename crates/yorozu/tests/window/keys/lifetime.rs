//! The end of a key, and unusual keys.

use super::*;

#[gpui_kit::test]
fn the_time_of_a_key_runs_until_its_end(cx: &mut TestAppContext) {
    let mut desk = Browser::new(cx);
    let server = desk.open_keys();
    desk.open_key("page:home");
    desk.click("change-expiry");
    desk.select_value("expiry-choice", 1);
    desk.write("40 s");
    desk.click("perform");
    desk.apply();
    let earlier = desk.label("key-facts").unwrap();
    desk.wait(5);
    assert_ne!(desk.label("key-facts").unwrap(), earlier);
    assert!(!desk.has("read-list"));

    server.delete("page:home");
    desk.wait(40);
    assert!(desk.has("read-list"));
    let row = desk.key_rows()[0].clone();
    assert!(row.contains(", Gone"), "{row}");
}

#[gpui_kit::test]
fn the_time_in_the_dialog_has_all_seconds(cx: &mut TestAppContext) {
    let mut desk = Browser::new(cx);
    desk.open_keys();
    desk.open_key("config:shop");
    desk.click("change-expiry");
    desk.select_value("expiry-choice", 1);
    desk.write("90061 s");
    desk.click("perform");
    let expected = ["PEXPIRE config:shop 90061000"];
    assert_eq!(desk.pending(), expected);
    // The time stays without a change of the text.
    desk.click("change-expiry");
    desk.click("perform");
    assert_eq!(desk.pending(), expected);
    // The addition shows that the text has the seconds.
    desk.click("change-expiry");
    desk.press("cmd-right");
    desk.write(" 5 s");
    desk.click("perform");
    assert_eq!(desk.pending(), ["PEXPIRE config:shop 90066000"]);

    desk.apply();
    desk.click("change-expiry");
    desk.click("perform");
    assert!(desk.pending().is_empty());
    assert!(!desk.has("perform"));
}

#[gpui_kit::test]
fn an_unknown_type_offers_the_console(cx: &mut TestAppContext) {
    let mut desk = Browser::new(cx);
    let server = desk.open_keys();
    server.put("filter:names", KeyItems::Unknown);
    desk.search_all("filter:names");
    assert_eq!(desk.key_rows()[0], "filter:names, MBbloom--");
    desk.click(("key", 0_usize));
    assert!(!desk.has("add-element"));
    assert!(!desk.has("edit-value"));
    desk.click("open-console");
    assert!(desk.cx.update(|cx| desk.0.shell.read(cx).keys().is_none()));
}

#[gpui_kit::test]
fn a_name_without_a_text_has_an_unambiguous_form(cx: &mut TestAppContext) {
    let mut desk = Browser::new(cx);
    desk.open_keys();
    desk.search_all("cache:*");
    desk.click(("key", 0_usize));
    assert_eq!(
        desk.label("key-name").as_deref(),
        Some(r"cache:\xff\x00\x9c")
    );
    desk.press("cmd-backspace");
    assert_eq!(desk.pending(), [r#"UNLINK "cache:\xff\x00\x9c""#]);
}

impl Browser<'_> {
    /// Opens a key, and sets its time.
    fn open_ending_key(&mut self, name: &str, time: &str) {
        self.open_key(name);
        self.click("change-expiry");
        self.select_value("expiry-choice", 1);
        self.write(time);
        self.click("perform");
        self.apply();
    }
}

#[gpui_kit::test]
fn a_failure_at_the_end_of_a_key_stays(cx: &mut TestAppContext) {
    let mut desk = Browser::new(cx);
    let server = desk.open_keys();
    desk.open_ending_key("page:home", "5 s");
    server.fail_next(Request::Read, Error::ConnectionLost("the end".to_owned()));
    desk.wait(6);
    for _ in 0..5 {
        assert!(desk.has("retry-value"));
        desk.wait(1);
    }
    server.delete("page:home");
    desk.click("retry-value");
    assert!(desk.has("read-list"));
}

#[gpui_kit::test]
fn a_stop_at_the_end_of_a_key_stays(cx: &mut TestAppContext) {
    let mut desk = Browser::new(cx);
    let server = desk.open_keys();
    desk.open_ending_key("page:home", "5 s");
    server.fail_next(Request::Read, Error::Canceled);
    desk.wait(6);
    for _ in 0..5 {
        assert!(desk.has("retry-value"));
        desk.wait(1);
    }
}

#[gpui_kit::test]
fn another_time_has_its_own_end(cx: &mut TestAppContext) {
    let mut desk = Browser::new(cx);
    let server = desk.open_keys();
    // The sample server returns the complete time again, like after another client changed it.
    desk.open_ending_key("page:home", "5 s");
    desk.wait(6);
    assert!(!desk.has("read-list"));
    server.delete("page:home");
    desk.wait(6);
    assert!(desk.has("read-list"));
}

#[gpui_kit::test]
fn a_new_key_can_have_the_name_of_an_ended_key(cx: &mut TestAppContext) {
    let mut desk = Browser::new(cx);
    let server = desk.open_keys();
    desk.open_key("page:home");
    server.delete("page:home");
    desk.press("cmd-r");
    assert!(desk.has("read-list"));
    desk.click("new-key");
    desk.write("page:home");
    desk.press("tab");
    desk.press("tab");
    desk.write("new");
    desk.click("perform");
    assert!(!desk.has("read-list"));
    desk.edit_text("newer");
    desk.apply();
    assert_eq!(
        server.items("page:home"),
        Some(KeyItems::Text(b"newer".into()))
    );
}

#[gpui_kit::test]
fn the_undo_of_a_key_with_the_name_of_an_ended_key_closes_it(cx: &mut TestAppContext) {
    let mut desk = Browser::new(cx);
    let server = desk.open_keys();
    desk.open_ending_key("page:home", "5 s");
    server.delete("page:home");
    desk.wait(6);
    // The list still shows the earlier key.
    let row = desk.key_rows()[0].clone();
    assert!(row.contains(", Gone"), "{row}");
    for is_undo in [true, false] {
        desk.click("new-key");
        desk.write("page:home");
        desk.press("tab");
        desk.press("tab");
        desk.write("new");
        desk.click("perform");
        assert_eq!(desk.label("key-name").as_deref(), Some("page:home"));
        if is_undo {
            desk.press("cmd-z");
        } else {
            desk.click("discard");
        }
        // The right side asks for another key.
        assert!(!desk.has("key-name"));
        assert_eq!(desk.unfinished_keys(), None);
    }
}
