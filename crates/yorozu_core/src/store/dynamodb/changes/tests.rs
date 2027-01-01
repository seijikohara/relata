use super::*;

fn orders() -> Place {
    Place::new(PlaceKind::Table, ["orders"])
}

fn data(text: &str) -> Data {
    Data::parse(text).unwrap()
}

fn keys() -> Vec<String> {
    vec!["id".to_owned()]
}

fn seen(text: &str) -> Document {
    document(data(text), &keys())
}

fn replaced(before: &str, after: &str) -> DocumentChange {
    DocumentChange::Replace {
        before: seen(before),
        after: data(after),
    }
}

fn create(changes: &[DocumentChange]) -> Vec<Option<Draft>> {
    drafts(&orders(), &keys(), changes).unwrap()
}

fn one(change: DocumentChange) -> Draft {
    create(&[change]).pop().flatten().unwrap()
}

fn reason(change: DocumentChange) -> String {
    drafts(&orders(), &keys(), &[change])
        .unwrap_err()
        .to_string()
}

#[test]
fn a_new_item_replaces_no_other_one() {
    let draft = one(DocumentChange::Insert(data("{id: '42', total: 12.5}")));
    assert_eq!(
        draft.request,
        json!({"Put": {
            "TableName": "orders",
            "Item": {"id": {"S": "42"}, "total": {"N": "12.5"}},
            "ConditionExpression": "attribute_not_exists(#0)",
            "ExpressionAttributeNames": {"#0": "id"}}})
    );
    assert_eq!(
        draft.command,
        r#"INSERT INTO "orders" VALUE {'id': '42', 'total': 12.5}"#
    );
    assert_eq!(draft.subject, r#"the item {"id": "42"}"#);
    let error = reason(DocumentChange::Insert(data("{total: 1}")));
    assert!(error.contains("key attribute id"), "{error}");
}

#[test]
fn a_replacement_changes_only_the_different_attributes() {
    let draft = one(replaced(
        "{id: '42', note: 'x', same: {a: 1, b: 2}, status: 'open'}",
        "{status: 'paid', id: '42', same: {b: 2, a: 1}, 'a.b': null}",
    ));
    assert_eq!(
        draft.request,
        json!({"Update": {
            "TableName": "orders",
            "Key": {"id": {"S": "42"}},
            "UpdateExpression": "SET #1 = :1, #2 = :2 REMOVE #3",
            "ConditionExpression": "attribute_exists(#0) AND #1 = :0 AND \
                                    attribute_not_exists(#2) AND #3 = :3",
            "ExpressionAttributeNames":
                {"#0": "id", "#1": "status", "#2": "a.b", "#3": "note"},
            "ExpressionAttributeValues": {":0": {"S": "open"}, ":1": {"S": "paid"},
                ":2": {"NULL": true}, ":3": {"S": "x"}}}})
    );
    assert_eq!(
        draft.command,
        "UPDATE \"orders\" SET \"status\" = 'paid' SET \"a.b\" = NULL REMOVE \"note\" WHERE \
         \"id\" = '42' AND \"status\" = 'open' AND \"a.b\" IS MISSING AND \"note\" = 'x'"
    );
}

#[test]
fn a_replacement_without_a_difference_has_no_request() {
    let change = replaced("{id: '1', a: 1}", "{a: 1, id: '1'}");
    assert!(create(&[change])[0].is_none());
}

#[test]
fn a_key_cannot_change() {
    for after in ["{id: '2'}", "{a: 1}", "{id: 1}"] {
        let error = reason(replaced("{id: '1'}", after));
        assert!(error.contains("cannot change"), "{after}: {error}");
    }
}

#[test]
fn a_deletion_compares_all_attributes() {
    let draft = one(DocumentChange::Delete(seen("{id: 7, a: 'x', b: null}")));
    assert_eq!(
        draft.request,
        json!({"Delete": {
            "TableName": "orders",
            "Key": {"id": {"N": "7"}},
            "ConditionExpression": "attribute_exists(#0) AND #1 = :0 AND #2 = :1",
            "ExpressionAttributeNames": {"#0": "id", "#1": "a", "#2": "b"},
            "ExpressionAttributeValues": {":0": {"S": "x"}, ":1": {"NULL": true}}}})
    );
    assert_eq!(
        draft.command,
        r#"DELETE FROM "orders" WHERE "id" = 7 AND "a" = 'x' AND "b" IS NULL"#
    );
    // The server does not accept an empty object.
    let draft = one(DocumentChange::Delete(seen("{id: 7}")));
    assert_eq!(
        draft.request["Delete"].get("ExpressionAttributeValues"),
        None
    );
}

#[test]
fn a_condition_has_a_limit() {
    let item = |count: usize| {
        let fields = (0..count).map(|index| (format!("a{index}"), Data::integer(1)));
        let id = ("id".to_owned(), Data::text("1"));
        Data::Object([id].into_iter().chain(fields).collect())
    };
    // One function for the key, and a comparison with `AND` for each attribute.
    let largest = (MAX_OPERATORS - 1) / 2;
    one(DocumentChange::Delete(document(item(largest), &keys())));
    let error = reason(DocumentChange::Delete(document(item(largest + 1), &keys())));
    assert!(
        error.starts_with("The item") && error.contains(r#"WHERE "id" = '1' in a console"#),
        "{error}"
    );
    // The names of the functions reach the largest length first.
    let change = |count| DocumentChange::Replace {
        before: seen("{id: '1'}"),
        after: item(count),
    };
    one(change(100));
    let error = reason(change(largest));
    assert!(error.contains("fewer attributes"), "{error}");
}

#[test]
fn an_index_accepts_no_change() {
    let index = Place::new(PlaceKind::SecondaryIndex, ["orders", "by-status"]);
    let change = DocumentChange::Insert(data("{id: '1'}"));
    let error = drafts(&index, &keys(), &[change]).unwrap_err().to_string();
    assert_eq!(error, "Open the table orders to change its items.");
}

#[test]
fn a_request_has_limits() {
    let insert = |id: usize| DocumentChange::Insert(data(&format!("{{id: {id}}}")));
    let changes: Vec<DocumentChange> = (0..=MAX_CHANGES).map(insert).collect();
    let parts = batches(&create(&changes));
    assert_eq!(parts.len(), 2);
    assert_eq!(parts[1], [MAX_CHANGES]);
    assert!(plan(&create(&changes[1..])).is_atomic);
    assert!(!plan(&create(&changes)).is_atomic);

    let large = |id: usize| {
        let text = "x".repeat(350 * 1024);
        DocumentChange::Insert(data(&format!("{{id: {id}, a: '{text}'}}")))
    };
    let changes: Vec<DocumentChange> = (0..12).map(large).collect();
    let parts = batches(&create(&changes));
    assert_eq!(parts.iter().map(Vec::len).collect::<Vec<_>>(), [11, 1]);
}

#[test]
fn two_changes_of_an_item_need_two_requests() {
    let changes = [
        DocumentChange::Delete(seen("{id: 1}")),
        replaced("{id: 2, a: 1}", "{id: 2, a: 1}"),
        DocumentChange::Insert(data("{id: 2}")),
        DocumentChange::Insert(data("{id: 1.0}")),
    ];
    assert_eq!(batches(&create(&changes)), [vec![0, 2], vec![3]]);
    // The keys are unknown, for example before the user opened the table.
    let unknown = drafts(&orders(), &[], &changes[2..]).unwrap();
    assert_eq!(batches(&unknown).len(), 1);
}

#[test]
fn a_note_explains_a_binary_value_once() {
    let changes = [
        DocumentChange::Insert(data("{id: '1', a: Binary('AA==')}")),
        DocumentChange::Insert(data("{id: '2', a: BinarySet(['AA=='])}")),
    ];
    let result = plan(&create(&changes));
    assert_eq!(result.notes, [PARAMETERS]);
    assert!(result.commands[0].ends_with("'a': ?}"));
    let text = "x".repeat(MAX_STATEMENT);
    let change = DocumentChange::Insert(data(&format!("{{id: '1', a: '{text}?'}}")));
    assert_eq!(plan(&create(&[change])).notes, [LONG_STATEMENT]);
}

#[test]
fn the_reversal_has_the_opposite_order() {
    let changes = [
        DocumentChange::Insert(data("{id: '1', a: 1}")),
        replaced("{id: '2', a: 1}", "{id: '2', a: 2}"),
        replaced("{id: '4'}", "{id: '4'}"),
        DocumentChange::Delete(seen("{id: '3', a: 1}")),
    ];
    assert_eq!(
        undo(&create(&changes), &changes, &keys()),
        [
            DocumentChange::Insert(data("{id: '3', a: 1}")),
            replaced("{id: '2', a: 2}", "{id: '2', a: 1}"),
            DocumentChange::Delete(seen("{id: '1', a: 1}")),
        ]
    );
}
