use scylla::cluster::metadata::{CollectionType, ColumnType, NativeType};

use super::*;

const TEXT: ColumnType<'static> = ColumnType::Native(NativeType::Text);
const INT: ColumnType<'static> = ColumnType::Native(NativeType::Int);

/// Creates the table `shop.orders` with every kind of column.
fn table() -> Table {
    let clustering = Role::Clustering {
        position: 0,
        is_descending: false,
    };
    let column = |name: &str, kind, role| Column {
        name: name.to_owned(),
        kind,
        role,
        has_parts: false,
    };
    let tags = CollectionType::List(Box::new(TEXT));
    Table {
        kind: TableKind::Table,
        lifetime: 0,
        columns: vec![
            column("shop", TEXT, Role::Partition(0)),
            column("id", INT, clustering),
            column("city", TEXT, Role::Static),
            column("Note", TEXT, Role::Regular),
            Column {
                has_parts: true,
                ..column(
                    "tags",
                    ColumnType::Collection {
                        frozen: false,
                        typ: tags,
                    },
                    Role::Regular,
                )
            },
            column("total", INT, Role::Regular),
        ],
    }
}

fn place() -> Place {
    Place::new(PlaceKind::Table, ["shop", "orders"])
}

fn data(text: &str) -> Data {
    Data::parse(text).unwrap()
}

/// Creates the document that the user saw.
fn row(text: &str) -> Document {
    let table = table();
    Content::read(&table, &data(text)).unwrap().document()
}

fn draft(change: DocumentChange) -> Result<Option<Draft>, Error> {
    drafts(&place(), &table(), &[change]).map(|mut drafts| drafts.remove(0))
}

fn texts(draft: &Draft) -> Vec<&str> {
    draft.steps.iter().map(|step| step.text.as_str()).collect()
}

fn replacement(before: &str, after: &str) -> Result<Option<Draft>, Error> {
    draft(DocumentChange::Replace {
        before: row(before),
        after: data(after),
    })
}

fn reason(result: Result<Option<Draft>, Error>) -> String {
    result.unwrap_err().to_string()
}

#[test]
fn an_insertion_adds_no_values_that_the_row_does_not_have() {
    let value = r#"{"shop": "it's; --", "id": 1, "Note": null, "tags": [], "total": 5}"#;
    let insertion = draft(DocumentChange::Insert(data(value))).unwrap().unwrap();
    assert_eq!(
        texts(&insertion),
        ["INSERT INTO shop.orders (shop, id, total) VALUES ('it''s; --', 1, 5) IF NOT EXISTS"]
    );
    assert!(insertion.notes.is_empty());
    assert_eq!(insertion.subject, "the row shop = 'it''s; --', id = 1");
    let undo = insertion.steps[0].undo.clone();
    let deletion = draft(undo).unwrap().unwrap();
    assert_eq!(
        texts(&deletion),
        [
            "DELETE FROM shop.orders WHERE shop = 'it''s; --' AND id = 1 \
          IF \"Note\" = null AND tags = null AND total = 5"
        ]
    );
}

