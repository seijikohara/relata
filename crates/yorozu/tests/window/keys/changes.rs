//! The changes of keys from the first edit to the answer of the server.

use super::*;

fn text(server: &KeyServer, name: &str) -> String {
    match server.items(name) {
        Some(KeyItems::Text(bytes)) => String::from_utf8(bytes).unwrap(),
        other => panic!("{name} is {other:?}"),
    }
}

#[gpui_kit::test]
fn a_conflict_keeps_the_changes(cx: &mut TestAppContext) {
    let mut desk = Browser::new(cx);
    let server = desk.open_keys();
    desk.open_key("page:home");
    desk.edit_text("mine");
    server.put("page:home", KeyItems::Text(b"theirs".into()));
    desk.apply();
    // The sheet stays open, and shows the present value.
    assert!(desk.has("close-changes"));
    assert_eq!(text(&server, "page:home"), "theirs");
    desk.click("close-changes");
    assert_eq!(desk.pending().len(), 1);
    assert!(desk.unfinished_keys().is_some());
}

#[gpui_kit::test]
fn incomplete_changes_never_go_to_the_server_again(cx: &mut TestAppContext) {
    let mut desk = Browser::new(cx);
    let server = desk.open_keys();
    desk.open_key("config:shop");
    let before = desk.elements();
    desk.edit_element(0, 1, "USD");
    desk.edit_element(1, 1, "75");
    server.fail_next(
        Request::Apply,
        Error::Incomplete("The server stopped during EXEC.".to_owned()),
    );
    desk.apply();
    assert!(!desk.has("apply-changes"));
    desk.click("close-changes");
    // The tab shows the content of the server.
    assert_eq!(desk.unfinished_keys(), None);
    assert_eq!(desk.elements(), before);
    desk.press("cmd-z");
    desk.press("shift-cmd-z");
    assert!(desk.pending().is_empty());
}

#[gpui_kit::test]
fn a_refused_change_stays(cx: &mut TestAppContext) {
    let mut desk = Browser::new(cx);
    let server = desk.open_keys();
    desk.open_key("page:home");
    desk.edit_text("mine");
    let refusal = "The server is a replica.";
    server.fail_next(Request::Apply, Error::NotPossible(refusal.to_owned()));
    desk.apply();
    assert_eq!(desk.pending().len(), 1);
    desk.click("apply-changes");
    assert_eq!(text(&server, "page:home"), "mine");
    assert!(desk.pending().is_empty());
}

#[gpui_kit::test]
fn a_protected_connection_asks_before_the_changes(cx: &mut TestAppContext) {
    let mut desk = Browser::new(cx);
    desk.protect(SESSIONS);
    let server = desk.open_keys();
    desk.open_key("page:home");
    let before = text(&server, "page:home");
    desk.edit_text("mine");
    desk.press("cmd-s");
    assert!(!desk.has("apply-changes"));
    desk.click("allow-changes");
    desk.write("Sessions");
    desk.press("enter");
    assert_eq!(text(&server, "page:home"), before);
    desk.click("apply-changes");
    assert_eq!(text(&server, "page:home"), "mine");
}

#[gpui_kit::test]
fn a_tab_with_changes_asks_before_it_closes(cx: &mut TestAppContext) {
    let mut desk = Browser::new(cx);
    desk.open_keys();
    desk.open_key("page:home");
    desk.edit_text("mine");
    let is_open =
        |desk: &mut Browser<'_>| desk.cx.update(|cx| desk.0.shell.read(cx).keys().is_some());
    desk.press("cmd-w");
    desk.press("escape");
    assert!(is_open(&mut desk));
    assert_eq!(desk.pending().len(), 1);
    desk.press("cmd-w");
    desk.click("perform");
    assert!(!is_open(&mut desk));
}

#[gpui_kit::test]
fn an_unfinished_text_counts_as_work(cx: &mut TestAppContext) {
    let mut desk = Browser::new(cx);
    desk.open_keys();
    desk.open_key("page:home");
    desk.click("edit-value");
    assert_eq!(desk.unfinished_keys(), None);
    desk.press("cmd-a");
    desk.write("half");
    assert!(desk.unfinished_keys().is_some());
    desk.click("cancel-text");
    assert_eq!(desk.unfinished_keys(), None);
}

