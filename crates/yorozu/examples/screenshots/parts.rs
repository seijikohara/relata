//! Pictures of the parts that the tabs of the databases without SQL share.

use gpui_kit::{
    AppContext as _, Focusable as _, ParentElement as _, Styled as _,
    component::{WindowExt as _, h_flex},
    div, px,
};
use yorozu::ui::{data_editor::DataEditor, data_tree::DataTree};
use yorozu_core::{Data, Node, Relationship};

use super::*;

const WIDTH: f32 = 900.;
const HEIGHT: f32 = 420.;

const ORDER: &str = r#"{
    _id: ObjectId("6774a1c0e5b2f3a4d5c6b7a8"),
    customer: {
        name: "Mina Sato",
        addresses: [{ city: "Osaka", lines: ["1-2-3 Umeda", "Kita-ku"] }, { city: "京都市" }],
    },
    placed_at: ISODate("2026-12-31T09:00:00Z"),
    total: NumberDecimal("24.50"),
    is_paid: true,
    note: null,
    a_field_with_a_very_long_name_that_needs_more_than_half_of_the_width: 1,
    comment: "The customer asks for a delivery in the afternoon, because nobody is at home before noon.",
    tags: [],
}"#;

fn graph() -> Data {
    let node = |id: &str, label: &str, name: &str| {
        Data::Node(Box::new(Node {
            id: format!("4:shop:{id}"),
            labels: vec![label.to_owned()],
            properties: vec![("name".to_owned(), Data::text(name))],
        }))
    };
    let step = Data::Relationship(Box::new(Relationship {
        id: "5:shop:7".to_owned(),
        kind: "BOUGHT".to_owned(),
        start: "4:shop:1".to_owned(),
        end: "4:shop:2".to_owned(),
        properties: vec![("quantity".to_owned(), Data::integer(2))],
    }));
    Data::Path(vec![
        node("1", "Customer", "Mina Sato"),
        step,
        node("2", "Product", "Brass pen"),
    ])
}

impl Scene<'_> {
    /// Shows a document and a path of a graph.
    pub fn show_trees(&mut self) -> Result<()> {
        self.update(|window, cx| {
            let order = Data::parse(ORDER).expect("the text is a value");
            let order = cx.new(|cx| DataTree::new("Document", order, cx));
            let path = cx.new(|cx| DataTree::new("Path", graph(), cx));
            let trees = [order.clone(), path];
            window.open_dialog(cx, move |dialog, _, _| {
                let trees = trees
                    .clone()
                    .map(|tree| div().flex_1().min_w_0().h_full().child(tree));
                dialog
                    .title("Values")
                    .w(px(WIDTH))
                    .child(h_flex().gap_4().h(px(HEIGHT)).children(trees))
            });
            order.focus_handle(cx).focus(window, cx);
        })?;
        // The keys open the customer, the addresses, and the first address.
        self.press("down down down right right down right right right down down")
    }

    /// Shows the text of a document, and a text with a problem.
    pub fn show_editors(&mut self) -> Result<()> {
        self.update(|window, cx| {
            let order = Data::parse(ORDER).expect("the text is a value");
            let first = cx.new(|cx| DataEditor::new(&order, window, cx));
            let second = cx.new(|cx| DataEditor::new(&order, window, cx));
            let editors = [first, second.clone()];
            window.open_dialog(cx, move |dialog, _, _| {
                let editors = editors
                    .clone()
                    .map(|editor| div().flex_1().min_w_0().h_full().child(editor));
                dialog
                    .title("Text")
                    .w(px(WIDTH))
                    .child(h_flex().gap_4().h(px(HEIGHT)).children(editors))
            });
            second.focus_handle(cx).focus(window, cx);
        })?;
        self.press("cmd-up down down down cmd-right")?;
        self.write(" open")
    }
}
