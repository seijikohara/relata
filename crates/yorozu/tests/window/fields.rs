//! The field that changes a value, while the rows around it change.

use yorozu_core::{Comparison, Condition, Filter, Test};

use super::*;

/// The position of the column "city" in the table of the customers.
const CITY: usize = 3;
/// Adds a row that moves all other rows down.
const INSERT_FIRST: &str =
    "INSERT INTO customers VALUES (0, 'Zero', 'zero@example.com', NULL, NULL, '2026-01-01')";
/// The position of the column "note" in the table of the orders.
const NOTE: usize = 4;
/// The statement for the row with the key 7, whose city is "Bremen".
const OSAKA: &str = r#"UPDATE "main"."customers" SET "city" = 'Osaka' WHERE "id" = 7 AND "city" = 'Bremen' COLLATE BINARY"#;

impl Desk<'_> {
    /// Opens the field of a cell, and replaces its text without an end.
    fn type_into(&mut self, row: usize, column: usize, text: &str) {
        self.select(row, column);
        self.press("enter");
        self.press("cmd-a");
        self.write(text);
    }

    /// Applies the changes, and returns a value of the table afterward.
    fn apply(&mut self, sql: &str) -> Value {
        self.press("cmd-s");
        self.click("apply-changes");
        assert_eq!(self.unfinished_work(), None);
        self.stored("staging", sql)
    }

    /// Lists the keys of the customers with a city.
    fn customers_in(&mut self, city: &str) -> Value {
        let sql = format!("SELECT group_concat(id) FROM customers WHERE city = '{city}'");
        self.stored("staging", &sql)
    }
}

/// Selects the customers in a city.
fn lives_in(city: &str) -> Filter {
    Filter {
        conditions: vec![Condition {
            column: "city".to_owned(),
            test: Test::Compare(Comparison::Equal, text(city)),
        }],
        sql: None,
    }
}

#[gpui_kit::test]
fn another_order_accepts_the_field_for_its_own_row(cx: &mut TestAppContext) {
    let mut desk = Desk::new(cx);
    desk.open("staging", "customers");
    desk.type_into(6, CITY, "Osaka");
    desk.click_sort(1);
    assert_eq!(desk.field(), None);
    assert_ne!(desk.cell(6, 0), Value::Integer(7), "the order is the same");
    assert_eq!(desk.statements(), [OSAKA]);
    desk.press("enter");
    desk.press("enter");
    assert_eq!(desk.statements(), [OSAKA]);
    desk.apply("SELECT 1");
    assert_eq!(desk.customers_in("Osaka"), text("7"));
}

#[gpui_kit::test]
fn an_unchanged_field_closes_without_a_change(cx: &mut TestAppContext) {
    let mut desk = Desk::new(cx);
    desk.open("staging", "customers");
    desk.select(6, CITY);
    desk.press("enter");
    assert_eq!(desk.field(), Some((6, CITY)));
    desk.click_sort(1);
    assert_eq!(desk.field(), None);
    desk.press("enter");
    desk.press("cmd-r");
    assert_eq!(desk.field(), None);
    assert_eq!(desk.unfinished_work(), None);
}

#[gpui_kit::test]
fn the_text_of_an_open_field_is_unfinished_work(cx: &mut TestAppContext) {
    let mut desk = Desk::new(cx);
    desk.open("staging", "customers");
    desk.type_into(6, CITY, "Osaka");
    let work = desk.unfinished_work().unwrap();
    assert!(work.contains("customers is not a change yet"), "{work}");
    desk.press("cmd-a");
    desk.write("Bremen");
    assert_eq!(desk.unfinished_work(), None);
    desk.press("escape");
    assert_eq!(desk.unfinished_work(), None);
}

#[gpui_kit::test]
fn a_refresh_accepts_the_field_for_its_own_row(cx: &mut TestAppContext) {
    let mut desk = Desk::new(cx);
    desk.open("staging", "customers");
    desk.type_into(6, CITY, "Osaka");
    desk.stored("staging", INSERT_FIRST);
    desk.press("cmd-r");
    assert_eq!(desk.cell(7, 0), Value::Integer(7));
    assert_eq!(desk.statements(), [OSAKA]);
}

#[gpui_kit::test]
fn a_condition_accepts_the_field_for_its_own_row(cx: &mut TestAppContext) {
    let mut desk = Desk::new(cx);
    desk.open("staging", "customers");
    desk.type_into(6, CITY, "Osaka");
    let table = desk.table();
    desk.act(|window, cx| {
        table.update(cx, |table, cx| {
            table.set_filter(lives_in("Kyoto"), window, cx);
        });
    });
    assert_eq!(desk.rows().1.len(), 11);
    desk.press("enter");
    assert_eq!(desk.statements(), [OSAKA]);
}