#[test]
fn a_new_row_has_no_static_value() {
    let value = data(r#"{"shop": "a", "id": 1, "city": "Chiba", "total": 5}"#);
    let refusal = reason(draft(DocumentChange::Insert(value.clone())));
    assert!(refusal.contains("The column city is static"), "{refusal}");
    let copy = copy(&table(), &value);
    assert_eq!(copy, data(r#"{"shop": "a", "id": 1, "total": 5}"#));
    for value in [copy, data(r#"{"shop": "a", "id": 1, "city": null}"#)] {
        let insertion = draft(DocumentChange::Insert(value)).unwrap().unwrap();
        assert!(!insertion.steps[0].text.contains("city"));
    }
}

#[test]
fn a_new_row_needs_its_key_and_known_columns() {
    for (value, part) in [
        (r#"{"shop": "a"}"#, "id is a part of the primary key"),
        (r#"{"shop": null, "id": 1}"#, "shop is a part"),
        (r#"{"shop": "a", "id": 1, "x": 1}"#, "no column x"),
        (r#"{"shop": "a", "id": 1, "id": 2}"#, "more than one value"),
        (r#"{"shop": "a", "id": "1"}"#, "id: Write the value as"),
        ("[1]", "object"),
    ] {
        let reason = reason(draft(DocumentChange::Insert(data(value))));
        assert!(reason.contains(part), "{reason}");
    }
}

#[test]
fn a_replacement_compares_the_changed_columns() {
    let before = r#"{"shop": "a", "id": 1, "Note": "x", "tags": ["y"], "total": 5}"#;
    let after = r#"{"shop": "a", "id": 1, "Note": "z", "total": 5}"#;
    let replacement = replacement(before, after).unwrap().unwrap();
    assert_eq!(
        texts(&replacement),
        [
            "UPDATE shop.orders SET \"Note\" = 'z', tags = null WHERE shop = 'a' AND id = 1 \
          IF \"Note\" = 'x' AND tags = ['y']"
        ]
    );
    let undo = draft(replacement.steps[0].undo.clone());
    assert_eq!(
        texts(&undo.unwrap().unwrap()),
        [
            "UPDATE shop.orders SET \"Note\" = 'x', tags = ['y'] WHERE shop = 'a' AND id = 1 \
          IF \"Note\" = 'z' AND tags = null"
        ]
    );
}

#[test]
fn a_replacement_does_not_create_a_deleted_row() {
    let before = r#"{"shop": "a", "id": 1, "city": "b", "tags": ["y"], "total": null}"#;
    let after = r#"{"shop": "a", "id": 1, "city": "b", "tags": ["y"], "total": 5}"#;
    let with_witness = replacement(before, after).unwrap().unwrap();
    assert!(
        with_witness.steps[0]
            .text
            .ends_with("IF total = null AND tags != null")
    );
    assert!(with_witness.notes.is_empty());
    // A static value does not prove that the row exists.
    let before = r#"{"shop": "a", "id": 1, "city": "b"}"#;
    let after = r#"{"shop": "a", "id": 1, "city": "b", "total": 5}"#;
    let without_witness = replacement(before, after).unwrap().unwrap();
    assert!(without_witness.steps[0].text.ends_with("IF total = null"));
    assert!(without_witness.notes[0].contains("creates it again"));
}

#[test]
fn a_static_column_has_a_statement_of_its_own() {
    let before = r#"{"shop": "a", "id": 1, "city": "b", "total": 4}"#;
    let after = r#"{"shop": "a", "id": 1, "city": "c", "total": 5}"#;
    let replacement = replacement(before, after).unwrap().unwrap();
    assert_eq!(
        texts(&replacement),
        [
            "UPDATE shop.orders SET total = 5 WHERE shop = 'a' AND id = 1 IF total = 4",
            "UPDATE shop.orders SET city = 'c' WHERE shop = 'a' IF city = 'b'",
        ]
    );
    assert!(replacement.notes[0].contains("static"));
    // After the first statement, the reversal does not touch the static column.
    let undo = |index: usize| {
        let undo = replacement.steps[index].undo.clone();
        draft(undo).unwrap().unwrap()
    };
    assert_eq!(
        texts(&undo(0)),
        ["UPDATE shop.orders SET total = 4 WHERE shop = 'a' AND id = 1 IF total = 5"]
    );
    assert_eq!(undo(1).steps.len(), 2);
}

#[test]
fn a_static_value_does_not_create_a_deleted_partition() {
    let mut table = table();
    let mut area = table.columns[2].clone();
    area.name = "area".to_owned();
    table.columns.insert(2, area);
    let replacement = |before: &str, after: &str| {
        let before = Content::read(&table, &data(before)).unwrap().document();
        let after = data(after);
        let change = DocumentChange::Replace { before, after };
        drafts(&place(), &table, &[change])
            .unwrap()
            .remove(0)
            .unwrap()
    };
    let before = r#"{"shop": "a", "id": 1, "area": "x", "total": 5}"#;
    let after = r#"{"shop": "a", "id": 1, "area": "x", "total": 5, "city": "c"}"#;
    let with_witness = replacement(before, after);
    assert_eq!(
        texts(&with_witness),
        ["UPDATE shop.orders SET city = 'c' WHERE shop = 'a' IF city = null AND area != null"]
    );
    assert_eq!(with_witness.notes.len(), 1);
    // A value of the row does not help, because the condition has only static columns.
    let before = r#"{"shop": "a", "id": 1, "total": 5}"#;
    let without_witness = replacement(before, r#"{"shop": "a", "id": 1, "total": 5, "city": "c"}"#);
    assert!(without_witness.steps[0].text.ends_with("IF city = null"));
    assert!(without_witness.notes[1].contains("creates it again"));
    // The first statement refuses a deleted row.
    let both = replacement(before, r#"{"shop": "a", "id": 1, "total": 6, "city": "c"}"#);
    assert_eq!((both.steps.len(), both.notes.len()), (2, 1));
}

#[test]
fn a_replacement_needs_a_difference_and_the_same_key() {
    let row = r#"{"shop": "a", "id": 1, "total": 5}"#;
    let same = r#"{"id": 1, "shop": "a", "total": 5, "tags": [], "Note": null}"#;
    assert_eq!(replacement(row, same), Ok(None));
    for key in [
        r#"{"shop": "b", "id": 1, "total": 5}"#,
        r#"{"shop": "a", "total": 5}"#,
    ] {
        assert!(reason(replacement(row, key)).contains("primary key"));
    }
}

#[test]
fn a_partition_without_rows_has_no_document() {
    let document = Document {
        id: Data::Null,
        value: data(r#"{"shop": "a", "id": null, "city": "b"}"#),
        version: None,
    };
    let after = data(r#"{"shop": "a", "id": null, "city": "c"}"#);
    let deletion = draft(DocumentChange::Delete(document.clone()));
    assert!(reason(deletion).contains("no rows"));
    let before = document;
    let replacement = draft(DocumentChange::Replace { before, after });
    assert!(reason(replacement).contains("no rows"));
}

#[test]
fn a_deletion_keeps_the_static_values() {
    let document = row(r#"{"shop": "a", "id": 1, "city": "b", "total": 4}"#);
    let deletion = draft(DocumentChange::Delete(document)).unwrap().unwrap();
    assert!(!deletion.steps[0].text.contains("city"));
    let DocumentChange::Insert(value) = &deletion.steps[0].undo else {
        panic!("the reversal inserts the row");
    };
    assert_eq!(value.get("city"), None);
    assert_eq!(value.get("total"), Some(&Data::integer(4)));

    let mut table = table();
    table.columns.retain(|column| column.role.is_key());
    let document = document_of(&table, r#"{"shop": "a", "id": 1}"#);
    let drafts = drafts(&place(), &table, &[DocumentChange::Delete(document)]).unwrap();
    let text = &drafts[0].as_ref().unwrap().steps[0].text;
    assert!(text.ends_with("IF EXISTS"), "{text}");
}

fn document_of(table: &Table, text: &str) -> Document {
    document(table, data(text))
}

#[test]
fn a_protected_table_has_an_explanation() {
    let refused = |place: &Place, table: &Table| {
        let error = drafts(place, table, &[]).unwrap_err();
        error.to_string()
    };
    let view = Place::new(PlaceKind::View, ["shop", "by_day"]);
    assert!(refused(&view, &table()).contains("materialized view"));
    let system = Place::new(PlaceKind::Table, ["system_auth", "roles"]);
    assert!(refused(&system, &table()).contains("belongs to the server"));
    let mut calculated = table();
    calculated.kind = TableKind::Virtual;
    assert!(refused(&place(), &calculated).contains("virtual"));
    let mut counter = table();
    counter.columns[3].kind = ColumnType::Native(NativeType::Counter);
    let reason = refused(&place(), &counter);
    assert!(
        reason.contains("UPDATE shop.orders SET \"Note\" = \"Note\" + 1"),
        "{reason}"
    );
}

#[test]
fn a_time_to_live_has_a_note() {
    let mut table = table();
    table.lifetime = 60;
    let value = data(r#"{"shop": "a", "id": 1}"#);
    let drafts = drafts(&place(), &table, &[DocumentChange::Insert(value)]).unwrap();
    assert!(drafts[0].as_ref().unwrap().notes[0].contains("60 seconds"));
}
