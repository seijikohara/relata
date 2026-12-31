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
        assert_eq!(self.alert("value-problem").as_deref(), Some(reason));
        assert!(self.unfinished_keys().is_some());
        self.click("accept-text");
        assert!(self.has("accept-text"));
        assert_eq!(self.pending(), [""; 0]);
        self.click("cancel-text");
        assert!(self.alert("value-problem").is_none());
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
    assert!(desk.alert("value-problem").is_none());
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
    assert_eq!(desk.alert("value-problem").as_deref(), Some(UNREAD));
    desk.click("accept-text");
    assert_eq!(desk.pending(), [""; 0]);
    desk.click("more-elements");
    assert!(desk.alert("value-problem").is_none());
    desk.click("accept-text");
    assert_eq!(desk.pending(), ["HSET h f120 mine"]);
}

#[gpui_kit::test]
fn the_end_of_a_key_keeps_the_text(cx: &mut TestAppContext) {
    let mut desk = Browser::new(cx);
    let server = desk.open_keys();
    desk.open_key("config:shop");
    desk.click("change-expiry");
    desk.select_value("expiry-choice", 1);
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

/// The positions of the commands in the menu of an element. The commands that are not available
/// do not count.
const EDIT: usize = 1;
const COPY: usize = 2;
const DELETE: usize = 3;

impl Browser<'_> {
    /// Shows three fields, and limits them with a filter. A field that gets the value "kiwi"
    /// disappears.
    fn open_apples(&mut self, server: &KeyServer) {
        server.put(
            "h",
            pairs(&[("a", "apple1"), ("b", "apple2"), ("c", "apple3")]),
        );
        self.open_key("h");
        self.click("filter-elements");
        self.write("apple");
        assert_eq!(self.elements().len(), 3);
    }

    /// Presses and releases a button of the mouse over a cell.
    fn press_cell(&mut self, (row, column): (usize, usize), click_count: usize) {
        // The table writes both positions into one number.
        let cell = ("table-cell", ((row as u64) << 32) | column as u64);
        self.act(|window, cx| {
            let position = window.find(cell).bounds().center();
            let down = gpui_kit::MouseDownEvent {
                position,
                click_count,
                ..Default::default()
            };
            window.dispatch_event(gpui_kit::PlatformInput::MouseDown(down), cx);
            let up = gpui_kit::MouseUpEvent {
                position,
                click_count,
                ..Default::default()
            };
            window.dispatch_event(gpui_kit::PlatformInput::MouseUp(up), cx);
        });
    }

    /// Selects a command in the menu of a cell.
    fn choose(&mut self, (row, column): (usize, usize), command: usize) {
        let cell = ("table-cell", ((row as u64) << 32) | column as u64);
        self.act(|window, cx| window.right_click(cell, cx));
        assert!(self.has("popup-menu"));
        for _ in 0..command {
            self.press("down");
        }
        self.press("enter");
    }

    fn discard(&mut self) {
        if self.has("pending-changes") {
            self.click("discard");
        }
        assert_eq!(self.pending(), [""; 0]);
    }

    fn add_field(&mut self, name: &str, value: &str) {
        self.click("add-element");
        self.write(name);
        self.press("tab");
        self.write(value);
        self.click("perform");
    }

    /// Returns the text of the first cell in the selected row.
    fn selected_element(&mut self) -> Option<String> {
        let tab = self.keys();
        self.cx.update(|cx| {
            let grid = tab.read(cx).grid().read(cx);
            let (row, _) = grid.selected_cell(cx)?;
            Some(grid.rows(cx)[row].values[0].to_string())
        })
    }
}

