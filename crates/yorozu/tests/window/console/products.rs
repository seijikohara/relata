//! The words of each product for the results and the questions.

use super::*;
use crate::demo::stores::{ARCHIVE, TIMELINE};

#[gpui_kit::test]
fn a_result_has_the_words_of_its_product(cx: &mut TestAppContext) {
    let mut desk = Desk::new(cx);
    desk.cx
        .update(|cx| Settings::update(cx, |values| values.result_limit = 200));
    desk.open_archive();
    desk.open_catalog();
    for (connection, text, noun) in [
        (ARCHIVE, "SELECT * FROM \"orders\"", "items"),
        (CATALOG, "db.orders.find({})", "documents"),
    ] {
        let console = desk.open_console(connection, text);
        desk.press("cmd-enter");
        let note = desk.cx.update(|cx| console.read(cx).note());
        let expected = format!("Yorozu shows the first 200 {noun}. Raise the limit to read more.");
        assert_eq!(note, Some(expected));
    }
}

#[gpui_kit::test]
fn a_result_without_content_has_the_words_of_its_product(cx: &mut TestAppContext) {
    let mut desk = Desk::new(cx);
    desk.open_archive();
    desk.open_catalog();
    for (connection, text, title) in [
        (
            ARCHIVE,
            "SELECT * FROM \"orders\" WHERE \"customer\" = 'nobody'",
            "The command returned no items",
        ),
        (
            CATALOG,
            "db.orders.find({ status: 'unknown' })",
            "The command returned no documents",
        ),
    ] {
        desk.open_console(connection, text);
        desk.press("cmd-enter");
        assert!(desk.has(title), "{title}");
    }
}

#[gpui_kit::test]
fn a_question_names_the_selected_keyspace(cx: &mut TestAppContext) {
    let mut desk = Desk::new(cx);
    desk.open_timeline();
    let console = desk.open_console(
        TIMELINE,
        "DELETE FROM shop.orders_by_customer WHERE customer = 'a-42'",
    );
    desk.press("cmd-enter");
    let question = desk.cx.update(|cx| console.read(cx).question());
    assert_eq!(question.len(), 2, "{question:?}");
    assert_eq!(question[1], "The selected keyspace is shop.");
}
