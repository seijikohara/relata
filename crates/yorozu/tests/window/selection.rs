//! The selection after the database accepted new and changed rows. The next command must not
//! concern another row.

use gpui_kit::ClipboardItem;

use super::*;

/// The position of the column "city" in the table of the customers.
const CITY: usize = 3;
/// The position of the column "created_at" in the table of the customers.
const CREATED_AT: usize = 5;
/// The position of the column "quantity" in the table of the products of the orders.
const QUANTITY: usize = 3;

impl Desk<'_> {
    /// Adds a customer without a city. The database chooses a key that is `None`. Returns the
    /// position of the row.
    fn add_customer(&mut self, key: Option<&str>) -> usize {
        self.press("shift-cmd-n");
        self.press("escape");
        let row = self.rows().1.len() - 1;
        if let Some(key) = key {
            self.edit(row, 0, key);
        }
        self.edit(row, 1, "Dune Radio");
        self.edit(row, 2, "dune@example.com");
        self.edit(row, CREATED_AT, "2026-12-01 08:00:00");
        row
    }

    fn apply_changes(&mut self) {
        self.press("cmd-s");
        self.press("enter");
        assert!(!self.has_dialog());
    }

    /// Applies the changes, and stops before the grid has the answer with the new rows.
    fn apply_without_the_rows(&mut self) {
        self.press("cmd-s");
        self.begin(|window, cx| window.press("enter", cx));
        while self.unfinished_work().is_some() {
            assert!(self.cx.executor().tick(), "the database has no answer");
        }
    }

    /// Presses a key without the answers of the databases.
    fn press_without_an_answer(&mut self, key: &str) {
        self.begin(|window, cx| window.press(key, cx));
    }

    /// Returns the positions of the selected rows.
    fn selected_rows(&mut self) -> Vec<usize> {
        let table = self.table();
        self.cx.update(|cx| {
            let selection = table.read(cx).grid().read(cx).selection(cx);
            selection.map(|(rows, _)| rows).unwrap_or_default()
        })
    }

    /// Checks that the keys for the selected row have no effect.
    fn check_that_no_row_has_the_selection(&mut self) {
        assert_eq!(self.selected_rows(), [0_usize; 0]);
        self.press("enter");
        assert_eq!(self.field(), None);
        self.press("cmd-backspace");
        assert_eq!(self.unfinished_work(), None);
    }
}

#[gpui_kit::test]
fn a_new_row_at_the_start_leaves_no_selection(cx: &mut TestAppContext) {
    let mut desk = Desk::new(cx);
    desk.open("staging", "customers");
    let count = desk.rows().1.len() as i128;
    while desk.cell(0, 0) != Value::Integer(count) {
        desk.click_sort(0);
    }
    desk.add_customer(None);
    desk.apply_changes();
    assert_eq!(desk.cell(0, 0), Value::Integer(count + 1));
    desk.check_that_no_row_has_the_selection();
}

#[gpui_kit::test]
fn a_new_row_with_a_small_key_leaves_no_selection(cx: &mut TestAppContext) {
    let mut desk = Desk::new(cx);
    desk.open("staging", "customers");
    desk.add_customer(Some("0"));
    desk.apply_changes();
    assert_eq!(desk.cell(0, 0), Value::Integer(0));
    desk.check_that_no_row_has_the_selection();
}

#[gpui_kit::test]
fn a_new_row_at_the_end_leaves_no_selection(cx: &mut TestAppContext) {
    let mut desk = Desk::new(cx);
    desk.open("staging", "customers");
    let row = desk.add_customer(None);
    desk.apply_changes();
    assert_eq!(desk.cell(row, 1), text("Dune Radio"));
    desk.check_that_no_row_has_the_selection();
}

#[gpui_kit::test]
fn a_selection_that_ends_at_a_new_row_disappears(cx: &mut TestAppContext) {
    let mut desk = Desk::new(cx);
    desk.open("staging", "customers");
    let row = desk.add_customer(Some("0"));
    desk.select(row - 1, CITY);
    desk.press("shift-down");
    assert_eq!(desk.selected_rows(), [row - 1, row]);
    desk.apply_changes();
    desk.check_that_no_row_has_the_selection();
}

