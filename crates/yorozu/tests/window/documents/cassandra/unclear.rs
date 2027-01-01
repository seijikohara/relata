//! The changes after an answer without a clear end.

use super::*;

const NEW_KEY: &str = "6774a1c0-0000-4000-8000-000000000000";

fn lost() -> Error {
    Error::ConnectionLost("The server closed the connection.".to_owned())
}

impl Desk<'_> {
    /// Sends the changes of the rows. The server performs the statements, and does not answer.
    fn lose_the_rows(&mut self, server: &TimelineServer, statements: &[String]) {
        self.press("cmd-s");
        server.fail_next(Request::Apply, lost());
        for statement in statements {
            server.execute(statement);
        }
        self.click("apply-changes");
        self.click("close-changes");
    }
}

#[gpui_kit::test]
fn the_rows_tell_which_changes_the_server_has(cx: &mut TestAppContext) {
    let mut desk = Desk::new(cx);
    let server = desk.open_rows(&table(ORDERS));
    desk.apply_text("condition", "customer = 'a-7'");
    let count = desk.document_count();
    let key = |desk: &mut Desk<'_>, row| {
        let time = desk.document_value(row, "placed_at").unwrap().to_text();
        let time = time.replace("Timestamp(\"", "'").replace("\")", "'");
        format!("customer = 'a-7' AND placed_at = {time}")
    };
    let first = key(&mut desk, 0);
    desk.edit_document(0, "status", "lost");
    desk.edit_document(1, "status", "lost");
    desk.click("add-document");
    desk.write_text(
        r#"{"customer": "a-7", "placed_at": Timestamp("2027-01-01"), "note": null,
            "categories": Set(["b", "a"]), "items": {"y": 1, "x": 2}, "number": 1}"#,
    );
    desk.lose_the_rows(
        &server,
        &[
            format!("UPDATE shop.orders_by_customer SET status = 'lost' WHERE {first}"),
            // The server sorts the parts of a set and of a map.
            "INSERT INTO shop.orders_by_customer (customer, placed_at, categories, items, \
             number) VALUES ('a-7', '2027-01-01', {'a', 'b'}, {'x': 2, 'y': 1}, 1)"
                .to_owned(),
        ],
    );
    assert_eq!(desk.document_count(), count + 1);
    assert_eq!(
        desk.pending_documents().unwrap(),
        "1 change in orders_by_customer: 1 updated"
    );
    // The server can still perform the second statement.
    assert!(desk.is_unclear());
    assert_eq!(desk.notice_count(), 1);
    desk.press("cmd-s");
    desk.click("apply-changes");
    assert_eq!(desk.pending_documents(), None);
    let found = server.execute(
        "SELECT * FROM shop.orders_by_customer WHERE customer = 'a-7' AND status = 'lost' ALLOW \
         FILTERING",
    );
    assert_eq!(found.len(), 2);
}

#[gpui_kit::test]
fn a_time_has_several_texts(cx: &mut TestAppContext) {
    let mut desk = Desk::new(cx);
    let server = desk.open_rows(&table(CUSTOMERS));
    let id = desk.document_value(0, "id").unwrap().to_text();
    let id = id.replace("UUID(\"", "").replace("\")", "");
    desk.edit_document(0, "created_at", "2027-01-01T09:00:00Z");
    desk.lose_the_rows(
        &server,
        &[format!(
            "UPDATE shop.customers SET created_at = '2027-01-01T09:00:00Z' WHERE id = {id}"
        )],
    );
    assert_eq!(desk.pending_documents(), None);
    let time = desk.document_value(0, "created_at").unwrap().to_text();
    assert_eq!(time, "Timestamp(\"2027-01-01T09:00:00.000Z\")");
}

#[gpui_kit::test]
fn a_new_row_has_the_static_values_of_its_partition(cx: &mut TestAppContext) {
    let mut desk = Desk::new(cx);
    let server = desk.open_timeline();
    server.add_shelves();
    desk.open_place(TIMELINE, &table("shelves"));
    for number in [2, 3] {
        desk.click("add-document");
        desk.write_text(&format!(
            "{{\"store\": \"west\", \"number\": {number}, \"category\": \"Books\"}}"
        ));
    }
    let insert = |number, category| {
        format!(
            "INSERT INTO shop.shelves (store, number, city, category) VALUES ('west', {number}, \
             'Osaka', '{category}')"
        )
    };
    desk.lose_the_rows(&server, &[insert(2, "Books"), insert(3, "Maps")]);
    // The user did not write the city. Another user added the second row.
    assert_eq!(
        desk.pending_documents().unwrap(),
        "1 change in shelves: 1 added"
    );
    assert!(desk.is_unclear());
    let row = desk.row_with("number", |number| *number == Data::integer(2));
    assert_eq!(desk.document_value(row, "city"), Some(Data::text("Osaka")));
}