#[gpui_kit::test]
fn a_command_does_not_concern_the_neighbor_of_a_hidden_element(cx: &mut TestAppContext) {
    let mut desk = Browser::new(cx);
    let server = desk.open_keys();
    desk.open_apples(&server);
    for command in [EDIT, DELETE] {
        // The command takes the text of the editor, and the filter then hides the element.
        desk.start_editor(0, 1, "kiwi");
        desk.choose((0, 1), command);
        assert_eq!(desk.elements(), ["None b|apple2", "None c|apple3"]);
        assert_eq!(desk.selected_element(), None);
        assert!(!desk.keys_have_field());
        // The next keys concern no element either.
        desk.press("cmd-backspace");
        desk.press("enter");
        assert!(!desk.keys_have_field());
        assert_eq!(desk.pending(), ["HSET h a kiwi"]);
        desk.press("cmd-z");
        assert_eq!(desk.pending(), [""; 0]);
    }
    // The right click takes the text of the field.
    desk.start_field(0, 1, "kiwi");
    desk.choose((0, 0), DELETE);
    assert_eq!(desk.pending(), ["HSET h a kiwi"]);
    desk.press("cmd-z");
    // The key "Return" takes it too.
    desk.edit_element(0, 1, "kiwi");
    desk.press("cmd-backspace");
    assert_eq!(desk.pending(), ["HSET h a kiwi"]);
}

#[gpui_kit::test]
fn a_click_that_ends_an_edit_selects_the_element_at_the_pointer(cx: &mut TestAppContext) {
    let mut desk = Browser::new(cx);
    let server = desk.open_keys();
    desk.open_apples(&server);
    let deleted = ["HSET h a kiwi", "HDEL h b"];
    let edited = ["HSET h a kiwi", "HSET h b apple9"];
    for is_field in [true, false] {
        let start = |desk: &mut Browser<'_>| {
            desk.discard();
            if is_field {
                desk.start_field(0, 1, "kiwi");
            } else {
                desk.start_editor(0, 1, "kiwi");
            }
        };
        start(&mut desk);
        desk.press_cell((1, 1), 1);
        assert_eq!(desk.selected_element().as_deref(), Some("b"));
        desk.select_element(0, 1);
        desk.press("cmd-backspace");
        assert_eq!(desk.pending(), deleted);

        start(&mut desk);
        desk.press_cell((1, 1), 1);
        desk.press("enter");
        desk.press("cmd-a");
        desk.write("apple9");
        desk.press("enter");
        assert_eq!(desk.pending(), edited);

        start(&mut desk);
        desk.choose((1, 1), DELETE);
        assert_eq!(desk.pending(), deleted);

        start(&mut desk);
        desk.choose((1, 1), EDIT);
        desk.press("cmd-a");
        desk.write("apple9");
        desk.press("enter");
        assert_eq!(desk.pending(), edited);

        start(&mut desk);
        desk.choose((1, 1), COPY);
        let copied = desk.cx.read_from_clipboard().and_then(|item| item.text());
        assert_eq!(copied.as_deref(), Some("apple2"));
    }
}

#[gpui_kit::test]
fn a_double_click_edits_the_element_of_its_first_click(cx: &mut TestAppContext) {
    let mut desk = Browser::new(cx);
    let server = desk.open_keys();
    desk.open_apples(&server);
    desk.start_field(0, 1, "kiwi");
    // The first click moves the rows, so another element is at the pointer.
    desk.press_cell((1, 1), 1);
    desk.press_cell((1, 1), 2);
    desk.press("cmd-a");
    desk.write("apple9");
    desk.press("enter");
    assert_eq!(desk.pending(), ["HSET h a kiwi", "HSET h b apple9"]);
    // A later double click concerns the element that the user sees.
    desk.press_cell((1, 1), 1);
    desk.press_cell((1, 1), 2);
    desk.press("cmd-a");
    desk.write("apple8");
    desk.press("enter");
    assert_eq!(desk.pending()[2], "HSET h c apple8");
}

#[gpui_kit::test]
fn a_new_name_moves_no_command_to_another_element(cx: &mut TestAppContext) {
    let mut desk = Browser::new(cx);
    let server = desk.open_keys();
    server.put("h", pairs(&[("a", "1")]));
    desk.open_key("h");
    desk.add_field("x", "X");
    desk.add_field("y", "Y");
    // The renamed element moves to the end.
    desk.start_field(1, 0, "z");
    desk.press_cell((2, 1), 1);
    assert_eq!(desk.selected_element().as_deref(), Some("y"));
    desk.press("cmd-backspace");
    assert_eq!(desk.elements(), ["None a|1", "Added z|X"]);
    // The selection does not move to a neighbor of the removed element.
    desk.press("cmd-backspace");
    assert_eq!(desk.pending(), ["HSET h z X"]);
}