#[gpui_kit::test]
fn a_new_key_reaches_the_server(cx: &mut TestAppContext) {
    let mut desk = Browser::new(cx);
    desk.open_keys();
    desk.open_key("page:home");
    desk.click("new-key");
    // The name is not free.
    desk.write("page:home");
    desk.press("enter");
    assert!(desk.has("perform"));
    desk.press("cmd-a");
    desk.write(r"new:\xff");
    desk.press("tab");
    desk.press("tab");
    desk.write("hello");
    desk.click("perform");
    assert!(!desk.has("perform"));
    assert_eq!(desk.pending(), [r#"SET "new:\xff" hello"#]);
    assert_eq!(desk.label("key-name").as_deref(), Some(r"new:\xff"));
    desk.apply();
    assert!(desk.pending().is_empty());
    assert!(!desk.has("read-list"));
    assert_eq!(desk.label("key-name").as_deref(), Some(r"new:\xff"));
}

#[gpui_kit::test]
fn a_key_gets_another_name_and_another_time(cx: &mut TestAppContext) {
    let mut desk = Browser::new(cx);
    let server = desk.open_keys();
    desk.open_key("config:shop");
    let before = hash(&server, "config:shop");
    desk.click("rename-key");
    desk.press("cmd-a");
    desk.write("config:store");
    desk.click("perform");
    assert_eq!(desk.pending(), ["RENAMENX config:shop config:store"]);
    desk.click("change-expiry");
    desk.select_value("expiry-choice", 1);
    desk.write("2 h");
    desk.click("perform");
    assert_eq!(desk.pending().len(), 2);
    desk.apply();
    assert!(server.items("config:shop").is_none());
    assert_eq!(hash(&server, "config:store"), before);
    assert_eq!(desk.label("key-name").as_deref(), Some("config:store"));
    let facts = desk.label("key-facts").unwrap();
    assert!(
        facts.contains("1 h 59 min") || facts.contains("2 h"),
        "{facts}"
    );
}

#[gpui_kit::test]
fn a_list_can_get_other_elements(cx: &mut TestAppContext) {
    let mut desk = Browser::new(cx);
    let server = desk.open_keys();
    let list = |items: &[&str]| {
        KeyItems::List(items.iter().map(|item| item.as_bytes().to_vec()).collect())
    };
    server.put("q", list(&["a", "b"]));
    desk.open_key("q");
    desk.select_element(0, 1);
    desk.press("shift-down");
    desk.press("cmd-backspace");
    for item in ["x", "y"] {
        desk.click("add-element");
        desk.write(item);
        desk.select_value("element-position", 1);
        desk.click("perform");
    }
    assert_eq!(
        desk.elements(),
        [
            "Added First|y",
            "Added First|x",
            "Deleted 0|a",
            "Deleted 1|b"
        ]
    );
    desk.apply();
    assert_eq!(server.items("q"), Some(list(&["y", "x"])));
    assert_eq!(desk.unfinished_keys(), None);
}

#[gpui_kit::test]
fn only_a_value_from_the_server_keeps_its_expiry(cx: &mut TestAppContext) {
    let mut desk = Browser::new(cx);
    let server = desk.open_keys();
    server.put("h", KeyItems::Hash(vec![("a".into(), "1".into())]));
    desk.open_key("h");
    // The note names the command that keeps the expiry of a field.
    let note = ("plan-note", 0_usize);
    desk.edit_element(0, 1, "2");
    desk.press("cmd-s");
    assert!(desk.label(note).unwrap().contains("HPEXPIREAT"));
    desk.click("close-changes");

    // The user adds another value with the name of the removed field.
    desk.select_element(0, 0);
    desk.press("cmd-backspace");
    desk.click("add-element");
    desk.write("a");
    desk.press("tab");
    desk.write("3");
    desk.click("perform");
    assert_eq!(desk.pending(), ["HSET h a 3"]);
    desk.press("cmd-s");
    assert!(desk.has("apply-changes"));
    assert_eq!(desk.label(note), None);
}

#[gpui_kit::test]
fn an_unclear_end_changes_the_explanation(cx: &mut TestAppContext) {
    let mut desk = Browser::new(cx);
    let server = desk.open_keys();
    let absent = "1 change in database 0. The database does not have them yet.";
    let unclear = "1 change in database 0. The database possibly has them already.";
    let fail = || {
        let lost = Error::ConnectionLost("The server closed the connection.".to_owned());
        server.fail_next(Request::Apply, lost);
    };
    desk.open_key("page:home");
    desk.edit_text("first");
    assert_eq!(desk.unfinished_keys().as_deref(), Some(absent));
    fail();
    desk.apply();
    desk.click("close-changes");
    assert_eq!(desk.unfinished_keys().as_deref(), Some(unclear));
    // The user can still withdraw the change.
    desk.press("cmd-z");
    assert_eq!(desk.unfinished_keys(), None);
    desk.press("shift-cmd-z");
    assert_eq!(desk.unfinished_keys().as_deref(), Some(unclear));

    // A complete answer ends the doubt.
    desk.apply();
    assert_eq!(text(&server, "page:home"), "first");
    desk.edit_text("second");
    assert_eq!(desk.unfinished_keys().as_deref(), Some(absent));

    // The next changes are new after the user discards all.
    fail();
    desk.apply();
    desk.click("close-changes");
    assert_eq!(desk.unfinished_keys().as_deref(), Some(unclear));
    desk.click("discard");
    desk.edit_text("third");
    assert_eq!(desk.unfinished_keys().as_deref(), Some(absent));
}

#[gpui_kit::test]
fn held_keys_delete_a_key_once(cx: &mut TestAppContext) {
    let mut desk = Browser::new(cx);
    let server = desk.open_keys();
    desk.open_key("page:home");
    // A second operation would keep the key.
    desk.hold("cmd-backspace");
    assert_eq!(desk.pending().len(), 1);
    assert!(server.items("page:home").is_some());

    // The button for the changes has the first focus.
    desk.press("cmd-s");
    desk.hold("enter");
    assert!(!desk.has_dialog());
    assert_eq!(server.items("page:home"), None);
    assert!(desk.pending().is_empty());
}
