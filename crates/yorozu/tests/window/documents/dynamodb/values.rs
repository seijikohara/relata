//! The values with the types of DynamoDB.

use super::*;

/// Adds a customer with a value of every type. PartiQL has no form for a binary value.
fn add_types(server: &ArchiveServer) {
    let body = r#"{"TransactItems": [{"Put": {"TableName": "customers", "Item": {
        "id": {"N": "0"},
        "amount": {"N": "12345678901234567890123456789012345678"},
        "flags": {"NS": ["1", "20", "3"]},
        "photo": {"B": "AAEC"},
        "photos": {"BS": ["AAEC", "AwQ="]},
        "tags": {"SS": ["a", "b"]},
        "text": {"S": ""},
        "nested": {"M": {"list": {"L": [{"NULL": true}, {"N": "1.25"}]}}}
    }}}]}"#;
    let (status, answer) = server.send("TransactWriteItems", body);
    assert_eq!(status, 200, "{}", answer.to_text());
}

#[gpui_kit::test]
fn a_value_keeps_its_type_in_the_table(cx: &mut TestAppContext) {
    let mut desk = Desk::new(cx);
    let server = desk.open_archive();
    add_types(&server);
    desk.open_place(ARCHIVE, &table(CUSTOMERS));
    desk.apply_text("condition", "\"id\" = 0");
    for (name, text) in [
        ("amount", "12345678901234567890123456789012345678"),
        ("flags", "NumberSet([1, 20, 3])"),
        ("photo", "Binary(\"AAEC\")"),
        ("photos", "BinarySet([\"AAEC\", \"AwQ=\"])"),
        ("tags", "StringSet([\"a\", \"b\"])"),
        ("text", "\"\""),
        ("nested", "{\"list\": [null, 1.25]}"),
    ] {
        let value = desk.document_value(0, name).unwrap();
        assert_eq!(value.to_text(), text);
    }

    // A field in a cell keeps the type, and all digits.
    for (name, text, stored) in [
        (
            "amount",
            "12345678901234567890123456789012345679",
            "12345678901234567890123456789012345679",
        ),
        ("photo", "AwQ=", "Binary(\"AwQ=\")"),
        ("text", "5", "\"5\""),
    ] {
        desk.edit_document(0, name, text);
        assert_eq!(desk.of_grid(Grid::problem), None, "{name}");
        assert_eq!(desk.document_value(0, name).unwrap().to_text(), stored);
    }
    // A set opens the text of the item.
    desk.select_document(0, "tags");
    desk.press("enter");
    assert!(desk.has_element("accept-value"));
    desk.press("escape");
    desk.press("cmd-s");
    desk.click("apply-changes");
    assert_eq!(desk.pending_documents(), None);
    for (name, text) in [
        (
            "amount",
            "{\"N\": \"12345678901234567890123456789012345679\"}",
        ),
        ("photo", "{\"B\": \"AwQ=\"}"),
        ("text", "{\"S\": \"5\"}"),
    ] {
        assert_eq!(of_customer(&server, "0", name).as_deref(), Some(text));
    }
}

#[gpui_kit::test]
fn the_order_in_a_text_is_not_a_change(cx: &mut TestAppContext) {
    let mut desk = Desk::new(cx);
    let server = desk.open_archive();
    add_types(&server);
    desk.open_place(ARCHIVE, &table(CUSTOMERS));
    desk.apply_text("condition", "\"id\" = 0");
    let write = |desk: &mut Desk<'_>, tags: &str| {
        desk.select_document(0, "tags");
        desk.click("edit-document");
        desk.write_text(&format!(
            "{{\"tags\": StringSet({tags}), \"photos\": BinarySet([\"AwQ=\", \"AAEC\"]), \
             \"photo\": Binary(\"AAEC\"), \"flags\": NumberSet([3, 20, 1]), \"text\": \"\", \
             \"amount\": 12345678901234567890123456789012345678, \
             \"nested\": {{\"list\": [null, 1.25]}}, \"id\": 0}}"
        ));
        assert!(!desk.has_element("accept-value"));
    };
    write(&mut desk, "[\"b\", \"a\"]");
    assert_eq!(desk.pending_documents(), None);
    write(&mut desk, "[\"c\", \"a\"]");
    desk.press("cmd-s");
    let label = desk.change_label();
    assert!(label.contains("tags"), "{label}");
    for name in ["photos", "flags", "nested"] {
        assert!(!label.contains(name), "{label}");
    }
    desk.click("apply-changes");
    let tags = server.execute("SELECT * FROM \"customers\" WHERE contains(\"tags\", 'c')");
    assert_eq!(tags.len(), 1);
}

#[gpui_kit::test]
fn a_value_without_a_form_is_not_a_change(cx: &mut TestAppContext) {
    let mut desk = Desk::new(cx);
    desk.open_items(&table(CUSTOMERS));
    for content in [
        "StringSet([])",
        "NumberSet([1, \"a\"])",
        "123456789012345678901234567890123456789.5",
        "ObjectId(\"65920080aabbccddeeff0011\")",
    ] {
        desk.click("add-document");
        desk.write_text(&format!("{{\"id\": 900, \"value\": {content}}}"));
        assert!(desk.has_element("accept-value"), "{content}");
        assert_eq!(desk.pending_documents(), None, "{content}");
        desk.press("escape");
    }
}