#[gpui_kit::test]
fn another_table_does_not_get_the_text_of_the_field(cx: &mut TestAppContext) {
    let mut desk = Desk::new(cx);
    desk.open("staging", "customers");
    desk.type_into(6, 1, "Leo Marten");
    let table = desk.table();
    desk.act(|window, cx| {
        table.update(cx, |table, cx| table.follow_referrer("orders", window, cx));
    });
    assert_eq!(desk.rows().0, "orders");
    assert_eq!(desk.field(), None);
    desk.press("cmd-up");
    let update = r#"UPDATE "main"."customers" SET "name" = 'Leo Marten' WHERE "id" = 7 AND "name" = 'Leo Fischer' COLLATE BINARY"#;
    assert_eq!(desk.statements(), [update]);
}

#[gpui_kit::test]
fn a_field_that_opens_during_the_reading_follows_its_row(cx: &mut TestAppContext) {
    let mut desk = Desk::new(cx);
    desk.open("staging", "customers");
    desk.stored("staging", INSERT_FIRST);
    desk.select(6, CITY);
    // The rows arrive after all of these steps.
    desk.act(|window, cx| {
        window.press("cmd-r", cx);
        window.press("enter", cx);
        window.press("cmd-a", cx);
        window.input("Osa", cx);
    });
    assert_eq!(desk.field(), Some((7, CITY)));
    desk.write("ka");
    desk.press("enter");
    assert_eq!(desk.statements(), [OSAKA]);
}

#[gpui_kit::test]
fn the_field_of_a_new_row_follows_it_behind_the_next_page(cx: &mut TestAppContext) {
    let mut desk = Desk::new(cx);
    desk.cx
        .update(|cx| Settings::update(cx, |values| values.page_size = 200));
    desk.open("staging", "orders");
    desk.press("shift-cmd-n");
    desk.write("7");
    assert_eq!(desk.field(), Some((200, 1)));
    desk.click("load-more");
    assert_eq!(desk.rows().1.len(), 401);
    assert_eq!(desk.field(), Some((400, 1)));
    desk.press("enter");
    assert_eq!(desk.cell(400, 1), Value::Integer(7));
    assert_eq!(desk.statements().len(), 1);
}

#[gpui_kit::test]
fn a_wrong_text_keeps_the_rows_and_their_order(cx: &mut TestAppContext) {
    let mut desk = Desk::new(cx);
    desk.open("staging", "orders");
    let rows = desk.rows();
    desk.type_into(2, 1, "many");
    desk.click_sort(5);
    desk.press("cmd-r");
    let table = desk.table();
    desk.act(|window, cx| {
        table.update(cx, |table, cx| {
            table.set_filter(lives_in("Kyoto"), window, cx);
        });
    });
    assert_eq!(desk.rows(), rows);
    assert_eq!(desk.field(), Some((2, 1)));
    // The field has the focus again.
    desk.press("escape");
    assert_eq!(desk.field(), None);
    assert_eq!(desk.unfinished_work(), None);
    desk.click_sort(5);
    assert_ne!(desk.rows(), rows);
}

#[gpui_kit::test]
fn the_review_contains_the_text_of_the_field(cx: &mut TestAppContext) {
    let mut desk = Desk::new(cx);
    desk.open("staging", "customers");
    desk.edit(5, CITY, "Osaka");
    desk.type_into(6, CITY, "Osaka");
    desk.apply("SELECT 1");
    assert_eq!(desk.customers_in("Osaka"), text("6,7"));
    assert_eq!(desk.field(), None);
}

/// A note with several lines, the line end of Windows, and a tab.
const LINES: &str = "'first' || char(10) || 'second' || char(13, 10) || char(9) || 'third'";
/// The statement that returns [`LINES`] without the invisible characters.
const VISIBLE: &str = "SELECT replace(replace(replace(note, char(10), 'N'), char(13), 'R'), \
                       char(9), 'T') FROM orders WHERE id = 1003";

/// Opens the orders. The third one has a note with several lines.
fn open_lines<'a>(cx: &'a mut TestAppContext) -> Desk<'a> {
    let mut desk = Desk::new(cx);
    let update = format!("UPDATE orders SET note = {LINES} WHERE id = 1003");
    // The first table opens the connection.
    desk.open("staging", "customers");
    desk.stored("staging", &update);
    desk.open("staging", "orders");
    desk
}

