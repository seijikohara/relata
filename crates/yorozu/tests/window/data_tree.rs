//! The tree with the parts of a value.

use gpui_kit::{Focusable as _, Role};
use yorozu::ui::data_tree::{DataTree, DataTreeEvent, path};
use yorozu_core::{Data, Node};

use super::{stage::Stage, *};

const ORDER: &str = r#"{
    _id: ObjectId("6774a1c0e5b2f3a4d5c6b7a8"),
    customer: { name: "Mina Sato", address: [{ city: "Osaka" }] },
    total: 24.50,
    note: null,
}"#;

/// Returns the identifier of a row.
fn row(position: usize) -> (&'static str, usize) {
    ("part", position)
}

fn order() -> Data {
    Data::parse(ORDER).unwrap()
}

impl<'a> Stage<'a, DataTree> {
    fn with_value(cx: &'a mut TestAppContext, value: Data) -> Self {
        let mut stage = Self::new(cx, |_, cx| DataTree::new("Document", value, cx));
        stage.update(|tree, window, cx| tree.focus_handle(cx).focus(window, cx));
        stage
    }

    /// Returns the labels of the rows that the window draws.
    fn labels(&mut self) -> Vec<String> {
        self.act(|window, _| {
            let rows = (0..).map_while(|position| window.try_find(row(position)));
            rows.map(|row| row.label().unwrap().to_owned()).collect()
        })
    }

    /// Returns the path of the selected part.
    fn selected(&mut self) -> Option<String> {
        self.update(|tree, _, _| tree.selected().map(|(path, _)| path::text(path)))
    }
}

#[gpui_kit::test]
fn the_first_level_is_open(cx: &mut TestAppContext) {
    let mut stage = Stage::with_value(cx, order());
    assert_eq!(
        stage.labels(),
        [
            "Document, Object, 4 fields",
            "_id, ObjectId, ObjectId(\"6774a1c0e5b2f3a4d5c6b7a8\")",
            "customer, Object, {\"name\": \"Mina Sato\", \"address\": [{\"city\": \"Osaka\"}]}",
            "total, Number, 24.50",
            "note, Null, null",
        ]
    );
    stage.act(|window, _| {
        let group = window.find(row(2));
        assert_eq!(group.role(), Some(Role::TreeItem));
        assert_eq!(group.expanded(), Some(false));
        // macOS does not tell VoiceOver about the attribute, so the description has the state.
        assert_eq!(group.description(), Some("Collapsed"));
        assert_eq!(window.find(row(0)).description(), Some("Expanded"));
        let simple = window.find(row(3));
        assert_eq!((simple.expanded(), simple.description()), (None, None));
    });
}

#[gpui_kit::test]
fn the_arrow_keys_move_in_the_tree(cx: &mut TestAppContext) {
    let mut stage = Stage::with_value(cx, order());
    assert_eq!(stage.selected(), None);
    stage.press("down");
    assert_eq!(stage.selected().as_deref(), Some(""));
    stage.press("down down right right down right right right right");
    assert_eq!(
        stage.selected().as_deref(),
        Some("customer.address[0].city")
    );
    // A value without parts has nothing to open.
    stage.press("right");
    stage.press("left");
    assert_eq!(stage.selected().as_deref(), Some("customer.address[0]"));
    let count = stage.labels().len();
    stage.press("left");
    assert_eq!(stage.labels().len(), count - 1);
    stage.press("left left left");
    assert_eq!(stage.selected().as_deref(), Some("customer"));
    stage.press("left");
    assert_eq!(stage.labels().len(), 5);
    stage.press("up up up");
    assert_eq!(stage.selected().as_deref(), Some(""));
    stage.press("enter");
    assert_eq!(stage.labels(), [format!("Document, Object, {}", preview())]);
}

fn preview() -> String {
    order().to_text()
}

#[gpui_kit::test]
fn a_click_selects_and_opens_a_part(cx: &mut TestAppContext) {
    let mut stage = Stage::with_value(cx, order());
    let events = std::rc::Rc::new(std::cell::Cell::new(0));
    let (part, count) = (stage.part.clone(), events.clone());
    let subscription = stage.act(|_, cx| {
        cx.subscribe(&part, move |_, _: &DataTreeEvent, _| {
            count.set(count.get() + 1);
        })
    });
    stage.act(|window, cx| window.click(row(2), cx));
    assert_eq!(stage.selected().as_deref(), Some("customer"));
    assert_eq!(stage.labels().len(), 7);
    assert_eq!(events.get(), 1);
    stage.act(|window, cx| window.click(row(2), cx));
    assert_eq!(stage.labels().len(), 5);
    // The selection is the same.
    assert_eq!(events.get(), 1);
    drop(subscription);
}

