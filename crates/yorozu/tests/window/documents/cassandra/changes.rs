//! The changes of rows, and their way to the server and back.

use super::*;

const NEW_ID: &str = "6774a1c0-0000-4000-8000-000000000000";

fn content(server: &TimelineServer) -> Vec<Vec<Data>> {
    let mut rows = server.execute("SELECT * FROM shop.customers");
    rows.sort_by_cached_key(|row| row[0].to_text());
    rows
}

/// Returns the key of a new customer as the window writes it.
fn new_key() -> String {
    format!("UUID(\"{NEW_ID}\")")
}

/// Returns the identifier of a row as CQL.
fn id_of(desk: &mut Desk<'_>, row: usize) -> String {
    let id = desk.document_value(row, "id").unwrap().to_text();
    id.replace("UUID(\"", "").replace("\")", "")
}

/// Returns a column of a customer on the server.
fn of_customer(server: &TimelineServer, id: &str, name: &str) -> Option<Data> {
    let statement = format!("SELECT {name} FROM shop.customers WHERE id = {id}");
    server.execute(&statement).first().map(|row| row[0].clone())
}

#[gpui_kit::test]
fn the_changes_of_a_table_go_to_the_server_and_back(cx: &mut TestAppContext) {
    let mut desk = Desk::new(cx);
    let server = desk.open_rows(&table(CUSTOMERS));
    let before = content(&server);
    let [first, second, third] = [0, 1, 2].map(|row| id_of(&mut desk, row));
    desk.edit_document(0, "name", "It's \"Kai\"; --");
    desk.select_document(1, "email");
    desk.press("alt-cmd-backspace");
    desk.select_document(2, "name");
    desk.press("cmd-backspace");
    desk.click("add-document");
    desk.write_text(&format!(
        "{{\"id\": UUID(\"{NEW_ID}\"), \"name\": \"Noor\", \"city\": null}}"
    ));
    assert_eq!(
        desk.pending_documents().unwrap(),
        "4 changes in customers: 1 added, 2 updated, 1 deleted"
    );
    assert_eq!(content(&server), before);

    desk.press("cmd-s");
    let labels = desk.change_labels();
    assert!(labels[1].contains("email, before: "), "{labels:?}");
    assert!(labels[1].ends_with("after: null"), "{labels:?}");
    assert!(labels[2].starts_with("Delete {\"id\": UUID("), "{labels:?}");
    // In Cassandra, null is a missing value.
    assert_eq!(
        labels[3],
        format!(
            "Add New row\nid, after: {}\nname, after: \"Noor\"",
            new_key()
        )
    );
    let commands = desk.written_commands();
    assert!(
        commands.contains("SET name = 'It''s \"Kai\"; --' WHERE id = "),
        "{commands}"
    );
    assert!(commands.ends_with("'Noor') IF NOT EXISTS;"), "{commands}");
    desk.click("apply-changes");
    assert_eq!(desk.pending_documents(), None);
    let value = |id: &str, name| of_customer(&server, id, name);
    assert_eq!(value(&first, "name"), Some(Data::text("It's \"Kai\"; --")));
    assert_eq!(value(&second, "email"), Some(Data::Null));
    assert_eq!(value(&third, "name"), None);
    assert_eq!(value(NEW_ID, "name"), Some(Data::text("Noor")));
    let after = content(&server);

    // The commands do the same in a console.
    let other = TimelineServer::new();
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
    let server = desk.open_rows(&table(CUSTOMERS));
    let count = desk.document_count();
    desk.select_document(0, "name");
    desk.press("cmd-d");
    assert_eq!(desk.document_count(), count + 1);
    // A message explains that the key is the same.
    assert_eq!(desk.notice_count(), 1);
    let id = id_of(&mut desk, 0);
    assert_eq!(id_of(&mut desk, count), id);

    // The server keeps the original.
    let before = content(&server);
    desk.press("cmd-s");
    desk.click("apply-changes");
    let failure = desk.alert("failure").unwrap();
    assert!(
        failure.contains("The table already contains the row"),
        "{failure}"
    );
    desk.click("close-changes");
    assert_eq!(content(&server), before);

    let key = "6774a1c0-0000-4000-8000-000000000000";
    desk.edit_document(count, "id", key);
    desk.press("cmd-s");
    desk.click("apply-changes");
    assert_eq!(desk.pending_documents(), None);
    let name = of_customer(&server, key, "name");
    assert_eq!(name, of_customer(&server, &id, "name"));
}

#[gpui_kit::test]
fn a_copy_has_no_value_of_another_partition(cx: &mut TestAppContext) {
    let mut desk = Desk::new(cx);
    let server = desk.open_timeline();
    server.add_shelves();
    desk.open_place(TIMELINE, &table("shelves"));
    let city = |server: &TimelineServer, store: &str| {
        let text = format!("SELECT city FROM shop.shelves WHERE store = '{store}' AND number = 1");
        server.execute(&text)
    };
    let row = desk.row_with("store", |store| *store == Data::text("east"));
    desk.select_document(row, "category");
    desk.press("cmd-d");
    assert_eq!(desk.document_count(), 3);
    assert_eq!(
        desk.document_value(2, "category"),
        Some(Data::text("Books"))
    );
    let copied = desk.document_value(2, "city");
    assert!(matches!(copied, None | Some(Data::Null)), "{copied:?}");

    // The user learns the reason before the change is in the list.
    desk.end_notices();
    desk.select_document(2, "city");
    desk.press("enter");
    desk.write("Kobe");
    desk.press("enter");
    assert!(desk.says("The column city is static"));
    desk.press("escape");
    desk.edit_document(2, "store", "west");
    desk.edit_document(2, "number", "2");
    desk.press("cmd-s");
    let commands = desk.written_commands();
    assert!(
        commands.contains("(store, number, category) VALUES ('west', 2, 'Books')"),
        "{commands}"
    );
    desk.click("apply-changes");
    assert_eq!(desk.pending_documents(), None);
    assert_eq!(city(&server, "west"), [[Data::text("Osaka")]]);
}