/// Edits the category of a new row during the check of an unclear end. The server has the row
/// with the static value of its partition.
fn edit_a_new_row(cx: &mut TestAppContext, edit: impl FnOnce(&mut Desk<'_>)) {
    let mut desk = Desk::new(cx);
    let server = desk.open_timeline();
    server.add_shelves();
    desk.open_place(TIMELINE, &table("shelves"));
    desk.click("add-document");
    desk.write_text(r#"{"store": "west", "number": 2, "category": "Books"}"#);
    server.fail_next(Request::Read, lost());
    desk.lose_the_rows(
        &server,
        &[
            "INSERT INTO shop.shelves (store, number, city, category) VALUES ('west', 2, 'Osaka', \
           'Books')"
                .to_owned(),
        ],
    );
    assert!(desk.is_unclear());
    let row = desk.row_with("number", |number| *number == Data::integer(2));
    desk.select_document(row, "category");
    edit(&mut desk);
    desk.press("cmd-s");
    let label = desk.change_label();
    assert!(!label.contains("city"), "{label}");
    desk.click("apply-changes");
    assert_eq!(desk.pending_documents(), None);
    let rows = server.execute("SELECT city, category FROM shop.shelves WHERE store = 'west'");
    let [city, maps] = ["Osaka", "Maps"].map(Data::text);
    assert_eq!(rows, [[city.clone(), Data::text("Books")], [city, maps]]);
}

#[gpui_kit::test]
fn a_field_of_a_new_row_keeps_the_static_values(cx: &mut TestAppContext) {
    edit_a_new_row(cx, |desk| {
        desk.type_during_the_reading("Maps");
        assert_eq!(desk.pending_documents(), None);
        desk.press("enter");
        // The table still shows the value of the partition.
        let row = desk.row_with("number", |number| *number == Data::integer(2));
        assert_eq!(desk.document_value(row, "city"), Some(Data::text("Osaka")));
    });
}

#[gpui_kit::test]
fn the_text_of_a_new_row_keeps_the_static_values(cx: &mut TestAppContext) {
    edit_a_new_row(cx, |desk| {
        desk.during_the_reading(&[&|window, cx| window.click("edit-document", cx)]);
        assert_eq!(desk.pending_documents(), None);
        desk.end_notices();
        desk.write_text(r#"{"store": "west", "number": 2, "category": "Maps"}"#);
        // Nobody else changed the row.
        assert_eq!(desk.notice_count(), 0);
    });
}

#[gpui_kit::test]
fn a_missing_row_proves_nothing(cx: &mut TestAppContext) {
    let mut desk = Desk::new(cx);
    let server = desk.open_rows(&table(CUSTOMERS));
    desk.click("add-document");
    desk.write_text(&format!(
        "{{\"id\": UUID(\"{NEW_KEY}\"), \"name\": \"Noor\"}}"
    ));
    desk.lose_the_rows(&server, &[]);
    assert!(desk.is_unclear());
    // The condition of the statement protects the second attempt.
    desk.press("cmd-s");
    desk.click("apply-changes");
    assert_eq!(desk.pending_documents(), None);
    let count = server.execute("SELECT COUNT(*) FROM shop.customers");
    assert_eq!(count, [[Data::integer(321)]]);
}

#[gpui_kit::test]
fn a_statement_without_an_end_leaves_the_list(cx: &mut TestAppContext) {
    let mut desk = Desk::new(cx);
    let server = desk.open_rows(&table(CUSTOMERS));
    desk.edit_document(0, "city", "Naha");
    desk.edit_document(1, "city", "Otaru");
    server.fail_next(
        Request::Apply,
        Error::Incomplete("You canceled the changes.".to_owned()),
    );
    desk.press("cmd-s");
    desk.click("apply-changes");
    desk.click("close-changes");
    // The server possibly has the first change, and it did not get the second one.
    assert_eq!(
        desk.pending_documents().unwrap(),
        "1 change in customers: 1 updated"
    );
    assert_eq!(desk.document_value(1, "city"), Some(Data::text("Otaru")));
}
