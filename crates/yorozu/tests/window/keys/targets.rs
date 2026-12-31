//! The element that an editor changes while the rows move.

use super::*;

const CHANGED: &str = "The element changed, or it does not exist any more. Copy your text, and \
                       cancel the edit.";
const UNREAD: &str = "Yorozu did not read the element again. Read more, or cancel the edit.";

fn list(items: &[&str]) -> KeyItems {
    KeyItems::List(items.iter().map(|item| item.as_bytes().to_vec()).collect())
}

fn pairs(items: &[(&str, &str)]) -> KeyItems {
    let items = items.iter();
    KeyItems::Hash(
        items
            .map(|(name, value)| (name.as_bytes().to_vec(), value.as_bytes().to_vec()))
            .collect(),
    )
}

impl Browser<'_> {
    /// Opens the field of a cell, and replaces its text without a confirmation.
    fn start_field(&mut self, row: usize, column: usize, text: &str) {
        self.select_element(row, column);
        self.press("enter");
        self.press("cmd-a");
        self.write(text);
    }

    /// Opens the editor below the elements, and replaces its text without a confirmation.
    fn start_editor(&mut self, row: usize, column: usize, text: &str) {
        self.select_element(row, column);
        self.click("edit-value");
        self.press("cmd-a");
        self.write(text);
    }

    fn keys_have_field(&mut self) -> bool {
        let tab = self.keys();
        self.cx
            .update(|cx| tab.read(cx).grid().read(cx).field_text(cx).is_some())
    }

    /// Checks that the text stays in the editor below the elements, and that no attempt adds
    /// a change.
    fn assert_lost(&mut self, reason: &str) {
        assert_eq!(self.label("value-problem").as_deref(), Some(reason));
        assert!(self.unfinished_keys().is_some());
        self.click("accept-text");
        assert!(self.has("accept-text"));
        assert_eq!(self.pending(), [""; 0]);
        self.click("cancel-text");
        assert!(!self.has("value-problem"));
        assert_eq!(self.unfinished_keys(), None);
    }
}

#[gpui_kit::test]
fn an_editor_follows_its_element_after_a_refresh(cx: &mut TestAppContext) {
    let mut desk = Browser::new(cx);
    let server = desk.open_keys();
    let (first, second) = (("a", "1"), ("b", "2"));
    server.put("h", pairs(&[first, second]));
    desk.open_key("h");
    desk.start_field(0, 1, "new-a");
    // The server changes the order when it stores a hash in another form.
    server.put("h", pairs(&[second, first]));
    desk.press("cmd-r");
    desk.press("enter");
    assert_eq!(desk.pending(), ["HSET h a new-a"]);
    assert_eq!(desk.elements(), ["None b|2", "Updated a|new-a"]);
    desk.press("cmd-z");

    desk.start_editor(1, 1, "newer-a");
    server.put("h", pairs(&[first, second]));
    desk.press("cmd-r");
    desk.click("accept-text");
    assert_eq!(desk.pending(), ["HSET h a newer-a"]);
    desk.apply();
    assert_eq!(server.items("h"), Some(pairs(&[("a", "newer-a"), second])));
}

#[gpui_kit::test]
fn an_element_of_a_list_that_moved_gets_no_change(cx: &mut TestAppContext) {
    let mut desk = Browser::new(cx);
    let server = desk.open_keys();
    for is_field in [true, false] {
        server.put("q", list(&["job1", "job2"]));
        desk.open_key("q");
        desk.press("cmd-r");
        if is_field {
            desk.start_field(0, 1, "job1-edited");
        } else {
            desk.start_editor(0, 1, "job1-edited");
        }
        let after = list(&["job0", "job1", "job2"]);
        server.put("q", after.clone());
        desk.press("cmd-r");
        desk.assert_lost(CHANGED);
        assert_eq!(server.items("q"), Some(after));
    }
}

#[gpui_kit::test]
fn an_equal_element_at_another_position_is_not_the_same(cx: &mut TestAppContext) {
    let mut desk = Browser::new(cx);
    let server = desk.open_keys();
    server.put("q", list(&["a", "b", "a"]));
    desk.open_key("q");
    desk.start_field(2, 1, "c");
    server.put("q", list(&["b", "a"]));
    desk.press("cmd-r");
    desk.assert_lost(CHANGED);
}

#[gpui_kit::test]
fn a_value_of_another_user_stays(cx: &mut TestAppContext) {
    let mut desk = Browser::new(cx);
    let server = desk.open_keys();
    server.put("h", pairs(&[("a", "1")]));
    desk.open_key("h");
    desk.start_field(0, 1, "mine");
    server.put("h", pairs(&[("a", "theirs")]));
    desk.press("cmd-r");
    desk.assert_lost(CHANGED);
    assert_eq!(desk.elements(), ["None a|theirs"]);
    // The next edit starts with the present value.
    desk.edit_element(0, 1, "mine");
    desk.apply();
    assert_eq!(server.items("h"), Some(pairs(&[("a", "mine")])));
}