#[gpui_kit::test]
fn a_command_concerns_the_element_with_its_new_name(cx: &mut TestAppContext) {
    let mut desk = Browser::new(cx);
    let server = desk.open_keys();
    server.put("h", pairs(&[("a", "1"), ("b", "2")]));
    desk.open_key("h");
    for is_menu in [true, false] {
        if is_menu {
            desk.start_editor(0, 0, "z");
            desk.choose((0, 0), DELETE);
        } else {
            desk.edit_element(0, 0, "z");
            assert_eq!(desk.selected_element().as_deref(), Some("z"));
            desk.press("cmd-backspace");
        }
        assert_eq!(desk.elements(), ["Deleted a|1", "None b|2"]);
        assert_eq!(desk.pending(), ["HDEL h a"]);
        desk.press("cmd-z");
        desk.press("cmd-z");
        assert_eq!(desk.pending(), [""; 0]);
    }
    desk.start_editor(0, 0, "z");
    desk.choose((0, 0), EDIT);
    desk.press("cmd-a");
    desk.write("y");
    desk.press("enter");
    assert_eq!(desk.elements(), ["Deleted a|1", "None b|2", "Added y|1"]);
}

#[gpui_kit::test]
fn a_command_for_several_elements_keeps_its_direction(cx: &mut TestAppContext) {
    let mut desk = Browser::new(cx);
    let server = desk.open_keys();
    desk.open_apples(&server);
    desk.select_element(1, 1);
    desk.press("cmd-backspace");
    desk.press("shift-up");
    desk.click("edit-value");
    desk.press("cmd-a");
    desk.write("kiwi");
    // The first element disappears, and the command does not keep the other one. The menu of a
    // removed element has no command for its value.
    desk.choose((1, 1), DELETE - EDIT);
    assert_eq!(desk.elements(), ["Deleted b|apple2", "None c|apple3"]);
    assert_eq!(desk.pending(), ["HSET h a kiwi", "HDEL h b"]);
}

#[gpui_kit::test]
fn a_new_value_in_a_list_keeps_the_selection(cx: &mut TestAppContext) {
    let mut desk = Browser::new(cx);
    let server = desk.open_keys();
    server.put("q", list(&["job1", "job2"]));
    desk.open_key("q");
    for text in ["mine", "mine"] {
        desk.click("add-element");
        desk.write(text);
        desk.click("perform");
    }
    desk.edit_element(1, 1, "job2-edited");
    desk.press("cmd-backspace");
    assert_eq!(desk.elements()[1], "Deleted 1|job2");
    desk.press("cmd-z");
    assert_eq!(desk.selected_element().as_deref(), Some("1"));
    // An equal element is not the removed one.
    desk.edit_element(2, 1, "first");
    desk.edit_element(2, 1, "mine");
    desk.press("cmd-backspace");
    desk.press("cmd-backspace");
    assert_eq!(desk.elements().len(), 3);
    assert_eq!(desk.elements()[2], "Added Last|mine");
}

#[gpui_kit::test]
fn the_end_of_the_last_element_ends_the_selection(cx: &mut TestAppContext) {
    let mut desk = Browser::new(cx);
    let server = desk.open_keys();
    server.put("h", pairs(&[("a", "1"), ("b", "2")]));
    desk.open_key("h");
    desk.select_element(1, 1);
    server.put("h", pairs(&[("a", "1")]));
    desk.press("cmd-r");
    desk.press("cmd-backspace");
    assert_eq!(desk.pending(), [""; 0]);
    // A new element keeps the selection when the server gets it.
    desk.add_field("z", "Z");
    desk.apply();
    assert_eq!(desk.elements(), ["None a|1", "None z|Z"]);
    assert_eq!(desk.selected_element().as_deref(), Some("z"));
}

#[gpui_kit::test]
fn the_selection_moves_to_the_added_element(cx: &mut TestAppContext) {
    let mut desk = Browser::new(cx);
    let server = desk.open_keys();
    server.put("h", pairs(&[("a", "1"), ("b", "2")]));
    desk.open_key("h");
    desk.add_field("z", "Z");
    desk.select_element(0, 1);
    desk.press("cmd-backspace");
    // The name of the removed element is free.
    desk.add_field("a", "3");
    assert_eq!(desk.elements(), ["Updated a|3", "None b|2", "Added z|Z"]);
    assert_eq!(desk.selected_element().as_deref(), Some("a"));
}
