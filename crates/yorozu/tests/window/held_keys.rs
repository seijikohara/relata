//! The keys that the user holds.

use yorozu_core::{Place, PlaceKind};

use super::{demo::stores::CATALOG, *};

const CITY: usize = 3;
const COUNT: &str = "SELECT COUNT(*) FROM search_terms";
const INSERT: &str = "INSERT INTO search_terms (term, hits) VALUES ('tea', 1)";

fn text_of(desk: &mut Desk<'_>, sql: &Entity<SqlTab>) -> String {
    let text = desk.cx.update(|cx| sql.read(cx).editor().read(cx).value());
    text.to_string()
}

#[gpui_kit::test]
fn a_held_key_repeats_in_its_field(cx: &mut TestAppContext) {
    let mut desk = Desk::new(cx);
    let sql = desk.open_sql("staging", "");
    desk.hold("a");
    assert_eq!(text_of(&mut desk, &sql), "aaa");
    desk.hold("enter");
    assert_eq!(text_of(&mut desk, &sql), "aaa\n\n\n\n");
    desk.hold("backspace");
    desk.hold("space");
    assert_eq!(text_of(&mut desk, &sql), "aaa   ");
}

#[gpui_kit::test]
fn a_held_arrow_moves_through_the_window(cx: &mut TestAppContext) {
    let mut desk = Desk::new(cx);
    desk.open("staging", "customers");
    desk.select(0, 1);
    desk.hold("down");
    desk.press("enter");
    assert_eq!(desk.field(), Some((4, 1)));
    // The key Tab accepts the value, and opens the next field.
    desk.hold("tab");
    assert_eq!(desk.field(), Some((4, 5)));
}

#[gpui_kit::test]
fn a_held_return_opens_a_field_once(cx: &mut TestAppContext) {
    let mut desk = Desk::new(cx);
    desk.open("staging", "customers");
    for _ in 0..2 {
        desk.select(2, CITY);
        desk.hold("enter");
        assert_eq!(desk.field(), Some((2, CITY)));
        desk.press("escape");
    }
    // The next press accepts the value.
    desk.press("enter");
    desk.hold("enter");
    assert_eq!(desk.field(), None);
}

#[gpui_kit::test]
fn a_held_command_runs_a_statement_once(cx: &mut TestAppContext) {
    let mut desk = Desk::new(cx);
    desk.open_sql("staging", INSERT);
    let Value::Integer(before) = desk.stored("staging", COUNT) else {
        panic!("the statement counts no rows");
    };
    for keys in ["cmd-enter", "shift-cmd-enter"] {
        desk.hold(keys);
    }
    assert_eq!(desk.stored("staging", COUNT), Value::Integer(before + 2));
}

#[gpui_kit::test]
fn a_held_return_presses_a_button_once(cx: &mut TestAppContext) {
    let mut desk = Desk::new(cx);
    desk.open_sql("staging", "SELECT 7");
    desk.press("cmd-enter");
    desk.press("cmd-,");
    desk.select_page(1);
    desk.focus_on("clear-history");
    desk.hold("enter");
    // The question is open, and nobody answered it.
    assert!(desk.has("perform"));
    desk.press("escape");
    assert_eq!(desk.label("clear-history").as_deref(), Some("Clear…"));
}

#[gpui_kit::test]
fn a_held_return_confirms_no_question(cx: &mut TestAppContext) {
    let mut desk = Desk::new(cx);
    desk.open("staging", "customers");
    desk.edit(6, CITY, "Osaka");
    // The button for the changes has the first focus.
    desk.press("cmd-s");
    for key in ["enter", "space"] {
        desk.repeat(key);
        assert!(desk.has("apply-changes"));
        assert!(desk.unfinished_work().is_some());
    }
}

#[gpui_kit::test]
fn a_held_shortcut_writes_no_text(cx: &mut TestAppContext) {
    let mut desk = Desk::new(cx);
    desk.open("staging", "customers");
    // The user can release the Command key before the letter.
    for (shortcut, letter) in [
        ("cmd-k", "k"),
        ("cmd-n", "n"),
        ("cmd-y", "y"),
        ("cmd-,", ","),
        ("alt-cmd-f", "f"),
        ("cmd-f", "f"),
        // The field has the focus already.
        ("cmd-f", "f"),
        ("cmd-t", "t"),
    ] {
        desk.hold(shortcut);
        let before = desk.focused_text();
        assert!(before.is_some(), "{shortcut} opens no field");
        desk.repeat(letter);
        assert_eq!(desk.focused_text(), before, "{shortcut}");
        if desk.has_dialog() {
            desk.press("escape");
        }
        assert!(!desk.has_dialog(), "{shortcut}");
    }
}

