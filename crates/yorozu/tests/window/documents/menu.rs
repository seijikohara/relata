//! The menu of a cell in the table of documents.

use super::*;

const PRODUCTS: &str = "products";

impl Desk<'_> {
    /// Selects a command in the menu of a cell. The position ignores the commands that are not
    /// available.
    pub(super) fn choose(&mut self, row: usize, title: &str, position: usize) {
        let titles = self.document_titles();
        let column = titles.iter().position(|name| name == title).unwrap();
        // The table writes both positions into one number.
        let cell = ("table-cell", ((row as u64) << 32) | column as u64);
        self.act(|window, cx| window.right_click(cell, cx));
        assert!(self.has_element("popup-menu"));
        for _ in 0..position {
            self.press("down");
        }
        self.press("enter");
    }

    pub(super) fn copied(&mut self) -> String {
        self.cx.read_from_clipboard().unwrap().text().unwrap()
    }

    pub(super) fn condition(&mut self) -> String {
        self.of_documents(|tab, _| tab.query().0.to_owned())
    }
}

#[gpui_kit::test]
fn a_value_becomes_the_condition(cx: &mut TestAppContext) {
    let mut desk = Desk::new(cx);
    desk.open_catalog();
    desk.open_place(CATALOG, &collection(PRODUCTS));
    let name = desk.document_value(2, "name").unwrap();
    let color = desk.document_value(2, "color").unwrap();
    desk.choose(2, "color", 4);
    let first = format!("{{\"color\": {}}}", color.to_text());
    assert_eq!(desk.condition(), first);

    // The user decides about a condition that is already present.
    let row = (0..desk.document_count())
        .find(|row| desk.document_value(*row, "name").as_ref() == Some(&name))
        .unwrap();
    desk.choose(row, "name", 4);
    assert_eq!(desk.condition(), first);
    desk.click("cancel");
    assert_eq!(desk.condition(), first);
    desk.choose(row, "name", 4);
    desk.click("perform");
    assert_eq!(
        desk.condition(),
        format!("{{\"name\": {}}}", name.to_text())
    );
    assert_eq!(desk.document_count(), 1);
}

#[gpui_kit::test]
fn the_menu_copies_the_value_and_the_document(cx: &mut TestAppContext) {
    let mut desk = Desk::new(cx);
    desk.open_catalog();
    desk.open_place(CATALOG, &collection(PRODUCTS));
    let name = desk.document_value(0, "name").unwrap();
    desk.choose(0, "name", 5);
    assert_eq!(Some(desk.copied().as_str()), name.as_text());
    // The keyboard opens the same menu.
    desk.select_document(1, "color");
    let color = desk
        .document_titles()
        .iter()
        .position(|name| name == "color");
    desk.open_menu_at(1, color.unwrap());
    for key in ["down"; 5].into_iter().chain(["enter"]) {
        desk.press(key);
    }
    let color = desk.document_value(1, "color").unwrap();
    assert_eq!(Some(desk.copied().as_str()), color.as_text());
    desk.choose(0, "name", 6);
    assert_eq!(desk.copied(), name.to_text());
    desk.choose(0, "_id", 6);
    assert!(desk.copied().contains("$oid"), "{}", desk.copied());
    desk.choose(0, "name", 7);
    assert!(desk.copied().contains("ObjectId("), "{}", desk.copied());
    desk.choose(0, "name", 8);
    let text = desk.copied();
    assert!(
        text.contains("$oid") && !text.contains("ObjectId("),
        "{text}"
    );
}

#[gpui_kit::test]
fn the_menu_shows_a_node_in_the_graph(cx: &mut TestAppContext) {
    let mut desk = Desk::new(cx);
    desk.open_recommendations();
    let place = Place::new(PlaceKind::Label, ["neo4j", "Customer"]);
    desk.open_place(RECOMMENDATIONS, &place);
    let id = desk.of_grid(|grid, cx| match &*grid.rows(cx)[1].value {
        Data::Node(node) => node.id.clone(),
        other => panic!("{other:?} is not a node"),
    });
    desk.choose(1, "name", 5);
    // The window opens a console with the command.
    let console = desk.cx.update(|cx| desk.shell.read(cx).console().cloned());
    let console = console.expect("the tab shows a console");
    let text = desk
        .cx
        .update(|cx| console.read(cx).editor().read(cx).value());
    assert!(text.starts_with("MATCH p = (n)"), "{text}");
    assert!(text.contains(&id), "{text}");
}
