//! The structure of a table.

use super::*;

#[gpui_kit::test]
fn voice_over_reads_the_structure_of_a_table(cx: &mut TestAppContext) {
    let mut desk = Desk::new(cx);
    desk.open("staging", "orders");
    desk.select_tab("view", 1);
    let mut tables = desk.names("Table");
    tables.sort();
    let expected = ["Columns", "Indexes", "Referenced by", "References"];
    assert_eq!(tables, expected);
    let texts = desk.names("Label");
    for text in ["customer_id", "integer", "default 'open'", "customers (id)"] {
        assert!(texts.iter().any(|shown| shown == text), "{text}: {texts:?}");
    }
}