#[gpui_kit::test]
fn a_selection_that_ends_at_an_existing_row_keeps_only_that_row(cx: &mut TestAppContext) {
    // The new row is before or after all other rows.
    for key in [Some("0"), None] {
        let mut desk = Desk::new(cx);
        desk.open("staging", "customers");
        let row = desk.add_customer(key);
        let existing = desk.cell(row - 1, 0);
        desk.select(row, CITY);
        desk.press("shift-up");
        assert_eq!(desk.selected_rows(), [row - 1, row]);
        desk.apply_changes();
        let selected = desk.selected_rows();
        assert_eq!(selected.len(), 1, "{key:?}: {selected:?}");
        assert_eq!(desk.cell(selected[0], 0), existing);
        desk.press("cmd-backspace");
        let statements = desk.statements();
        assert_eq!(statements.len(), 1, "{statements:?}");
        let deletion = format!(r#"DELETE FROM "main"."customers" WHERE "id" = {existing} "#);
        assert!(statements[0].starts_with(&deletion), "{statements:?}");
    }
}

#[gpui_kit::test]
fn the_keys_before_the_new_rows_arrive_concern_no_other_row(cx: &mut TestAppContext) {
    for key in ["cmd-backspace", "enter", "cmd-v", "alt-cmd-backspace"] {
        let mut desk = Desk::new(cx);
        desk.open("staging", "customers");
        desk.add_customer(Some("0"));
        desk.cx
            .update(|cx| cx.write_to_clipboard(ClipboardItem::new_string("Osaka".to_owned())));
        desk.apply_without_the_rows();
        desk.press_without_an_answer(key);
        assert_eq!(desk.unfinished_work(), None, "{key}");
        assert_eq!(desk.field(), None, "{key}");
        desk.finish();
        assert_eq!(desk.cell(0, 0), Value::Integer(0));
        desk.check_that_no_row_has_the_selection();
    }
}

#[gpui_kit::test]
fn a_copy_before_the_new_rows_arrive_has_the_visible_row(cx: &mut TestAppContext) {
    let mut desk = Desk::new(cx);
    desk.open("staging", "customers");
    let row = desk.add_customer(Some("0"));
    desk.select(row, 1);
    desk.apply_without_the_rows();
    desk.press_without_an_answer("cmd-c");
    assert_eq!(desk.clipboard().as_deref(), Some("Dune Radio"));
}

#[gpui_kit::test]
fn a_deletion_before_the_new_rows_arrive_concerns_only_the_existing_row(cx: &mut TestAppContext) {
    let mut desk = Desk::new(cx);
    desk.open("staging", "customers");
    let row = desk.add_customer(Some("0"));
    let existing = desk.cell(row - 1, 0);
    desk.select(row - 1, CITY);
    desk.press("shift-down");
    desk.apply_without_the_rows();
    desk.press_without_an_answer("cmd-backspace");
    desk.finish();
    let selected = desk.selected_rows();
    assert_eq!(selected.len(), 1, "{selected:?}");
    assert_eq!(desk.cell(selected[0], 0), existing);
    let statements = desk.statements();
    assert_eq!(statements.len(), 1, "{statements:?}");
    let deletion = format!(r#"DELETE FROM "main"."customers" WHERE "id" = {existing} "#);
    assert!(statements[0].starts_with(&deletion), "{statements:?}");
}

#[gpui_kit::test]
fn a_duplicate_before_the_new_rows_arrive_keeps_the_selection(cx: &mut TestAppContext) {
    let mut desk = Desk::new(cx);
    desk.open("staging", "customers");
    let row = desk.add_customer(Some("0"));
    desk.apply_without_the_rows();
    desk.press_without_an_answer("cmd-d");
    assert_eq!(desk.selected_rows(), [row]);
    // Another user adds a row before the answer.
    desk.stored(
        "staging",
        "INSERT INTO customers VALUES (-1, 'Zero', 'zero@example.com', NULL, NULL, '2026-01-01')",
    );
    desk.finish();
    let last = desk.rows().1.len() - 1;
    assert_eq!(desk.selected_rows(), [last]);
    desk.press("cmd-backspace");
    assert_eq!(desk.unfinished_work(), None);
}

#[gpui_kit::test]
fn a_row_with_a_new_key_keeps_the_selection(cx: &mut TestAppContext) {
    let mut desk = Desk::new(cx);
    desk.open("staging", "order_items");
    assert_eq!(desk.cell(1, 0), Value::Integer(2));
    // Another row gets the old key in the same step.
    desk.edit(1, 0, "-5");
    desk.edit(2, 0, "2");
    desk.select(1, QUANTITY);
    desk.apply_changes();
    assert_eq!(desk.selected_rows(), [0]);
    assert_eq!(desk.cell(0, 0), Value::Integer(-5));
    desk.press("cmd-backspace");
    let statements = desk.statements();
    assert_eq!(statements.len(), 1, "{statements:?}");
    let deletion = r#"DELETE FROM "main"."order_items" WHERE "id" = -5 "#;
    assert!(statements[0].starts_with(deletion), "{statements:?}");
}

#[gpui_kit::test]
fn a_deletion_before_the_changed_row_arrives_succeeds(cx: &mut TestAppContext) {
    let mut desk = Desk::new(cx);
    desk.open("staging", "order_items");
    desk.edit(4, QUANTITY, "77");
    desk.select(4, QUANTITY);
    desk.apply_without_the_rows();
    desk.press_without_an_answer("cmd-backspace");
    desk.finish();
    // The statement compares all values, because another user can have changed the row.
    desk.apply_changes();
    let count = desk.stored("staging", "SELECT count(*) FROM order_items WHERE id = 5");
    assert_eq!(count, Value::Integer(0));
}
