//! The changes of the rows: from the cell to the database and back.

use gpui_kit::{component::WindowExt as _, point, px};

use super::*;

const CITY: &str = "SELECT city FROM customers WHERE id = 7";

#[gpui_kit::test]
fn a_change_reaches_the_database_after_the_review(cx: &mut TestAppContext) {
    let mut desk = Desk::new(cx);
    desk.open("staging", "customers");
    let old = desk.cell(6, 3);
    desk.edit(6, 3, "Osaka");
    assert_eq!(desk.cell(6, 3), text("Osaka"));
    assert_eq!(desk.stored("staging", CITY), old);
    let work = desk.unfinished_work().unwrap();
    assert!(
        work.starts_with("1 change in customers: 1 updated"),
        "{work}"
    );

    desk.press("cmd-s");
    desk.click("apply-changes");
    assert_eq!(desk.unfinished_work(), None);
    assert_eq!(desk.cell(6, 3), text("Osaka"));
    assert_eq!(desk.stored("staging", CITY), text("Osaka"));

    // The notice offers to revert the change, after another review.
    desk.click("continue");
    assert_eq!(desk.stored("staging", CITY), text("Osaka"));
    desk.click("apply-changes");
    assert_eq!(desk.stored("staging", CITY), old);
    assert_eq!(desk.cell(6, 3), old);
}

#[gpui_kit::test]
fn a_wrong_value_stays_in_its_field(cx: &mut TestAppContext) {
    let mut desk = Desk::new(cx);
    desk.open("staging", "orders");
    let old = desk.cell(2, 1);
    desk.edit(2, 1, "many");
    assert!(desk.unfinished_work().is_some());
    assert_eq!(desk.field(), Some((2, 1)));
    desk.press("escape");
    assert_eq!(desk.unfinished_work(), None);
    assert_eq!(desk.cell(2, 1), old);
}

#[gpui_kit::test]
fn every_step_can_go_back_and_forward(cx: &mut TestAppContext) {
    let mut desk = Desk::new(cx);
    desk.open("staging", "customers");
    let count = desk.rows().1.len();
    desk.edit(0, 3, "Osaka");
    desk.select(1, 3);
    desk.press("alt-cmd-backspace");
    assert_eq!(desk.cell(1, 3), Value::Null);
    desk.select(2, 0);
    desk.press("cmd-d");
    desk.press("escape");
    assert_eq!(desk.rows().1.len(), count + 1);
    desk.select(3, 0);
    desk.press("cmd-backspace");
    let all = desk.unfinished_work().unwrap();
    assert!(all.contains("1 added, 2 updated, 1 deleted"), "{all}");

    // The same keys keep the row again.
    desk.press("cmd-backspace");
    let work = desk.unfinished_work().unwrap();
    assert!(!work.contains("deleted"), "{work}");
    desk.press("cmd-z");
    assert_eq!(desk.unfinished_work().unwrap(), all);
    for _ in 0..4 {
        desk.press("cmd-z");
    }
    assert_eq!(desk.unfinished_work(), None);
    assert_eq!(desk.rows().1.len(), count);
    desk.press("shift-cmd-z");
    assert_eq!(desk.cell(0, 3), text("Osaka"));
}

#[gpui_kit::test]
fn a_new_row_takes_the_values_of_the_filter(cx: &mut TestAppContext) {
    let mut desk = Desk::new(cx);
    desk.open("staging", "orders");
    desk.select(6, 0);
    let table = desk.table();
    desk.act(|window, cx| {
        table.update(cx, |table, cx| {
            table.follow_referrer("order_items", window, cx);
        });
    });
    let count = desk.rows().1.len();
    desk.press("shift-cmd-n");
    // The first field without a value is the product.
    for (value, key) in [("6", "tab"), ("2", "tab"), ("18.00", "enter")] {
        desk.write(value);
        desk.press(key);
    }
    assert_eq!(desk.cell(count, 1), Value::Integer(1_007));
    assert_eq!(desk.cell(count, 2), Value::Integer(6));
    desk.press("cmd-s");
    desk.click("apply-changes");
    let rows = desk.stored(
        "staging",
        "SELECT COUNT(*) FROM order_items WHERE order_id = 1007",
    );
    assert_eq!(rows, Value::Integer(count as i128 + 1));
}

