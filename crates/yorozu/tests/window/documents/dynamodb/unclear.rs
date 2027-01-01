//! The changes after an answer without a clear end.

use super::*;

fn lost() -> Error {
    Error::ConnectionLost("The server closed the connection.".to_owned())
}

impl Desk<'_> {
    /// Sends the changes of the items. The server performs `act`, and does not answer.
    fn lose_the_items(&mut self, server: &ArchiveServer, act: impl FnOnce()) {
        self.press("cmd-s");
        server.fail_next(Request::Apply, lost());
        act();
        self.click("apply-changes");
        self.click("close-changes");
    }
}

#[gpui_kit::test]
fn the_items_tell_which_changes_the_server_has(cx: &mut TestAppContext) {
    let mut desk = Desk::new(cx);
    let server = desk.open_items(&table(CUSTOMERS));
    let id = desk.document_value(0, "id").unwrap().to_text();
    let count = desk.document_count();
    desk.edit_document(0, "city", "Naha");
    desk.edit_document(1, "city", "Otaru");
    desk.click("add-document");
    desk.write_text(r#"{"tags": StringSet(["b", "a"]), "name": "Noor", "id": 900}"#);
    desk.lose_the_items(&server, || {
        server.execute(&format!(
            "UPDATE \"customers\" SET \"city\" = 'Naha' WHERE \"id\" = {id}"
        ));
        // The server has no order of the attributes and of the parts of a set.
        server.execute(
            "INSERT INTO \"customers\" VALUE {'id': 900, 'name': 'Noor', 'tags': <<'a', 'b'>>}",
        );
    });
    assert_eq!(
        desk.pending_documents().unwrap(),
        "1 change in customers: 1 updated"
    );
    assert!(!desk.is_unclear());
    assert_eq!(desk.document_value(1, "city"), Some(Data::text("Otaru")));
    assert_eq!(desk.document_count(), count + 1);
    assert_eq!(desk.notice_count(), 1);

    desk.press("cmd-s");
    desk.click("apply-changes");
    let found = server.execute("SELECT * FROM \"customers\" WHERE \"city\" = 'Otaru'");
    assert!(!found.is_empty());
    assert_eq!(desk.pending_documents(), None);
}

#[gpui_kit::test]
fn a_number_with_other_digits_stays_unclear(cx: &mut TestAppContext) {
    let mut desk = Desk::new(cx);
    let server = desk.open_items(&table(CUSTOMERS));
    desk.click("add-document");
    desk.write_text(r#"{"id": 900, "credit": 1.50}"#);
    desk.lose_the_items(&server, || {
        server.execute("INSERT INTO \"customers\" VALUE {'id': 900, 'credit': 1.5}");
    });
    assert!(desk.is_unclear());
    // The second attempt is not dangerous, because the server refuses the same key.
    desk.press("cmd-s");
    desk.click("apply-changes");
    let failure = desk.alert("failure").unwrap();
    assert!(failure.contains("already contains the item"), "{failure}");
    assert_eq!(server.execute("SELECT * FROM \"customers\"").len(), 321);
}

#[gpui_kit::test]
fn a_deletion_without_an_answer_stays_in_the_list(cx: &mut TestAppContext) {
    let mut desk = Desk::new(cx);
    let server = desk.open_items(&table(CUSTOMERS));
    let id = desk.document_value(0, "id").unwrap().to_text();
    desk.select_document(0, "name");
    desk.press("cmd-backspace");
    desk.lose_the_items(&server, || {
        server.execute(&format!("DELETE FROM \"customers\" WHERE \"id\" = {id}"));
    });
    assert!(desk.is_unclear());
    assert_eq!(
        desk.pending_documents().unwrap(),
        "1 change in customers: 1 deleted"
    );
}