#[gpui_kit::test]
fn another_value_keeps_the_open_parts_and_the_selection(cx: &mut TestAppContext) {
    let mut stage = Stage::with_value(cx, order());
    stage.press("down down down right down");
    assert_eq!(stage.selected().as_deref(), Some("customer.name"));
    let other = r#"{ customer: { tags: [], name: "Jun Mori" }, _id: 2 }"#;
    let other = Data::parse(other).unwrap();
    stage.update(|tree, _, cx| tree.set_value(other, cx));
    assert_eq!(stage.labels().len(), 5);
    let value = stage.update(|tree, _, _| tree.selected().unwrap().1.clone());
    assert_eq!(value, Data::text("Jun Mori"));
    stage.press("up");
    assert_eq!(stage.selected().as_deref(), Some("customer.tags"));

    // A value without the part has no selection, and the next one has it again.
    stage.update(|tree, _, cx| tree.set_value(Data::Null, cx));
    assert_eq!(stage.selected(), None);
    assert_eq!(stage.labels(), ["Document, Null, null"]);
    let other = Data::parse("{ a: 1, customer: { tags: 1 } }").unwrap();
    stage.update(|tree, _, cx| tree.set_value(other, cx));
    assert_eq!(stage.selected().as_deref(), Some("customer.tags"));
}

#[gpui_kit::test]
fn equal_names_do_not_stop_the_keys(cx: &mut TestAppContext) {
    let mut stage = Stage::with_value(cx, Data::parse("{ a: 1, a: 2, b: 3 }").unwrap());
    stage.press("down down down");
    let value = stage.update(|tree, _, _| tree.selected().unwrap().1.clone());
    assert_eq!(value, Data::integer(2));
    stage.press("down");
    assert_eq!(stage.selected().as_deref(), Some("b"));
}

#[gpui_kit::test]
fn a_part_and_its_path_go_to_the_clipboard(cx: &mut TestAppContext) {
    let mut stage = Stage::with_value(cx, order());
    stage.press("down down down right down cmd-c");
    assert_eq!(stage.clipboard().as_deref(), Some("Mina Sato"));
    stage.press("down cmd-c");
    let address = "[\n  {\"city\": \"Osaka\"}\n]";
    assert_eq!(stage.clipboard().as_deref(), Some(address));
    stage.press("alt-cmd-c");
    assert_eq!(stage.clipboard().as_deref(), Some("customer.address"));

    // A right click selects the row of the menu.
    stage.act(|window, cx| window.right_click(row(5), cx));
    assert_eq!(stage.selected().as_deref(), Some("total"));
    stage.press("down down enter");
    assert_eq!(stage.clipboard().as_deref(), Some("total"));
}

#[gpui_kit::test]
fn a_node_has_a_menu_command_for_its_identifier(cx: &mut TestAppContext) {
    let node = Data::Node(Box::new(Node {
        id: "4:a:17".to_owned(),
        labels: vec!["Customer".to_owned()],
        properties: vec![("name".to_owned(), Data::text("Mina"))],
    }));
    let mut stage = Stage::with_value(cx, node);
    assert_eq!(stage.labels()[0], "Document, Node, (:Customer)  4:a:17");
    stage.press("down shift-f10 up enter");
    assert_eq!(stage.clipboard().as_deref(), Some("4:a:17"));
}

#[gpui_kit::test]
fn a_long_list_draws_only_the_visible_rows(cx: &mut TestAppContext) {
    let element = Data::parse("{ sku: 'x', price: 1 }").unwrap();
    let list = Data::Array(vec![element; 100_000]);
    let mut stage = Stage::with_value(cx, list);
    let drawn = stage.labels().len();
    assert!((5..100).contains(&drawn), "{drawn} rows");
    // The selection moves to the last row, and the window draws it.
    stage.press("end");
    assert_eq!(stage.selected().as_deref(), Some("[99999]"));
    let is_drawn = stage.act(|window, _| window.try_find(row(100_000)).is_some());
    assert!(is_drawn);
    stage.press("right right");
    assert_eq!(stage.selected().as_deref(), Some("[99999].sku"));
    stage.press("home");
    assert_eq!(stage.selected().as_deref(), Some(""));
}