#[gpui_kit::test]
fn the_change_of_another_user_stops_the_changes(cx: &mut TestAppContext) {
    let mut desk = Desk::new(cx);
    desk.open("staging", "customers");
    desk.edit(5, 3, "Osaka");
    desk.edit(6, 3, "Osaka");
    desk.stored("staging", "UPDATE customers SET city = 'Nara' WHERE id = 7");
    desk.press("cmd-s");
    desk.click("apply-changes");
    // The first change does not stay without the second.
    assert_ne!(
        desk.stored("staging", "SELECT city FROM customers WHERE id = 6"),
        text("Osaka")
    );
    assert_eq!(desk.stored("staging", CITY), text("Nara"));
    assert!(desk.unfinished_work().is_some());
}

#[gpui_kit::test]
fn the_review_names_the_tables_that_lose_values(cx: &mut TestAppContext) {
    let mut desk = Desk::new(cx);
    // The first table opens the connection.
    desk.open("staging", "customers");
    for statement in [
        "CREATE TABLE teams (id INTEGER PRIMARY KEY, name TEXT)",
        "CREATE TABLE members (id INTEGER PRIMARY KEY, team INTEGER \
         REFERENCES teams ON UPDATE SET NULL, old_team INTEGER \
         REFERENCES teams ON UPDATE SET NULL)",
        "CREATE TABLE badges (id INTEGER PRIMARY KEY, team INTEGER \
         REFERENCES teams ON DELETE CASCADE ON UPDATE CASCADE)",
        "INSERT INTO teams VALUES (1, 'Blue')",
    ] {
        desk.stored("staging", statement);
    }
    desk.open("staging", "teams");
    let warning = |tables| {
        Some(format!(
            "The database also changes rows of {tables}. Yorozu cannot undo that."
        ))
    };
    for (column, value, expected) in [(1, "Red", None), (0, "2", warning("members"))] {
        desk.edit(0, column, value);
        desk.press("cmd-s");
        assert_eq!(desk.alert("side-effects"), expected);
        desk.click("cancel-changes");
        desk.press("cmd-z");
    }
    desk.select(0, 0);
    desk.press("cmd-backspace");
    desk.press("cmd-s");
    assert_eq!(desk.alert("side-effects"), warning("badges"));
}

/// The ways to close a sheet with the keyboard and the pointer.
fn try_to_close(window: &mut Window, cx: &mut App) {
    window.press("escape", cx);
    if window.try_find("close").is_some() {
        window.click("close", cx);
    }
    window.click_at("dialog", point(px(4.), px(60.)), cx);
}

#[gpui_kit::test]
fn a_running_review_stays_open_until_the_result(cx: &mut TestAppContext) {
    let mut desk = Desk::new(cx);
    desk.open("staging", "search_terms");
    desk.open("staging", "customers");
    let count = "SELECT COUNT(*) FROM customers WHERE name = 'Dune Radio'";
    desk.press("shift-cmd-n");
    for (value, key) in [("Dune Radio", "tab"), ("dune@example.com", "enter")] {
        desk.write(value);
        desk.press(key);
    }
    desk.edit(60, 5, "2026-12-01 08:00:00");
    desk.press("cmd-s");
    // The database answers after all of these steps.
    desk.act(|window, cx| {
        window.click("apply-changes", cx);
        try_to_close(window, cx);
        assert!(window.has_active_dialog(cx));
    });
    assert_eq!(desk.stored("staging", count), Value::Integer(1));
    assert_eq!(desk.unfinished_work(), None);
    assert!(desk.act(|window, cx| !window.has_active_dialog(cx)));

    // Nothing is left that a second review would insert again.
    desk.press("cmd-s");
    assert!(desk.act(|window, cx| !window.has_active_dialog(cx)));

    // The undo survives too, and its sheet follows the same rule.
    desk.click("continue");
    desk.act(|window, cx| {
        window.click("apply-changes", cx);
        try_to_close(window, cx);
        assert!(window.has_active_dialog(cx));
    });
    assert_eq!(desk.stored("staging", count), Value::Integer(0));
    assert!(desk.act(|window, cx| !window.has_active_dialog(cx)));
}

#[gpui_kit::test]
fn a_review_closes_before_and_after_it_runs(cx: &mut TestAppContext) {
    let mut desk = Desk::new(cx);
    desk.open("staging", "customers");
    desk.edit(6, 3, "Osaka");
    desk.press("cmd-s");
    desk.press("escape");
    assert!(desk.act(|window, cx| !window.has_active_dialog(cx)));
    assert!(desk.unfinished_work().is_some());

    desk.stored("staging", "UPDATE customers SET city = 'Nara' WHERE id = 7");
    desk.press("cmd-s");
    desk.click("apply-changes");
    assert!(desk.act(|window, cx| window.has_active_dialog(cx)));
    desk.press("escape");
    assert!(desk.act(|window, cx| !window.has_active_dialog(cx)));
    assert!(desk.unfinished_work().is_some());
}

