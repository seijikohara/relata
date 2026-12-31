//! The export and the import of files.

use std::path::{Path, PathBuf};

use gpui_kit::{ScrollDelta, component::WindowExt as _, point, px};

use super::*;

impl Desk<'_> {
    /// Selects the file in the panel of macOS, and waits for the export.
    fn export_to(&mut self, path: &Path) -> String {
        self.press("shift-cmd-e");
        self.click("export-file");
        self.cx
            .simulate_new_path_selection(|_| Some(path.to_owned()));
        self.act(|_, _| {});
        std::fs::read_to_string(path).unwrap()
    }

    /// Creates a file, and selects it in the panel of macOS.
    pub(super) fn import(&mut self, content: &str) {
        self.click("import");
        self.select_file(content);
    }

    /// Creates a file, and selects it in the panel that is already open.
    fn select_file(&mut self, content: &str) {
        let path = self.path("rows.csv");
        std::fs::write(&path, content).unwrap();
        self.cx.simulate_path_prompt_response(|_| Some(vec![path]));
        self.act(|_, _| {});
    }

    fn path(&self, name: &str) -> PathBuf {
        self.folder.path().join(name)
    }
}

#[gpui_kit::test]
fn a_file_has_all_rows_that_meet_the_conditions(cx: &mut TestAppContext) {
    let mut desk = Desk::new(cx);
    desk.open("production", "customers");
    desk.select(41, 1);
    let table = desk.table();
    desk.act(|window, cx| {
        table.update(cx, |table, cx| table.follow_referrer("orders", window, cx));
    });
    let path = desk.path("orders.csv");
    let content = desk.export_to(&path);
    assert!(content.starts_with("id,customer_id,status,total,note,placed_at\n1007,42,"));
    assert_eq!(content.lines().count(), 4);
}

#[gpui_kit::test]
fn an_incomplete_result_is_complete_in_the_file(cx: &mut TestAppContext) {
    let mut desk = Desk::new(cx);
    desk.open_sql("staging", "SELECT id FROM orders");
    desk.press("cmd-enter");
    let path = desk.path("result.csv");
    let content = desk.export_to(&path);
    assert!(
        content.lines().count() > 1_001,
        "{}",
        content.lines().count()
    );
}

#[gpui_kit::test]
fn the_differences_go_into_a_file(cx: &mut TestAppContext) {
    let mut desk = Desk::new(cx);
    desk.open("production", "products");
    desk.open("staging", "products");
    desk.press("shift-cmd-d");
    desk.press("cmd-enter");
    let path = desk.path("differences.csv");
    let content = desk.export_to(&path);
    let title = "difference,id,name (Shop staging),name (Shop production),";
    assert!(content.starts_with(title), "{content}");
    assert_eq!(content.lines().count(), 7);
}

#[gpui_kit::test]
fn a_small_file_goes_to_the_changes(cx: &mut TestAppContext) {
    let mut desk = Desk::new(cx);
    desk.open("staging", "products");
    let count = desk.rows().1.len();
    desk.import("Name;Price;Stock\nPaper lantern;21.50;40\nTea towel;9.00;120\n");
    desk.click("perform-import");
    assert_eq!(desk.rows().1.len(), count + 2);
    let work = desk.unfinished_work().unwrap();
    assert!(work.contains("2 added"), "{work}");
    desk.press("cmd-s");
    desk.click("apply-changes");
    assert_eq!(desk.unfinished_work(), None);
    assert_eq!(desk.rows().1.len(), count + 2);
}

#[gpui_kit::test]
fn a_column_of_a_file_goes_to_the_selected_column(cx: &mut TestAppContext) {
    let mut desk = Desk::new(cx);
    desk.open("staging", "products");
    let columns: Vec<String> = (0..30).map(|column| format!("extra {column}")).collect();
    let values = "1,".repeat(columns.len());
    let names = columns.join(",");
    desk.import(&format!(
        "{names},title,price,stock\n{values}Paper lantern,21.50,40\n"
    ));
    // The list shows only the first columns.
    let title = ("import-column", columns.len());
    let first = ("import-column", 0_usize);
    let down = ScrollDelta::Pixels(point(px(0.), px(-5_000.)));
    desk.act(|window, cx| window.scroll(first, down, cx));
    desk.click(title);
    // The identifier is between the present value and the name.
    desk.press("down");
    desk.press("down");
    desk.press("enter");
    assert_eq!(desk.label(title).as_deref(), Some("name"));
    desk.click("perform-import");
    let statements = desk.statements();
    assert_eq!(statements.len(), 1, "{statements:?}");
    assert!(statements[0].contains("Paper lantern"), "{statements:?}");
}

