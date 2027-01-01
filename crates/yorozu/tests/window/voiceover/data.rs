//! The pages with data, the editors, and the results.

use std::time::Duration;

use yorozu_core::{Place, PlaceKind};

use super::*;
use crate::demo::stores::{RECOMMENDATIONS, SESSIONS};

/// More time than the app waits before it counts the rows that refer to a row.
const COUNT_TIME: Duration = Duration::from_secs(1);

#[gpui_kit::test]
fn voiceover_reads_the_page_of_a_table(cx: &mut TestAppContext) {
    let mut desk = Desk::new(cx);
    desk.open("staging", "customers");
    desk.select(6, 1);
    desk.cx.executor().advance_clock(COUNT_TIME);
    desk.cx.run_until_parked();
    desk.expect_spoken(&[
        "customers",
        "id, integer",
        "Row",
        "city",
        "Leo Fischer",
        "Referenced by",
        "Show the rows of orders",
        "customer_id, 21 rows",
    ]);
}

#[gpui_kit::test]
fn voiceover_reads_the_two_values_of_a_change(cx: &mut TestAppContext) {
    let mut desk = Desk::new(cx);
    desk.open("staging", "customers");
    desk.edit(6, 3, "Osaka");
    desk.press("cmd-s");
    desk.expect_spoken(&["Update", "id 7", "city, before: Bremen, after: Osaka"]);
}

#[gpui_kit::test]
fn voiceover_reads_the_keys_and_the_problem_of_a_field(cx: &mut TestAppContext) {
    let mut desk = Desk::new(cx);
    let _server = desk.open_sessions();
    desk.open_place(SESSIONS, &Place::new(PlaceKind::KeySpace, ["0"]));
    desk.select_tab("list-view", 1);
    desk.expect_spoken(&["Expires in", "Size", "Collapsed"]);
    desk.click(("key", 0_usize));
    desk.expect_spoken(&["Expanded"]);
    desk.click("new-key");
    let explanation = "The server deletes the key after the time. Without a time, the key stays.";
    desk.expect_spoken(&[explanation]);
    desk.write("\\x");
    desk.expect_spoken(&[
        "\\x is not a byte. Write a byte as \\xff, and a backslash as \\\\.",
        explanation,
    ]);
}

#[gpui_kit::test]
fn voiceover_reads_the_picture_and_the_selected_node(cx: &mut TestAppContext) {
    let mut desk = Desk::new(cx);
    let _server = desk.open_recommendations();
    let text = "MATCH (c:Customer {name: \"Mina Sato\"}) RETURN c";
    let _console = desk.open_console(RECOMMENDATIONS, text);
    desk.press("cmd-enter");
    // The first frame tells the size of the area.
    desk.act(|_, _| {});
    desk.expect_spoken(&["Mina Sato :Customer", "Customer", "Fit"]);
    desk.click(("node", 0_usize));
    desk.expect_spoken(&["Mina Sato", ":Customer"]);
}
