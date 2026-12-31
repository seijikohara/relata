//! The keys after an element with the keyboard focus disappears.

use super::*;

impl Desk<'_> {
    /// Checks that the commands of the window have their keys.
    fn expect_keys(&mut self) {
        self.press("cmd-k");
        assert!(self.has_dialog(), "the key opens no palette");
        self.press("escape");
        assert!(!self.has_dialog());
    }
}

#[gpui_kit::test]
fn the_keys_work_after_the_button_of_a_statement(cx: &mut TestAppContext) {
    let mut desk = Desk::new(cx);
    let sql = desk.open_sql("staging", "SELECT 7");
    // The key Tab belongs to the text, so the walk starts at the window.
    desk.press("alt-cmd-f");
    desk.focus_on("run");
    // The button "Stop" replaces the button "Run".
    desk.press("enter");
    assert_eq!(desk.answers(&sql).1, [1]);
    // The second key performs nothing.
    desk.press("enter");
    assert_eq!(desk.answers(&sql).1, [1]);
    desk.expect_keys();
    desk.press("cmd-w");
    assert!(desk.cx.update(|cx| desk.shell.read(cx).sql().is_none()));
}

#[gpui_kit::test]
fn the_keys_work_after_a_second_attempt(cx: &mut TestAppContext) {
    let mut desk = Desk::new(cx);
    desk.open("staging", "search_terms");
    desk.stored("staging", "ALTER TABLE search_terms RENAME TO hidden");
    desk.open("staging", "search_terms");
    desk.press("cmd-r");
    desk.press("cmd-w");
    desk.open("staging", "search_terms");
    desk.stored("staging", "ALTER TABLE hidden RENAME TO search_terms");
    desk.focus_on("retry");
    desk.press("enter");
    assert!(!desk.has("retry"));
    assert!(!desk.rows().1.is_empty());
    desk.press("enter");
    assert_eq!(desk.field(), None);
    desk.expect_keys();
}

#[gpui_kit::test]
fn the_keys_work_after_the_changes_disappear(cx: &mut TestAppContext) {
    let mut desk = Desk::new(cx);
    desk.open("staging", "customers");
    desk.edit(6, 3, "Osaka");
    desk.focus_on("discard");
    desk.press("enter");
    if desk.has_dialog() {
        desk.click("perform");
    }
    assert_eq!(desk.unfinished_work(), None);
    desk.press("enter");
    assert_eq!(desk.field(), None);
    desk.expect_keys();
    desk.press("cmd-,");
    assert!(desk.has_dialog());
}

#[gpui_kit::test]
fn the_keys_of_a_sheet_work_after_the_permission(cx: &mut TestAppContext) {
    let mut desk = Desk::new(cx);
    desk.open("production", "customers");
    desk.edit(6, 3, "Osaka");
    desk.press("cmd-s");
    desk.focus_on("allow-changes");
    desk.press("enter");
    desk.write("Shop production");
    // The button for the permission disappears.
    desk.press("enter");
    assert!(desk.has("apply-changes"));
    desk.press("escape");
    assert!(!desk.has_dialog());
    desk.expect_keys();
}

#[gpui_kit::test]
fn the_keys_work_without_the_sidebar(cx: &mut TestAppContext) {
    let mut desk = Desk::new(cx);
    desk.press("alt-cmd-f");
    desk.write("shop");
    desk.press("alt-cmd-s");
    desk.expect_keys();
    desk.press("alt-cmd-s");
    assert!(!desk.sidebar_rows().is_empty());
}

#[gpui_kit::test]
fn return_presses_the_button_beside_the_rows(cx: &mut TestAppContext) {
    let mut desk = Desk::new(cx);
    desk.open("staging", "customers");
    desk.select(2, 3);
    let before = desk.rows().1;
    desk.focus_on(("icon-sort", 3_usize));
    desk.press("enter");
    assert_eq!(desk.field(), None);
    assert_ne!(desk.rows().1, before);
}

#[gpui_kit::test]
fn the_keyboard_reaches_a_running_import(cx: &mut TestAppContext) {
    let mut desk = Desk::new(cx);
    desk.open("staging", "products");
    let rows: String = (0..1_500)
        .map(|row| format!("Item {row},1.00,{row}\n"))
        .collect();
    desk.import(&format!("name,price,stock\n{rows}"));
    desk.focus_on("perform-import");
    // The button "Stop" replaces the buttons while the server works.
    desk.begin(|window, cx| window.press("enter", cx));
    desk.begin(|window, cx| {
        assert!(window.try_find("stop-import").is_some());
        window.press("tab", cx);
        assert!(
            window
                .focused(cx)
                .is_some_and(|focus| focus.is_rendered(window))
        );
    });
    desk.finish();
}