#[gpui_kit::test]
fn a_protected_connection_asks_for_its_name_before_the_changes(cx: &mut TestAppContext) {
    let mut desk = Desk::new(cx);
    desk.open("production", "customers");
    desk.edit(6, 3, "Osaka");
    desk.press("cmd-s");
    desk.click("allow-changes");
    desk.write("Shop production");
    desk.press("enter");
    assert_ne!(desk.stored("production", CITY), text("Osaka"));
    desk.click("apply-changes");
    assert_eq!(desk.stored("production", CITY), text("Osaka"));
}

#[gpui_kit::test]
fn a_tab_with_changes_asks_before_it_closes(cx: &mut TestAppContext) {
    let mut desk = Desk::new(cx);
    desk.open("staging", "customers");
    desk.edit(6, 3, "Osaka");
    desk.press("cmd-w");
    desk.press("escape");
    assert!(desk.unfinished_work().is_some());
    desk.press("cmd-w");
    desk.click("perform");
    assert!(desk.cx.update(|cx| desk.shell.read(cx).table().is_none()));
}

#[gpui_kit::test]
fn the_return_key_presses_the_button_with_the_focus(cx: &mut TestAppContext) {
    let mut desk = Desk::new(cx);
    desk.open("staging", "customers");
    desk.edit(6, 3, "Osaka");
    let is_open = |desk: &mut Desk<'_>| desk.cx.update(|cx| desk.shell.read(cx).table().is_some());

    // "Cancel" has the first focus, because the operation loses the changes.
    desk.press("cmd-w");
    desk.press("enter");
    assert!(is_open(&mut desk));
    desk.press("cmd-w");
    desk.press("tab");
    desk.press("shift-tab");
    desk.press("space");
    assert!(is_open(&mut desk));

    // The button of the review has the first focus, and "Cancel" is before it.
    desk.press("cmd-s");
    desk.press("shift-tab");
    desk.press("enter");
    assert_ne!(desk.stored("staging", CITY), text("Osaka"));
    desk.press("cmd-s");
    desk.press("enter");
    assert_eq!(desk.stored("staging", CITY), text("Osaka"));

    desk.edit(6, 3, "Nara");
    desk.press("cmd-w");
    desk.press("tab");
    desk.press("enter");
    assert!(!is_open(&mut desk));
}

#[gpui_kit::test]
fn tab_and_return_cancel_the_question_for_a_name(cx: &mut TestAppContext) {
    let mut desk = Desk::new(cx);
    desk.open("production", "customers");
    desk.click("protection");
    desk.write("Shop production");
    // The field has the first focus, and "Cancel" follows it.
    desk.press("tab");
    desk.press("enter");
    let allows = desk.cx.update(|cx| {
        let connections = desk.shell.read(cx).connections().read(cx);
        connections
            .open("production")
            .unwrap()
            .connection
            .allows_changes()
    });
    assert!(!allows);
}

#[gpui_kit::test]
fn a_view_is_read_only(cx: &mut TestAppContext) {
    let mut desk = Desk::new(cx);
    desk.open("staging", "open_orders");
    let old = desk.cell(0, 2);
    desk.edit(0, 2, "paid");
    desk.press("cmd-backspace");
    assert_eq!(desk.cell(0, 2), old);
    assert_eq!(desk.unfinished_work(), None);
}

#[gpui_kit::test]
fn the_selected_cells_go_to_the_clipboard(cx: &mut TestAppContext) {
    let mut desk = Desk::new(cx);
    desk.open("staging", "order_items");
    desk.select(0, 0);
    desk.press("shift-right");
    desk.press("shift-down");
    desk.press("cmd-c");
    let copied = desk
        .cx
        .update(|cx| cx.read_from_clipboard().and_then(|item| item.text()));
    let copied = copied.unwrap();
    let cells: Vec<Vec<&str>> = copied
        .lines()
        .map(|row| row.split('\t').collect())
        .collect();
    assert_eq!(cells.len(), 2, "{copied}");
    assert_eq!((cells[0].len(), cells[1][0]), (2, "2"));
}
