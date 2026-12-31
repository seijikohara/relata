//! The files with documents.

use super::*;

impl Desk<'_> {
    /// Writes the documents into a file with a format of the sheet.
    pub(super) fn write_documents(&mut self, name: &str, format: usize) -> String {
        let path = self.folder.path().join(name);
        self.press("shift-cmd-e");
        self.act(|window, cx| window.within("format").click(format, cx));
        self.click("export-file");
        self.cx.simulate_new_path_selection(|_| Some(path.clone()));
        self.act(|_, _| {});
        std::fs::read_to_string(path).unwrap()
    }
}

#[gpui_kit::test]
fn a_file_contains_all_documents_of_the_condition(cx: &mut TestAppContext) {
    let mut desk = Desk::new(cx);
    let server = desk.open_catalog();
    desk.open_place(CATALOG, &collection("orders"));
    let json: Vec<serde_json::Value> =
        serde_json::from_str(&desk.write_documents("orders.json", 0)).unwrap();
    assert_eq!(json.len(), 2_400);
    let lines = desk.write_documents("orders.ndjson", 1);
    assert_eq!(lines.lines().count(), 2_400);
    for (line, value) in lines.lines().zip(&json) {
        assert_eq!(
            serde_json::from_str::<serde_json::Value>(line).unwrap(),
            *value
        );
    }

    let table = desk.write_documents("orders.csv", 2);
    let header = table.lines().next().unwrap();
    // Only some orders have a note, and the first page can be without one.
    assert!(header.split(',').any(|name| name == "note"), "{header}");
    let status = server.documents_of(&collection("orders"))[0]
        .get("status")
        .unwrap()
        .to_text();
    desk.apply_text("condition", &format!("{{status: {status}}}"));
    let some = desk.write_documents("some.ndjson", 1);
    assert!(some.lines().count() < 2_400);
    assert!(some.lines().all(|line| line.contains(&status)));
}

#[gpui_kit::test]
fn a_file_can_keep_the_types_of_the_numbers(cx: &mut TestAppContext) {
    let mut desk = Desk::new(cx);
    let server = desk.open_catalog();
    let place = collection("products");
    let id = server.documents_of(&place)[0].get("_id").unwrap().clone();
    let views = Data::typed("NumberLong", [Data::text("5")]);
    server.change(&place, &id, "views", views);
    desk.open_place(CATALOG, &place);
    let first = |text: String| -> serde_json::Value {
        serde_json::from_str(text.lines().next().unwrap()).unwrap()
    };
    let relaxed = first(desk.write_documents("relaxed.ndjson", 1));
    assert_eq!(relaxed["views"], serde_json::json!(5));

    let path = desk.folder.path().join("canonical.ndjson");
    desk.press("shift-cmd-e");
    desk.act(|window, cx| window.within("format").click(2_usize, cx));
    // A table has no types.
    assert!(!desk.has_element("keep-types"));
    desk.act(|window, cx| window.within("format").click(1_usize, cx));
    desk.click("keep-types");
    desk.click("export-file");
    desk.cx.simulate_new_path_selection(|_| Some(path.clone()));
    desk.act(|_, _| {});
    let canonical = first(std::fs::read_to_string(path).unwrap());
    assert_eq!(canonical["views"], serde_json::json!({"$numberLong": "5"}));
    assert!(canonical["stock"]["$numberInt"].is_string(), "{canonical}");
    assert_eq!(canonical["_id"], relaxed["_id"]);
}

#[gpui_kit::test]
fn a_failure_leaves_no_file(cx: &mut TestAppContext) {
    let mut desk = Desk::new(cx);
    let server = desk.open_catalog();
    desk.open_place(CATALOG, &collection("orders"));
    let path = desk.folder.path().join("orders.json");
    std::fs::write(&path, "earlier").unwrap();
    server.fail_next(
        Request::Read,
        Error::ConnectionLost("The server closed the connection.".to_owned()),
    );
    let text = desk.write_documents("orders.json", 0);
    assert_eq!(text, "earlier");
    assert!(desk.has_element("export-file"));
    let folder = std::fs::read_dir(desk.folder.path()).unwrap();
    let names = folder.map(|entry| entry.unwrap().file_name().into_string().unwrap());
    assert!(!names.into_iter().any(|name| name.starts_with(".yorozu-")));
}