#[gpui_kit::test]
fn a_value_with_several_lines_survives_a_visit(cx: &mut TestAppContext) {
    let mut desk = open_lines(cx);
    // Each of these ways accepts or closes an unchanged field.
    for keys in [["escape"], ["cmd-enter"], ["tab"], ["shift-tab"]] {
        desk.select(2, NOTE);
        desk.press("enter");
        assert_eq!(desk.field(), Some((2, NOTE)));
        for key in keys {
            desk.press(key);
        }
        assert_ne!(desk.field(), Some((2, NOTE)));
        desk.press("escape");
        assert_eq!(desk.unfinished_work(), None);
    }
    desk.select(2, NOTE);
    desk.press("enter");
    desk.click("accept-lines");
    desk.press("enter");
    desk.click("cancel-lines");
    desk.press("enter");
    desk.select(4, NOTE);
    assert_eq!(desk.field(), None);
    assert_eq!(desk.unfinished_work(), None);
}

#[gpui_kit::test]
fn a_changed_value_keeps_its_lines(cx: &mut TestAppContext) {
    let mut desk = open_lines(cx);
    desk.cx
        .update(|cx| Settings::update(cx, |values| values.shows_inspector = false));
    desk.select(2, NOTE);
    desk.press("enter");
    desk.press("cmd-down");
    desk.write("!");
    desk.press("enter");
    desk.write("fourth");
    desk.press("cmd-enter");
    assert_eq!(desk.field(), None);
    let note = "first\nsecond\r\n\tthird!\nfourth";
    assert_eq!(desk.cell(2, NOTE), text(note));
    let statements = desk.statements();
    assert_eq!(statements.len(), 1, "{statements:?}");
    assert!(
        statements[0].contains(r#"WHERE "id" = 1003 "#),
        "{statements:?}"
    );
    assert_eq!(desk.apply(VISIBLE), text("firstNsecondRNTthird!Nfourth"));
}

#[gpui_kit::test]
fn a_field_with_several_lines_follows_the_same_rules(cx: &mut TestAppContext) {
    let mut desk = open_lines(cx);
    desk.type_into(2, NOTE, "one line");
    desk.click_sort(5);
    assert_eq!(desk.field(), None);
    let statements = desk.statements();
    assert_eq!(statements.len(), 1, "{statements:?}");
    assert!(statements[0].starts_with(r#"UPDATE "main"."orders" SET "note" = 'one line'"#));
    assert!(
        statements[0].contains(r#"WHERE "id" = 1003 "#),
        "{statements:?}"
    );
    assert_eq!(desk.apply(VISIBLE), text("one line"));
}

#[gpui_kit::test]
fn the_selection_stays_at_its_row_after_a_refresh(cx: &mut TestAppContext) {
    let mut desk = Desk::new(cx);
    desk.open("staging", "customers");
    desk.select(6, CITY);
    desk.stored("staging", INSERT_FIRST);
    desk.press("cmd-r");
    let table = desk.table();
    let selection = move |desk: &mut Desk<'_>| {
        desk.cx
            .update(|cx| table.read(cx).grid().read(cx).selected_cell(cx))
    };
    assert_eq!(selection(&mut desk), Some((7, CITY)));

    // Without the row, the next command concerns no other row.
    desk.select(0, CITY);
    desk.stored("staging", "DELETE FROM customers WHERE id = 0");
    desk.press("cmd-r");
    assert_eq!(selection(&mut desk), None);
    desk.press("cmd-backspace");
    assert_eq!(desk.unfinished_work(), None);
}

#[gpui_kit::test]
fn a_larger_selection_ends_after_its_rows_moved(cx: &mut TestAppContext) {
    let mut desk = Desk::new(cx);
    desk.open("staging", "customers");
    desk.select(4, 0);
    desk.press("shift-down");
    let table = desk.table();
    let rows = move |desk: &mut Desk<'_>| {
        desk.cx.update(|cx| {
            let selection = table.read(cx).grid().read(cx).selection(cx);
            selection.map(|(rows, _)| rows)
        })
    };
    desk.press("cmd-r");
    assert_eq!(rows(&mut desk), Some(vec![4, 5]));
    desk.stored("staging", INSERT_FIRST);
    desk.press("cmd-r");
    assert_eq!(rows(&mut desk), Some(vec![6]));
}

#[gpui_kit::test]
fn the_selection_stays_at_its_new_row_after_more_rows(cx: &mut TestAppContext) {
    let mut desk = Desk::new(cx);
    desk.open("staging", "orders");
    let count = desk.rows().1.len();
    desk.press("shift-cmd-n");
    desk.press("escape");
    desk.select(count, 1);
    desk.click("load-more");
    assert!(desk.rows().1.len() > count + 1);
    let table = desk.table();
    let last = desk.rows().1.len() - 1;
    let selected = desk
        .cx
        .update(|cx| table.read(cx).grid().read(cx).selected_cell(cx));
    assert_eq!(selected, Some((last, 1)));
}
