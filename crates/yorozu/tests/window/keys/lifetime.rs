//! The end of a key, unusual keys, and the files with keys.

use std::fs;

use super::*;

#[gpui_kit::test]
fn the_time_of_a_key_runs_until_its_end(cx: &mut TestAppContext) {
    let mut desk = Browser::new(cx);
    let server = desk.open_keys();
    desk.open_key("page:home");
    desk.click("change-expiry");
    desk.select_tab("expiry-choice", 1);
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
    desk.select_tab("expiry-choice", 1);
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

#[gpui_kit::test]
fn the_selected_keys_go_to_a_file(cx: &mut TestAppContext) {
    let folder = tempfile::tempdir().unwrap();
    let file = folder.path().join("keys.json");
    let mut desk = Browser::new(cx);
    desk.open_keys();
    desk.search_all("queue:*");
    let tab = desk.keys();
    let target = file.clone();
    desk.act(|window, cx| tab.update(cx, |tab, cx| tab.export_to(target, window, cx)));
    let text = fs::read_to_string(&file).unwrap();
    let keys: serde_json::Value = serde_json::from_str(&text).unwrap();
    assert_eq!(keys.as_array().unwrap().len(), 1);
    assert_eq!(keys[0]["key"], "queue:emails");
    assert_eq!(keys[0]["type"], "list");
    assert!(keys[0]["ttl"].is_null());
    // The file has the parts that the window does not show.
    assert_eq!(keys[0]["value"].as_array().unwrap().len(), 240);
}

#[gpui_kit::test]
fn a_failed_export_leaves_no_file(cx: &mut TestAppContext) {
    let folder = tempfile::tempdir().unwrap();
    let file = folder.path().join("keys.json");
    let mut desk = Browser::new(cx);
    let server = desk.open_keys();
    let tab = desk.keys();
    server.fail_next(Request::Read, Error::ConnectionLost("the end".to_owned()));
    let target = file.clone();
    desk.act(|window, cx| tab.update(cx, |tab, cx| tab.export_to(target, window, cx)));
    assert!(!file.exists());
    assert_eq!(fs::read_dir(folder.path()).unwrap().count(), 0);
    assert!(!desk.has("exporting"));
}

#[gpui_kit::test]
fn the_whole_value_goes_to_a_file(cx: &mut TestAppContext) {
    let folder = tempfile::tempdir().unwrap();
    let file = folder.path().join("value.txt");
    // The value has more bytes than the first part and than the window shows.
    let content = b"0123456789".repeat(300_000);
    let mut desk = Browser::new(cx);
    let server = desk.open_keys();
    server.put("big", KeyItems::Text(content.clone()));
    desk.open_key("big");
    // The app never changes a part of a value.
    desk.click("edit-value");
    assert!(!desk.has("accept-text"));
    let tab = desk.keys();
    let target = file.clone();
    desk.act(|window, cx| tab.update(cx, |tab, cx| tab.save_value_to(target, window, cx)));
    assert!(fs::read(&file).unwrap() == content);
}
