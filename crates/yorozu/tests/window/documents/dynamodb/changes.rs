//! The changes of items, and their way to the server and back.

use super::*;

/// The reason of the index, which a banner shows.
const TABLE_FIRST: &str = "Open the table orders to change its items.";

fn id_of(desk: &mut Desk<'_>, row: usize) -> String {
    desk.document_value(row, "id").unwrap().to_text()
}

fn content(server: &ArchiveServer) -> Vec<Data> {
    server.execute("SELECT * FROM \"customers\"")
}

#[gpui_kit::test]
fn the_changes_of_a_table_go_to_the_server_and_back(cx: &mut TestAppContext) {
    let mut desk = Desk::new(cx);
    let server = desk.open_items(&table(CUSTOMERS));
    let before = content(&server);
    let [first, second, third] = [0, 1, 2].map(|row| id_of(&mut desk, row));
    desk.edit_document(0, "name", "It's \"Kai\"; --");
    desk.select_document(1, "email");
    desk.press("alt-cmd-backspace");
    desk.select_document(2, "name");
    desk.press("cmd-backspace");
    desk.click("add-document");
    desk.write_text(r#"{"id": 900, "name": "Noor", "tags": StringSet(["b", "a"])}"#);
    assert_eq!(
        desk.pending_documents().unwrap(),
        "4 changes in customers: 1 added, 2 updated, 1 deleted"
    );
    assert_eq!(content(&server), before);

    desk.press("cmd-s");
    let labels = desk.change_labels();
    assert!(labels[1].ends_with("after: null"), "{labels:?}");
    assert!(labels[2].starts_with("Delete {\"id\": "), "{labels:?}");
    assert!(
        labels[3].starts_with("Add New item\nid, after: 900\n"),
        "{labels:?}"
    );
    let commands = desk.written_commands();
    desk.click("apply-changes");
    assert_eq!(desk.pending_documents(), None);
    let value = |id: &str, name| of_customer(&server, id, name);
    assert_eq!(value(&first, "name"), stored("It's \"Kai\"; --"));
    assert_eq!(value(&second, "email").unwrap(), "{\"NULL\": true}");
    assert_eq!(value(&third, "name"), None);
    assert_eq!(value("900", "name"), stored("Noor"));
    let after = content(&server);

    // The commands do the same in a console.
    let other = ArchiveServer::new();
    for command in commands.trim_end_matches(';').split(";\n\n") {
        other.execute(command);
    }
    assert_eq!(content(&other), after);

    desk.click("continue");
    desk.click("apply-changes");
    assert_eq!(content(&server), before);
    assert_eq!(desk.document_count(), before.len());
}

#[gpui_kit::test]
fn a_copy_needs_another_key(cx: &mut TestAppContext) {
    let mut desk = Desk::new(cx);
    let server = desk.open_items(&table(CUSTOMERS));
    let count = desk.document_count();
    desk.select_document(0, "name");
    desk.press("cmd-d");
    assert_eq!(desk.document_count(), count + 1);
    // A message explains that the key is the same.
    assert_eq!(desk.notice_count(), 1);
    let id = id_of(&mut desk, count);
    assert_eq!(id, id_of(&mut desk, 0));

    // The server keeps the original.
    let before = content(&server);
    desk.press("cmd-s");
    desk.click("apply-changes");
    let failure = desk.alert("failure").unwrap();
    assert!(
        failure.contains("The table already contains the item"),
        "{failure}"
    );
    desk.click("close-changes");
    assert_eq!(content(&server), before);

    desk.edit_document(count, "id", "901");
    desk.press("cmd-s");
    desk.click("apply-changes");
    assert_eq!(desk.pending_documents(), None);
    let name = of_customer(&server, "901", "name");
    assert_eq!(name, of_customer(&server, &id, "name"));
}

#[gpui_kit::test]
fn the_key_of_a_stored_item_stays(cx: &mut TestAppContext) {
    let mut desk = Desk::new(cx);
    desk.open_items(&table(CUSTOMERS));
    for keys in ["enter", "alt-cmd-backspace"] {
        desk.end_notices();
        desk.select_document(0, "id");
        desk.press(keys);
        assert_eq!(desk.of_grid(Grid::field_text), None);
        assert_eq!(desk.notice_count(), 1, "{keys}");
    }
    // A message covers the button.
    desk.end_notices();
    desk.click("edit-document");
    desk.write_text(r#"{"id": 900}"#);
    assert!(desk.has_element("accept-value"));
    desk.press("escape");
    assert_eq!(desk.pending_documents(), None);
}

#[gpui_kit::test]
fn a_new_item_needs_its_key(cx: &mut TestAppContext) {
    let mut desk = Desk::new(cx);
    desk.open_items(&table(CUSTOMERS));
    desk.click("add-document");
    desk.write_text(r#"{"name": "Noor"}"#);
    assert!(desk.has_element("accept-value"));
    desk.write_text(r#"{"id": 900, "name": "Noor"}"#);
    assert!(!desk.has_element("accept-value"));
    let last = desk.document_count() - 1;
    desk.select_document(last, "id");
    desk.press("alt-cmd-backspace");
    assert_eq!(desk.notice_count(), 1);
    assert_eq!(id_of(&mut desk, last), "900");
    // The key has the type of the table.
    desk.edit_document(last, "id", "nine");
    assert!(desk.of_grid(Grid::problem).is_some());
    desk.press("escape");
    // The other attributes accept null.
    desk.select_document(last, "name");
    desk.press("alt-cmd-backspace");
    assert_eq!(desk.document_value(last, "name"), Some(Data::Null));
}

#[gpui_kit::test]
fn an_index_refuses_changes(cx: &mut TestAppContext) {
    let mut desk = Desk::new(cx);
    let server = desk.open_items(&index());
    assert_eq!(desk.alert("change-refusal").as_deref(), Some(TABLE_FIRST));
    desk.select_document(0, "total");
    for id in ["add-document", "edit-document"] {
        assert!(!desk.has_element(id), "{id}");
    }
    for keys in [
        "enter",
        "alt-cmd-backspace",
        "cmd-backspace",
        "cmd-d",
        "shift-cmd-n",
    ] {
        desk.end_notices();
        desk.select_document(0, "total");
        desk.press(keys);
        assert_eq!(desk.notice_count(), 1, "{keys}");
        assert_eq!(desk.pending_documents(), None, "{keys}");
    }
    assert!(server.changes().is_empty());
    desk.open_place(ARCHIVE, &table(ORDERS));
    assert_eq!(desk.alert("change-refusal"), None);
}

#[gpui_kit::test]
fn a_change_of_another_user_stops_all_changes(cx: &mut TestAppContext) {
    let mut desk = Desk::new(cx);
    let server = desk.open_items(&table(CUSTOMERS));
    let ids = [0, 1, 2].map(|row| id_of(&mut desk, row));
    desk.edit_document(0, "city", "Naha");
    desk.edit_document(1, "city", "Otaru");
    desk.select_document(2, "city");
    desk.press("cmd-backspace");
    for (id, action) in [
        (&ids[1], "SET \"city\" = 'Bergen'"),
        (&ids[2], "SET \"name\" = 'Noor'"),
    ] {
        server.execute(&format!(
            "UPDATE \"customers\" {action} WHERE \"id\" = {id}"
        ));
    }
    let before = content(&server);
    desk.press("cmd-s");
    desk.click("apply-changes");
    assert_eq!(content(&server), before);
    let labels = desk.change_labels();
    let failure = desk.alert("failure").unwrap();
    assert!(
        failure.contains("Another user changed the item"),
        "{failure}"
    );
    assert!(!labels[0].contains("now."), "{labels:?}");
    for (label, value) in [(&labels[1], "Bergen"), (&labels[2], "Noor")] {
        let present = format!("The server has \"{value}\" now.");
        assert!(label.contains(&present), "{label}");
    }
    desk.click("close-changes");
    assert!(desk.pending_documents().unwrap().starts_with("3 changes"));

    // After a reading, the user can repeat the change with the present value.
    desk.click("discard");
    desk.press("cmd-r");
    desk.edit_document(1, "city", "Otaru");
    desk.press("cmd-s");
    desk.click("apply-changes");
    assert_eq!(of_customer(&server, &ids[1], "city"), stored("Otaru"));
}

#[gpui_kit::test]
fn the_sheet_marks_only_the_items_with_a_conflict(cx: &mut TestAppContext) {
    let mut desk = Desk::new(cx);
    let server = desk.open_items(&table(CUSTOMERS));
    let ids = [0, 1].map(|row| id_of(&mut desk, row));
    desk.edit_document(0, "city", "Naha");
    desk.edit_document(1, "city", "Otaru");
    // The server would accept the first change, because its condition contains only the city.
    for (id, action) in [
        (&ids[0], "SET \"name\" = 'Noor'"),
        (&ids[1], "SET \"city\" = 'Bergen'"),
    ] {
        server.execute(&format!(
            "UPDATE \"customers\" {action} WHERE \"id\" = {id}"
        ));
    }
    desk.press("cmd-s");
    desk.click("apply-changes");
    let labels = desk.change_labels();
    assert!(!labels[0].contains("now."), "{labels:?}");
    assert!(
        labels[1].contains("The server has \"Bergen\" now."),
        "{labels:?}"
    );
}

#[gpui_kit::test]
fn a_change_of_another_attribute_is_not_a_conflict(cx: &mut TestAppContext) {
    let mut desk = Desk::new(cx);
    let server = desk.open_items(&table(CUSTOMERS));
    let id = id_of(&mut desk, 0);
    desk.edit_document(0, "city", "Naha");
    server.execute(&format!(
        "UPDATE \"customers\" SET \"name\" = 'Noor' WHERE \"id\" = {id}"
    ));
    desk.press("cmd-s");
    desk.click("apply-changes");
    for (name, value) in [("city", "Naha"), ("name", "Noor")] {
        assert_eq!(of_customer(&server, &id, name), stored(value));
    }

    // An update does not create a deleted item again.
    desk.edit_document(0, "city", "Otaru");
    server.execute(&format!("DELETE FROM \"customers\" WHERE \"id\" = {id}"));
    desk.press("cmd-s");
    desk.click("apply-changes");
    let label = desk.change_label();
    assert!(
        label.ends_with("The server does not have it any more."),
        "{label}"
    );
    assert_eq!(of_customer(&server, &id, "city"), None);
}
