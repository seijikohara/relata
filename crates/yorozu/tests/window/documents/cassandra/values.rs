//! The values with the types of Cassandra.

use super::*;

/// Opens the rows of one customer, whose first row has a note.
fn open(desk: &mut Desk<'_>) -> TimelineServer {
    let server = desk.open_rows(&table(ORDERS));
    desk.apply_text("condition", "customer = 'a-7'");
    server
}

#[gpui_kit::test]
fn a_field_keeps_the_type_of_the_column(cx: &mut TestAppContext) {
    let mut desk = Desk::new(cx);
    let server = open(&mut desk);
    for (name, text, stored) in [
        (
            "total",
            "12345678901234567890.10",
            "12345678901234567890.10",
        ),
        ("number", "7", "7"),
        ("paid", "false", "false"),
        ("note", "'5'", "\"'5'\""),
    ] {
        desk.edit_document(0, name, text);
        assert_eq!(desk.of_grid(Grid::problem), None, "{name}");
        assert_eq!(desk.document_value(0, name).unwrap().to_text(), stored);
    }
    desk.press("cmd-s");
    desk.click("apply-changes");
    assert_eq!(desk.pending_documents(), None);
    let rows = server.execute(
        "SELECT total, number, paid, note FROM shop.orders_by_customer WHERE customer = 'a-7'",
    );
    let values: Vec<String> = rows[0].iter().map(Data::to_text).collect();
    assert_eq!(values, ["12345678901234567890.10", "7", "false", "\"'5'\""]);

    // The server has no number of the type, so the text stays in the field.
    let whole = "a whole number that fits the type";
    for (name, text, reason) in [
        ("number", "3000000000", whole),
        ("number", "1.5", whole),
        ("paid", "yes", "Write true or false."),
    ] {
        desk.edit_document(0, name, text);
        let problem = desk.of_grid(Grid::problem).unwrap();
        assert!(problem.contains(reason), "{problem}");
        desk.press("escape");
    }
    assert_eq!(desk.pending_documents(), None);
}

#[gpui_kit::test]
fn a_new_row_has_fields_for_its_key(cx: &mut TestAppContext) {
    let mut desk = Desk::new(cx);
    let server = open(&mut desk);
    desk.select_document(0, "number");
    desk.press("cmd-d");
    let last = desk.document_count() - 1;
    desk.edit_document(last, "placed_at", "tomorrow");
    let problem = desk.of_grid(Grid::problem).unwrap();
    assert!(
        problem.contains("Write the value as Timestamp("),
        "{problem}"
    );
    desk.press("escape");
    desk.edit_document(last, "placed_at", "2027-01-01T09:00:00Z");
    assert_eq!(desk.of_grid(Grid::problem), None);
    desk.press("cmd-s");
    desk.click("apply-changes");
    assert_eq!(desk.pending_documents(), None);
    let rows = server.execute(
        "SELECT placed_at FROM shop.orders_by_customer WHERE customer = 'a-7' AND placed_at = \
         '2027-01-01T09:00:00Z'",
    );
    assert_eq!(rows.len(), 1);
    // The newest row is the first one, and its time has the form of the server.
    let time = desk.document_value(0, "placed_at").unwrap().to_text();
    assert_eq!(time, "Timestamp(\"2027-01-01T09:00:00.000Z\")");
}

#[gpui_kit::test]
fn the_order_in_a_text_is_not_a_change(cx: &mut TestAppContext) {
    let mut desk = Desk::new(cx);
    let server = open(&mut desk);
    let key = "customer = 'a-7' AND placed_at = '2027-01-01'";
    server.execute(
        "INSERT INTO shop.orders_by_customer (customer, placed_at, categories, items, number) \
         VALUES ('a-7', '2027-01-01', {'a', 'b'}, {'x': 2, 'y': 1}, 1)",
    );
    desk.press("cmd-r");
    let write = |desk: &mut Desk<'_>, categories: &str| {
        desk.select_document(0, "number");
        desk.click("edit-document");
        desk.write_text(&format!(
            "{{\"number\": 1, \"items\": {{\"y\": 1, \"x\": 2}}, \"categories\": \
             Set({categories}), \"placed_at\": Timestamp(\"2027-01-01\"), \"customer\": \"a-7\"}}"
        ));
        assert!(!desk.has_element("accept-value"));
    };
    write(&mut desk, "[\"b\", \"a\"]");
    assert_eq!(desk.pending_documents(), None);
    write(&mut desk, "[\"c\", \"a\"]");
    desk.press("cmd-s");
    let label = desk.change_label();
    assert!(
        label.ends_with("categories, before: Set([\"a\", \"b\"]), after: Set([\"c\", \"a\"])"),
        "{label}"
    );
    for name in ["items, ", "placed_at, ", "note, "] {
        assert!(!label.contains(name), "{label}");
    }
    desk.click("apply-changes");
    let statement = format!("SELECT categories FROM shop.orders_by_customer WHERE {key}");
    let categories = server.execute(&statement)[0][0].to_text();
    assert_eq!(categories, "Set([\"a\", \"c\"])");

    // An empty set is null.
    write(&mut desk, "[]");
    desk.press("cmd-s");
    desk.click("apply-changes");
    assert_eq!(server.execute(&statement), [[Data::Null]]);
    assert_eq!(desk.document_value(0, "categories"), Some(Data::Null));
}
