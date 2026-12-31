//! The values of the types.

use yorozu_core::Data;

use super::*;

#[gpui_kit::test]
fn a_long_value_has_more_parts(cx: &mut TestAppContext) {
    let mut desk = Browser::new(cx);
    desk.open_keys();
    desk.open_key("queue:emails");
    assert_eq!(desk.elements().len(), 100);
    let footer = desk.label("value-footer").unwrap();
    assert_eq!(footer, "100 elements of 240 read");
    desk.click("more-elements");
    desk.click("more-elements");
    assert_eq!(desk.elements().len(), 240);
    assert!(!desk.has("more-elements"));
}

#[gpui_kit::test]
fn the_keyboard_opens_the_menu_at_the_element(cx: &mut TestAppContext) {
    let mut desk = Browser::new(cx);
    desk.open_keys();
    desk.open_key("events");
    desk.select_element(2, 1);
    desk.open_menu_at(2, 1);
}

#[gpui_kit::test]
fn the_filter_concerns_the_elements_that_the_app_read(cx: &mut TestAppContext) {
    let mut desk = Browser::new(cx);
    desk.open_keys();
    desk.open_key("events");
    let all = desk.elements();
    desk.click("filter-elements");
    desk.write("zzzz");
    assert!(desk.elements().is_empty());
    assert_eq!(
        desk.label("filter-note").unwrap(),
        "Only the 100 entries that Yorozu read"
    );
    desk.press("cmd-a");
    desk.press("backspace");
    assert_eq!(desk.elements(), all);
}

#[gpui_kit::test]
fn a_text_can_contain_every_byte(cx: &mut TestAppContext) {
    let mut desk = Browser::new(cx);
    let server = desk.open_keys();
    desk.open_key("page:home");
    desk.click("edit-value");
    desk.press("cmd-a");
    desk.write(r"a\x");
    desk.click("accept-text");
    // The text is not complete, so the editor stays.
    assert!(desk.has("accept-text"));
    desk.write("ff");
    desk.click("accept-text");
    assert!(!desk.has("accept-text"));
    desk.apply();
    assert_eq!(
        server.items("page:home"),
        Some(KeyItems::Text(b"a\xff".into()))
    );
    // A value without a text has only the hexadecimal form.
    assert!(desk.has("hex"));
}

#[gpui_kit::test]
fn a_document_changes_as_a_text(cx: &mut TestAppContext) {
    let mut desk = Browser::new(cx);
    let server = desk.open_keys();
    server.put("cart:new", KeyItems::Json(Data::parse("{a: 1}").unwrap()));
    desk.open_key("cart:new");
    desk.click("edit-value");
    desk.press("cmd-a");
    desk.write(r#"{"a": 2.50}"#);
    desk.press("cmd-enter");
    assert_eq!(desk.pending(), [r#"JSON.SET cart:new $ "{\"a\": 2.50}""#]);
    desk.apply();
    let after = Data::parse("{a: 2.50}").unwrap();
    assert_eq!(server.items("cart:new"), Some(KeyItems::Json(after)));
}

#[gpui_kit::test]
fn every_collection_gets_and_loses_elements(cx: &mut TestAppContext) {
    let mut desk = Browser::new(cx);
    let server = desk.open_keys();
    server.put("n:set", KeyItems::Set(vec![b"a".into(), b"b".into()]));
    server.put("n:list", KeyItems::List(vec![b"a".into(), b"b".into()]));
    let scores = vec![
        (b"a".to_vec(), "1".to_owned()),
        (b"b".to_vec(), "2".to_owned()),
    ];
    server.put("n:score", KeyItems::SortedSet(scores));
    for (key, second) in [("n:set", None), ("n:list", None), ("n:score", Some("3"))] {
        desk.open_key(key);
        desk.click("add-element");
        desk.write("c");
        if let Some(second) = second {
            desk.press("tab");
            desk.write(second);
        }
        desk.click("perform");
        desk.select_element(0, 0);
        desk.press("cmd-backspace");
        assert!(desk.pending().len() >= 2, "{key}");
        desk.apply();
        assert!(desk.pending().is_empty(), "{key}");
    }
    let bytes = |items: &[&str]| items.iter().map(|item| item.as_bytes().to_vec()).collect();
    assert_eq!(
        server.items("n:set"),
        Some(KeyItems::Set(bytes(&["b", "c"])))
    );
    assert_eq!(
        server.items("n:list"),
        Some(KeyItems::List(bytes(&["b", "c"])))
    );
    let scores = vec![
        (b"b".to_vec(), "2".to_owned()),
        (b"c".to_vec(), "3".to_owned()),
    ];
    assert_eq!(server.items("n:score"), Some(KeyItems::SortedSet(scores)));
}

#[gpui_kit::test]
fn a_stream_gets_and_loses_entries(cx: &mut TestAppContext) {
    let mut desk = Browser::new(cx);
    let server = desk.open_keys();
    let count = |server: &KeyServer| match server.items("events") {
        Some(KeyItems::Stream(entries)) => entries.len(),
        other => panic!("{other:?}"),
    };
    desk.open_key("events");
    desk.select_element(0, 0);
    desk.press("cmd-backspace");
    desk.apply();
    assert_eq!(count(&server), 239);
    desk.click("add-element");
    desk.write("type");
    desk.press("tab");
    desk.write("test");
    desk.click("perform");
    assert_eq!(desk.pending(), ["XADD events * type test"]);
    desk.apply();
    assert_eq!(count(&server), 240);
}

#[gpui_kit::test]
fn a_text_in_a_cell_is_unfinished_work(cx: &mut TestAppContext) {
    let mut desk = Browser::new(cx);
    desk.open_keys();
    desk.open_key("config:shop");
    desk.select_element(0, 1);
    desk.press("enter");
    // A field without a new text loses nothing.
    assert_eq!(desk.unfinished_keys(), None);
    desk.press("cmd-a");
    desk.write("half");
    assert!(desk.unfinished_keys().is_some());
    desk.press("cmd-w");
    // The app asks before the text disappears.
    assert!(desk.cx.update(|cx| desk.0.shell.read(cx).keys().is_some()));
    desk.click("cancel");
    desk.select_element(0, 1);
    desk.press("escape");
}
