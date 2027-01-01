//! The frame of the window, the sidebar, the dialogs, and the review of the changes.

use super::*;

impl Desk<'_> {
    /// Returns the description of each element with a role, after its name.
    fn described(&mut self, role: &str) -> Vec<(String, String)> {
        let tree = self.accessibility_tree();
        let nodes = tree["nodes"].as_object().unwrap().values();
        let nodes = nodes.map(|node| &node["aria"]);
        let nodes = nodes.filter(|aria| aria["role"] == role);
        nodes
            .filter_map(|aria| {
                let texts = ["label", "description"].map(|name| aria[name].as_str());
                Some((texts[0]?.to_owned(), texts[1]?.to_owned()))
            })
            .collect()
    }
}

#[gpui_kit::test]
fn voiceover_reads_the_page_without_content(cx: &mut TestAppContext) {
    let mut desk = Desk::new(cx);
    desk.expect_spoken(&["Select a name on the left"]);
}

#[gpui_kit::test]
fn voiceover_reads_the_page_without_a_connection(cx: &mut TestAppContext) {
    let folder = tempfile::tempdir().unwrap();
    let store = Store::in_folder(folder.path());
    let mut desk = Desk::with_store(store, folder, cx);
    desk.expect_spoken(&[
        "Add a connection",
        "Or drop a SQLite file anywhere in this window",
    ]);
}

#[gpui_kit::test]
fn voiceover_reads_the_state_of_each_connection(cx: &mut TestAppContext) {
    let mut desk = Desk::new(cx);
    desk.open("staging", "customers");
    desk.expect_spoken(&[
        // The sidebar.
        "Shop staging, Expanded, connected, SQLite",
        "Shop production, not connected, protected, SQLite",
        "Shop catalog, not connected, MongoDB",
        // The title bar.
        "Shop staging",
    ]);
}

#[gpui_kit::test]
fn voiceover_reads_the_fields_of_a_connection(cx: &mut TestAppContext) {
    let mut desk = Desk::new(cx);
    desk.press("cmd-n");
    assert!(desk.has_dialog());
    desk.expect_spoken(&[
        "Paste a URL",
        "Host",
        "SSH tunnel",
        "Startup SQL",
        "Protection",
        "The title bar can allow changes for some minutes.",
    ]);
}

#[gpui_kit::test]
fn voiceover_reads_the_explanation_of_a_setting(cx: &mut TestAppContext) {
    let mut desk = Desk::new(cx);
    desk.press("cmd-,");
    desk.expect_spoken(&[
        "Rows per page of a table",
        "Yorozu reads the next page when you scroll to the end.",
    ]);
}

#[gpui_kit::test]
fn voiceover_reads_the_details_and_the_keys_of_a_command(cx: &mut TestAppContext) {
    let mut desk = Desk::new(cx);
    desk.open("staging", "customers");
    desk.press("cmd-k");
    desk.write("customers");
    desk.expect_spoken(&["customers, Shop staging, main, Tables"]);
    desk.press("cmd-a");
    desk.write("refresh");
    desk.expect_spoken(&["Refresh, ⌘R, Tab"]);
}

#[gpui_kit::test]
fn voiceover_reads_a_message(cx: &mut TestAppContext) {
    let mut desk = Desk::new(cx);
    desk.open("staging", "customers");
    desk.edit(6, 3, "Osaka");
    desk.press("cmd-s");
    desk.click("apply-changes");
    desk.expect_spoken(&["Applied 1 change"]);
}

#[gpui_kit::test]
fn voiceover_reads_the_differences_of_two_tables(cx: &mut TestAppContext) {
    let mut desk = Desk::new(cx);
    desk.open("production", "customers");
    desk.open("staging", "customers");
    for sql in [
        "ALTER TABLE orders ADD COLUMN gift_card TEXT",
        "DROP INDEX orders_customer",
        "CREATE INDEX orders_customer ON orders (customer_id, status)",
    ] {
        desk.stored("staging", sql);
    }
    desk.open("staging", "orders");
    desk.press("shift-cmd-d");
    desk.press("cmd-enter");
    desk.expect_spoken(&["No row differs. 1,240 rows are equal."]);
    desk.select_tab("compare-view", 1);
    desk.expect_spoken(&["Column gift_card, Only in Shop staging"]);
    let index = (
        "Index orders_customer, Changed".to_owned(),
        "columns, Shop staging: customer_id, status, Shop production: customer_id".to_owned(),
    );
    let differences = desk.described("ListItem");
    assert!(differences.contains(&index), "{differences:#?}");
}
