//! The files with keys and with values.

use std::{fs, path::Path};

use gpui_kit::component::WindowExt as _;
use tempfile::TempDir;

use super::*;

impl Browser<'_> {
    /// Selects the place for the file, and waits for the file.
    fn choose_file(&mut self, file: &Path) {
        self.start_file(file);
        self.finish();
    }

    /// Selects the place for the file, and returns before the app reads the first value.
    fn start_file(&mut self, file: &Path) {
        let path = file.to_owned();
        self.cx.simulate_new_path_selection(|_| Some(path));
        while !self.begin(|window, _| window.try_find("exporting").is_some()) {
            assert!(self.cx.executor().tick());
        }
    }

    fn notice_count(&mut self) -> usize {
        self.act(|window, cx| window.notifications(cx).len())
    }
}

/// Returns the names in the file. A stop and a failure leave no other file in the folder.
fn names(folder: &TempDir) -> Vec<String> {
    let files = fs::read_dir(folder.path()).unwrap();
    let mut files: Vec<_> = files.map(|file| file.unwrap().path()).collect();
    let Some(file) = files.pop() else {
        return Vec::new();
    };
    assert!(files.is_empty());
    let keys: serde_json::Value = serde_json::from_slice(&fs::read(file).unwrap()).unwrap();
    let names = keys.as_array().unwrap().iter();
    let mut names: Vec<String> = names
        .map(|key| key["key"].as_str().unwrap().to_owned())
        .collect();
    names.sort();
    names
}

#[gpui_kit::test]
fn the_read_keys_go_to_a_file(cx: &mut TestAppContext) {
    let folder = tempfile::tempdir().unwrap();
    let file = folder.path().join("keys.json");
    let mut desk = Browser::new(cx);
    desk.open_keys();
    desk.search_all("queue:*");
    desk.click("export");
    desk.choose_file(&file);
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
    server.fail_next(Request::Read, Error::ConnectionLost("the end".to_owned()));
    desk.click("export");
    desk.choose_file(&file);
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
    desk.click("save-value");
    desk.choose_file(&file);
    assert!(fs::read(&file).unwrap() == content);
}

#[gpui_kit::test]
fn a_selection_limits_the_file(cx: &mut TestAppContext) {
    let folder = tempfile::tempdir().unwrap();
    let mut desk = Browser::new(cx);
    let server = desk.open_keys();
    for name in ["m:1", "m:2", "m:3"] {
        server.put(name, KeyItems::Text(name.into()));
    }
    desk.search_all("m:*");
    desk.click(("key", 0_usize));
    desk.press("shift-down");
    let mut selected = desk.key_rows();
    selected.truncate(2);
    let selected = selected.iter().map(|row| row.split(',').next().unwrap());
    let mut selected: Vec<String> = selected.map(str::to_owned).collect();
    selected.sort();
    desk.click("export");
    // The next click does not change the file.
    desk.click(("key", 2_usize));
    desk.choose_file(&folder.path().join("keys.json"));
    assert_eq!(names(&folder), selected);
}

#[gpui_kit::test]
fn a_new_key_does_not_select_all_keys_for_the_file(cx: &mut TestAppContext) {
    let mut desk = Browser::new(cx);
    desk.open_keys();
    desk.click("new-key");
    desk.write("only:here");
    desk.press("tab");
    desk.press("tab");
    desk.write("x");
    desk.click("perform");
    assert!(desk.key_rows()[0].starts_with("only:here"));
    desk.click(("key", 0_usize));
    desk.click("export");
    assert!(!desk.cx.did_prompt_for_new_path());
    assert_eq!(desk.notice_count(), 1);
}

#[gpui_kit::test]
fn the_end_of_the_tab_stops_the_file(cx: &mut TestAppContext) {
    let folder = tempfile::tempdir().unwrap();
    let mut desk = Browser::new(cx);
    desk.open_keys();
    desk.search_all("queue:*");
    desk.click("export");
    desk.start_file(&folder.path().join("keys.json"));
    desk.begin(|window, cx| window.press("cmd-w", cx));
    desk.finish();
    assert!(desk.cx.update(|cx| desk.0.shell.read(cx).keys().is_none()));
    assert_eq!(names(&folder), [""; 0]);
}

#[gpui_kit::test]
fn the_user_can_stop_the_file_with_a_value(cx: &mut TestAppContext) {
    let folder = tempfile::tempdir().unwrap();
    let mut desk = Browser::new(cx);
    let server = desk.open_keys();
    server.put("big", KeyItems::Text(b"0123456789".repeat(300_000)));
    desk.open_key("big");
    desk.click("save-value");
    desk.start_file(&folder.path().join("value.txt"));
    let label = desk.begin(|window, _| {
        let bar = window.find("exporting");
        bar.label().map(ToString::to_string)
    });
    assert_eq!(label.as_deref(), Some("Saving the value."));
    desk.begin(|window, cx| window.click("stop-export", cx));
    desk.finish();
    assert!(!desk.has("exporting"));
    assert_eq!(names(&folder), [""; 0]);
}

#[gpui_kit::test]
fn the_file_with_an_entry_keeps_its_bytes(cx: &mut TestAppContext) {
    let folder = tempfile::tempdir().unwrap();
    let file = folder.path().join("value.json");
    let mut desk = Browser::new(cx);
    let server = desk.open_keys();
    let entry = StreamEntry {
        id: "1-0".to_owned(),
        fields: vec![
            (b"text".to_vec(), b"x".to_vec()),
            (b"raw".to_vec(), b"\xfb\xff\xfe".to_vec()),
        ],
    };
    server.put("log", KeyItems::Stream(vec![entry]));
    desk.open_key("log");
    desk.select_element(0, 2);
    desk.click("save-value");
    desk.choose_file(&file);
    let value: serde_json::Value = serde_json::from_slice(&fs::read(&file).unwrap()).unwrap();
    let expected = serde_json::json!({"text": "x", "raw": {"base64": "+//+"}});
    assert_eq!(value, expected);
}