#[gpui_kit::test]
fn the_key_of_a_row_has_a_value(cx: &mut TestAppContext) {
    let mut desk = Desk::new(cx);
    desk.open_rows(&table(CUSTOMERS));
    for keys in ["enter", "alt-cmd-backspace"] {
        desk.end_notices();
        desk.select_document(0, "id");
        desk.press(keys);
        assert_eq!(desk.of_grid(Grid::field_text), None);
        assert_eq!(desk.notice_count(), 1, "{keys}");
    }
    assert_eq!(desk.pending_documents(), None);
    // A message covers the button.
    desk.end_notices();
    for content in [
        "{\"name\": \"Noor\"}".to_owned(),
        format!("{{\"id\": {}, \"size\": 1}}", new_key()),
        format!("{{\"id\": {}, \"city\": 1}}", new_key()),
    ] {
        desk.click("add-document");
        desk.write_text(&content);
        assert!(desk.has_element("accept-value"), "{content}");
        desk.press("escape");
    }
    desk.click("add-document");
    // The window shows the identifier before the server stores the row.
    desk.write_text("{\"id\": UUID()}");
    let last = desk.document_count() - 1;
    let id = id_of(&mut desk, last);
    assert_eq!(id.len(), NEW_ID.len(), "{id}");
    desk.select_document(last, "id");
    desk.press("alt-cmd-backspace");
    assert_eq!(desk.notice_count(), 1);
    assert_eq!(id_of(&mut desk, last), id);
}

#[gpui_kit::test]
fn a_view_and_a_table_of_the_server_refuse_changes(cx: &mut TestAppContext) {
    let mut desk = Desk::new(cx);
    desk.open_timeline();
    let system = |keyspace, name| Place::new(PlaceKind::Table, [keyspace, name]);
    for (place, title, reason) in [
        (
            view(),
            "total",
            "The server calculates the rows of a materialized view. Change the rows of its table \
             instead.",
        ),
        (
            system("system", "local"),
            "cluster_name",
            "The table belongs to the server. Send a statement in a console if you have to \
             change it.",
        ),
        (
            system("system_schema", "keyspaces"),
            "durable_writes",
            "The table belongs to the server. Send a statement in a console if you have to \
             change it.",
        ),
    ] {
        desk.open_place(TIMELINE, &place);
        assert_eq!(desk.alert("change-refusal").as_deref(), Some(reason));
        desk.select_document(0, title);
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
            desk.select_document(0, title);
            desk.press(keys);
            assert_eq!(desk.notice_count(), 1, "{keys}");
            assert_eq!(desk.pending_documents(), None, "{keys}");
        }
    }
    desk.open_place(TIMELINE, &table(ORDERS));
    assert_eq!(desk.alert("change-refusal"), None);
}

#[gpui_kit::test]
fn a_change_of_another_user_stops_the_later_changes(cx: &mut TestAppContext) {
    let mut desk = Desk::new(cx);
    let server = desk.open_rows(&table(CUSTOMERS));
    let ids = [0, 1, 2].map(|row| id_of(&mut desk, row));
    let last = of_customer(&server, &ids[2], "city");
    for (row, city) in ["Naha", "Otaru", "Oslo"].into_iter().enumerate() {
        desk.edit_document(row, "city", city);
    }
    let id = &ids[1];
    server.execute(&format!(
        "UPDATE shop.customers SET city = 'Bergen' WHERE id = {id}"
    ));
    desk.press("cmd-s");
    desk.click("apply-changes");
    // Cassandra has no transaction, so the first change stays.
    let cities = ids.each_ref().map(|id| of_customer(&server, id, "city"));
    let text = |city| Some(Data::text(city));
    assert_eq!(cities, [text("Naha"), text("Bergen"), last]);
    let labels = desk.change_labels();
    let failure = desk.alert("failure").unwrap();
    assert!(
        failure.contains("Another user changed the row"),
        "{failure}"
    );
    assert_eq!(labels.len(), 2);
    assert!(
        labels[0].contains("The server has \"Bergen\" now."),
        "{labels:?}"
    );
    desk.click("close-changes");
    assert_eq!(
        desk.pending_documents().unwrap(),
        "2 changes in customers: 2 updated"
    );
    assert_eq!(desk.document_value(0, "city"), text("Naha"));

    // The user can repeat the changes with the present value.
    desk.click("discard");
    assert_eq!(desk.document_value(1, "city"), text("Bergen"));
    desk.edit_document(1, "city", "Otaru");
    desk.press("cmd-s");
    desk.click("apply-changes");
    assert_eq!(of_customer(&server, id, "city"), text("Otaru"));
}

#[gpui_kit::test]
fn a_deletion_compares_the_complete_row(cx: &mut TestAppContext) {
    let mut desk = Desk::new(cx);
    let server = desk.open_rows(&table(CUSTOMERS));
    let id = id_of(&mut desk, 0);
    desk.select_document(0, "name");
    desk.press("cmd-backspace");
    for (action, text) in [
        (
            format!("UPDATE shop.customers SET email = null WHERE id = {id}"),
            "The server has null now.",
        ),
        (
            format!("DELETE FROM shop.customers WHERE id = {id}"),
            "The server does not have it any more.",
        ),
    ] {
        server.execute(&action);
        desk.press("cmd-s");
        desk.click("apply-changes");
        let label = desk.change_label();
        assert!(label.contains(text), "{label}");
        desk.click("close-changes");
        assert!(desk.pending_documents().is_some());
    }
}