#[gpui_kit::test]
fn a_text_of_another_user_stays(cx: &mut TestAppContext) {
    let mut desk = Browser::new(cx);
    let server = desk.open_keys();
    desk.open_key("page:home");
    desk.click("edit-value");
    desk.press("cmd-a");
    desk.write("mine");
    server.put("page:home", KeyItems::Text(b"theirs".into()));
    desk.press("cmd-r");
    let reason = CHANGED.replace("The element", "The value");
    desk.assert_lost(&reason);
}

#[gpui_kit::test]
fn an_unchanged_field_closes_with_its_element(cx: &mut TestAppContext) {
    let mut desk = Browser::new(cx);
    let server = desk.open_keys();
    server.put("q", list(&["job1"]));
    desk.open_key("q");
    desk.select_element(0, 1);
    desk.press("enter");
    server.put("q", list(&["job0"]));
    desk.press("cmd-r");
    assert!(!desk.has("value-problem"));
    assert!(!desk.has("accept-text"));
    assert_eq!(desk.unfinished_keys(), None);
}

#[gpui_kit::test]
fn an_editor_follows_its_element_when_more_elements_arrive(cx: &mut TestAppContext) {
    let mut desk = Browser::new(cx);
    desk.open_keys();
    desk.open_key("queue:emails");
    desk.click("add-element");
    desk.write("mine");
    desk.click("perform");
    // The new element is below the elements that the app read.
    assert_eq!(desk.elements()[100], "Added Last|mine");
    desk.start_field(100, 1, "mine-2");
    desk.click("more-elements");
    desk.press("enter");
    assert_eq!(desk.pending(), ["RPUSH queue:emails mine-2"]);
}

#[gpui_kit::test]
fn an_element_of_a_later_part_waits_for_its_part(cx: &mut TestAppContext) {
    let mut desk = Browser::new(cx);
    let server = desk.open_keys();
    let names: Vec<String> = (0..150).map(|number| format!("f{number}")).collect();
    let items: Vec<(&str, &str)> = names.iter().map(|name| (name.as_str(), "1")).collect();
    server.put("h", pairs(&items));
    desk.open_key("h");
    desk.click("more-elements");
    desk.start_field(120, 1, "mine");
    // The refresh reads only the first part.
    desk.press("cmd-r");
    assert_eq!(desk.label("value-problem").as_deref(), Some(UNREAD));
    desk.click("accept-text");
    assert_eq!(desk.pending(), [""; 0]);
    desk.click("more-elements");
    assert!(!desk.has("value-problem"));
    desk.click("accept-text");
    assert_eq!(desk.pending(), ["HSET h f120 mine"]);
}

#[gpui_kit::test]
fn the_end_of_a_key_keeps_the_text(cx: &mut TestAppContext) {
    let mut desk = Browser::new(cx);
    let server = desk.open_keys();
    desk.open_key("config:shop");
    desk.click("change-expiry");
    desk.select_tab("expiry-choice", 1);
    desk.write("5 s");
    desk.click("perform");
    desk.apply();
    desk.start_field(0, 1, "USD");
    server.delete("config:shop");
    desk.wait(6);
    desk.assert_lost(CHANGED);
    assert!(desk.has("read-list"));
}

#[gpui_kit::test]
fn another_type_keeps_the_text(cx: &mut TestAppContext) {
    let mut desk = Browser::new(cx);
    let server = desk.open_keys();
    server.put("k", pairs(&[("a", "1")]));
    desk.open_key("k");
    for items in [KeyItems::Text(b"1".into()), KeyItems::Unknown] {
        desk.start_field(0, 1, "mine");
        server.put("k", items);
        desk.press("cmd-r");
        desk.assert_lost(CHANGED);
        server.put("k", pairs(&[("a", "1")]));
        desk.press("cmd-r");
    }
}