#[gpui_kit::test]
fn a_held_shortcut_opens_and_closes_one_tab(cx: &mut TestAppContext) {
    let mut desk = Desk::new(cx);
    desk.open("staging", "customers");
    desk.open("staging", "orders");
    desk.hold("cmd-t");
    assert_eq!(desk.tabs(), 3);
    desk.hold("cmd-w");
    assert_eq!(desk.tabs(), 2);
    desk.hold("cmd-w");
    assert_eq!(desk.tabs(), 1);
}

#[gpui_kit::test]
fn a_held_command_for_the_rows_keeps_the_next_text(cx: &mut TestAppContext) {
    let mut desk = Desk::new(cx);
    let sql = desk.open_sql("staging", "SELECT 7");
    desk.open("staging", "customers");
    desk.select(0, 0);
    // The key belongs to the table. Another tab appears while the user holds it.
    desk.act(|window, cx| window.key_down("cmd-backspace", false, cx));
    desk.press("cmd-1");
    desk.repeat("cmd-backspace");
    desk.repeat("backspace");
    assert_eq!(text_of(&mut desk, &sql), "SELECT 7");
}

#[gpui_kit::test]
fn a_held_command_changes_the_rows_once(cx: &mut TestAppContext) {
    let mut desk = Desk::new(cx);
    desk.open("staging", "customers");
    desk.select(2, CITY);
    // A second operation would keep the row.
    desk.hold("cmd-backspace");
    let work = desk.unfinished_work().unwrap_or_default();
    assert!(work.contains("1 deleted"), "{work}");
    // The key for the last step repeats, because it moves through the steps.
    desk.edit(3, CITY, "Osaka");
    desk.hold("cmd-z");
    assert_eq!(desk.unfinished_work(), None);
}

#[gpui_kit::test]
fn a_held_command_runs_a_command_of_a_console_once(cx: &mut TestAppContext) {
    let mut desk = Desk::new(cx);
    let server = desk.open_catalog();
    let place = Place::new(PlaceKind::Collection, ["shop", "products"]);
    let before = server.documents_of(&place).len();
    desk.open_console(CATALOG, "db.products.insertOne({ name: 'tea' })");
    // The server answers before the first repetition.
    for (index, keys) in ["cmd-enter", "shift-cmd-enter"].into_iter().enumerate() {
        desk.hold(keys);
        assert_eq!(server.documents_of(&place).len(), before + index + 1);
    }
}

#[gpui_kit::test]
fn a_held_return_imports_and_applies_once(cx: &mut TestAppContext) {
    let mut desk = Desk::new(cx);
    desk.open("staging", "products");
    let before = desk.rows().1.len();
    desk.import("name,price,stock\nTea,1.00,1\n");
    desk.focus_on("perform-import");
    desk.hold("enter");
    assert!(!desk.has_dialog());
    let work = desk.unfinished_work().unwrap_or_default();
    assert!(work.contains("1 added"), "{work}");
    assert_eq!(desk.field(), None);

    // The button for the changes has the first focus.
    desk.press("cmd-s");
    desk.hold("enter");
    assert!(!desk.has_dialog());
    assert_eq!(desk.unfinished_work(), None);
    assert_eq!(desk.field(), None);
    let after = i128::try_from(before + 1).unwrap();
    let count = desk.stored("staging", "SELECT COUNT(*) FROM products");
    assert_eq!(count, Value::Integer(after));
}

#[gpui_kit::test]
fn a_held_return_exports_once(cx: &mut TestAppContext) {
    let mut desk = Desk::new(cx);
    desk.open("staging", "customers");
    desk.press("shift-cmd-e");
    desk.focus_on("export-file");
    desk.hold("enter");
    let path = desk.folder.path().join("customers.csv");
    desk.cx.simulate_new_path_selection(|_| Some(path.clone()));
    desk.act(|_, _| {});
    assert!(path.exists());
    // The panel of macOS does not open again.
    assert!(!desk.cx.did_prompt_for_new_path());
    assert!(!desk.has_dialog());
}