#[gpui_kit::test]
fn a_file_does_not_replace_the_changes_during_its_selection(cx: &mut TestAppContext) {
    let mut desk = Desk::new(cx);
    desk.open("staging", "products");
    // The panel for the file does not block the window.
    desk.click("import");
    desk.edit(0, 1, "Copper lantern");
    desk.select_file("name,price,stock\nPaper lantern,21.50,40\n");
    desk.click("perform-import");
    let work = desk.unfinished_work().unwrap();
    assert!(work.contains("1 added, 1 updated"), "{work}");
    desk.press("cmd-z");
    desk.press("cmd-z");
    assert_eq!(desk.unfinished_work(), None);
}

#[gpui_kit::test]
fn a_file_does_not_repeat_the_changes_that_the_database_has(cx: &mut TestAppContext) {
    let mut desk = Desk::new(cx);
    desk.open("staging", "products");
    desk.import("name,price,stock\nFirst,1.00,1\n");
    desk.click("perform-import");
    // The notice about the first file covers the button.
    let table = desk.table();
    desk.act(|window, cx| table.update(cx, |table, cx| table.import(window, cx)));
    desk.press("cmd-s");
    desk.click("apply-changes");
    desk.select_file("name,price,stock\nSecond,2.00,2\n");
    desk.click("perform-import");
    let statements = desk.statements();
    assert_eq!(statements.len(), 1, "{statements:?}");
    assert!(statements[0].contains("Second"), "{statements:?}");
    desk.press("cmd-s");
    desk.click("apply-changes");
    let count = "SELECT COUNT(*) FROM products WHERE name IN ('First', 'Second')";
    assert_eq!(desk.stored("staging", count), Value::Integer(2));
}

#[gpui_kit::test]
fn a_file_does_not_open_over_a_review(cx: &mut TestAppContext) {
    let mut desk = Desk::new(cx);
    desk.open("staging", "products");
    desk.edit(0, 1, "Copper lantern");
    desk.click("import");
    desk.press("cmd-s");
    desk.select_file("name,price,stock\nPaper lantern,21.50,40\n");
    desk.act(|window, _| assert!(window.try_find("perform-import").is_none()));
    let statements = desk.statements();
    assert_eq!(statements.len(), 1, "{statements:?}");
    desk.click("apply-changes");
    assert_eq!(desk.unfinished_work(), None);
}

#[gpui_kit::test]
fn a_wrong_value_stops_the_import(cx: &mut TestAppContext) {
    let mut desk = Desk::new(cx);
    desk.open("staging", "products");
    desk.import("name,price,stock\nPaper lantern,21.50,many\n");
    let problem = desk.alert("import-check").unwrap();
    assert!(problem.starts_with("1 problem in 1 row."), "{problem}");
    desk.click("perform-import");
    assert_eq!(desk.unfinished_work(), None);
}

#[gpui_kit::test]
fn a_large_file_needs_no_review_but_the_permission(cx: &mut TestAppContext) {
    let mut desk = Desk::new(cx);
    desk.open("production", "products");
    let count = desk.rows().1.len();
    let rows: String = (0..1_500)
        .map(|row| format!("Item {row},1.00,{row}\n"))
        .collect();
    desk.import(&format!("name,price,stock\n{rows}"));
    desk.click("allow-import");
    desk.write("Shop production");
    desk.press("enter");
    desk.click("perform-import");
    assert_eq!(desk.unfinished_work(), None);
    let table = desk.table();
    desk.act(|window, cx| table.update(cx, |table, cx| table.refresh(window, cx)));
    assert!(desk.rows().1.len() > count);
}

#[gpui_kit::test]
fn a_running_import_stays_open_until_the_result(cx: &mut TestAppContext) {
    let mut desk = Desk::new(cx);
    desk.open("staging", "products");
    let rows: String = (0..1_500)
        .map(|row| format!("Item {row},1.00,{row}\n"))
        .collect();
    desk.import(&format!("name,price,stock\n{rows}"));
    desk.act(|window, cx| {
        window.click("perform-import", cx);
        window.press("escape", cx);
        assert!(window.try_find("close").is_none());
        assert!(window.has_active_dialog(cx));
    });
    assert!(desk.act(|window, cx| !window.has_active_dialog(cx)));
    let count = desk.stored("staging", "SELECT COUNT(*) FROM products WHERE price = 1");
    assert_eq!(count, Value::Integer(1_500));
}