#[gpui_kit::test]
fn the_read_after_the_changes_keeps_the_target(cx: &mut TestAppContext) {
    let mut desk = Browser::new(cx);
    let server = desk.open_keys();
    server.put("q", list(&["job1", "job2"]));
    desk.open_key("q");
    desk.edit_element(1, 1, "job2-edited");
    desk.press("cmd-s");
    desk.begin(|window, cx| window.click("apply-changes", cx));
    // The user starts the next edit before the answer of the automatic read.
    while !desk.pending().is_empty() {
        assert!(desk.cx.executor().tick());
    }
    let tab = desk.keys();
    desk.begin(|window, cx| {
        let grid = tab.read(cx).grid().clone();
        grid.update(cx, |grid, cx| grid.select(0, 1, cx));
        gpui_kit::Focusable::focus_handle(&grid, cx).focus(window, cx);
    });
    desk.begin(|window, cx| window.press("enter", cx));
    assert!(desk.keys_have_field());
    server.put("q", list(&["job0", "job1", "job2-edited"]));
    desk.finish();
    desk.press("cmd-a");
    desk.write("job1-edited");
    // The field was still unchanged when the answer arrived, so it closed.
    assert_eq!(desk.unfinished_keys(), None);
    desk.press("enter");
    assert_eq!(desk.pending(), [""; 0]);
}

#[gpui_kit::test]
fn the_next_field_belongs_to_the_same_element(cx: &mut TestAppContext) {
    let mut desk = Browser::new(cx);
    let server = desk.open_keys();
    server.put("h", pairs(&[("a", "1")]));
    desk.open_key("h");
    for (name, value) in [("x", "X"), ("y", "Y")] {
        desk.click("add-element");
        desk.write(name);
        desk.press("tab");
        desk.write(value);
        desk.click("perform");
    }
    // The new name moves the element to the end.
    desk.start_field(1, 0, "z");
    desk.press("tab");
    desk.press("cmd-a");
    desk.write("Z");
    desk.press("enter");
    assert_eq!(desk.elements(), ["None a|1", "Added y|Y", "Added z|Z"]);
}

#[gpui_kit::test]
fn a_new_order_keeps_the_target(cx: &mut TestAppContext) {
    let mut desk = Browser::new(cx);
    let server = desk.open_keys();
    let scores = |items: &[(&str, &str)]| {
        let items = items.iter();
        KeyItems::SortedSet(
            items
                .map(|(name, score)| (name.as_bytes().to_vec(), (*score).to_owned()))
                .collect(),
        )
    };
    server.put("z", scores(&[("a", "1"), ("b", "2"), ("c", "3")]));
    desk.open_key("z");
    desk.start_field(0, 1, "7");
    server.put("z", scores(&[("a", "1"), ("b", "0"), ("c", "0.5")]));
    desk.press("cmd-r");
    assert_eq!(desk.elements()[2], "None a|1");
    // The previous column has the name of the same element.
    desk.press("shift-tab");
    desk.press("cmd-a");
    desk.write("d");
    desk.press("enter");
    let elements = ["None b|0", "None c|0.5", "Deleted a|1", "Added d|7"];
    assert_eq!(desk.elements(), elements);
}

#[gpui_kit::test]
fn the_filter_does_not_change_the_target(cx: &mut TestAppContext) {
    let mut desk = Browser::new(cx);
    let server = desk.open_keys();
    server.put("h", pairs(&[("aa", "1"), ("ab", "2"), ("b", "3")]));
    desk.open_key("h");
    desk.click("filter-elements");
    desk.write("b");
    assert_eq!(desk.elements(), ["None ab|2", "None b|3"]);
    // The filter hides an element with the name.
    desk.edit_element(0, 0, "aa");
    assert_eq!(desk.pending(), [""; 0]);
    desk.press("escape");
    // A wrong text stays in its field, and the field keeps its row.
    desk.start_field(0, 1, r"\q");
    desk.click("filter-elements");
    desk.press("cmd-a");
    desk.write("3");
    desk.press("cmd-r");
    assert_eq!(desk.elements(), ["None ab|2", "None b|3"]);
    desk.click("filter-elements");
    desk.press("cmd-a");
    desk.press("backspace");
    assert_eq!(desk.pending(), [""; 0]);
}

#[gpui_kit::test]
fn the_selection_stays_at_its_element(cx: &mut TestAppContext) {
    let mut desk = Browser::new(cx);
    let server = desk.open_keys();
    let (first, second) = (("a", "1"), ("b", "2"));
    server.put("h", pairs(&[first, second]));
    desk.open_key("h");
    desk.select_element(0, 1);
    server.put("h", pairs(&[second, first]));
    desk.press("cmd-r");
    desk.press("cmd-backspace");
    assert_eq!(desk.pending(), ["HDEL h a"]);
    desk.press("cmd-z");

    // Another element at the position of a list is not the selected one.
    server.put("q", list(&["job1", "job2"]));
    desk.open_key("q");
    desk.select_element(0, 1);
    server.put("q", list(&["job0", "job1", "job2"]));
    desk.press("cmd-r");
    desk.press("cmd-backspace");
    assert_eq!(desk.pending(), [""; 0]);
}
