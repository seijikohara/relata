use super::*;
use crate::{Access, Fields, Node, PlaceKind, Relationship};

fn place() -> Place {
    Place::new(PlaceKind::Label, ["neo4j", "Shop"])
}

fn fields<const N: usize>(fields: [(&str, Data); N]) -> Fields {
    fields.map(|(name, value)| (name.to_owned(), value)).into()
}

fn node<const N: usize>(labels: &[&str], properties: [(&str, Data); N]) -> Data {
    Data::Node(Box::new(Node {
        id: "4:a:1".to_owned(),
        labels: labels.iter().map(|label| (*label).to_owned()).collect(),
        properties: fields(properties),
    }))
}

fn relationship<const N: usize>(end: &str, properties: [(&str, Data); N]) -> Data {
    Data::Relationship(Box::new(Relationship {
        id: "5:a:2".to_owned(),
        kind: "BOUGHT".to_owned(),
        start: "4:a:1".to_owned(),
        end: end.to_owned(),
        properties: fields(properties),
    }))
}

fn document(value: Data) -> Document {
    Document {
        id: Data::text(id(&value).unwrap()),
        value,
        version: None,
    }
}

fn replace(before: Data, after: Data) -> DocumentChange {
    DocumentChange::Replace {
        before: document(before),
        after,
    }
}

fn text(change: DocumentChange) -> String {
    let texts = write_changes(&place(), &[change]).unwrap();
    texts.join("; ")
}

fn problem(change: DocumentChange) -> String {
    let error = write_changes(&place(), &[change]).unwrap_err();
    error.to_string()
}

#[test]
fn a_replacement_contains_only_the_differences() {
    let before = node(
        &["Shop", "Old"],
        [
            ("kept", Data::integer(1)),
            ("total", Data::integer(5)),
            ("a`b", Data::text("it's")),
        ],
    );
    let after = node(
        &["Shop", "New one"],
        [
            ("kept", Data::integer(1)),
            ("total", Data::integer(6)),
            ("a`b", Data::Null),
            ("city", Data::text("Chiba")),
        ],
    );
    assert_eq!(
        text(replace(before.clone(), after)),
        "MATCH (n) WHERE elementId(n) = '4:a:1' AND n.`total` = 5 AND n.`total` IS :: INTEGER NOT NULL AND n.`a``b` = 'it\\'s' AND n.`city` IS NULL AND n:`Old` \
         AND NOT n:`New one` \
         SET n.`total` = 6, n.`city` = 'Chiba', n:`New one` REMOVE n.`a``b`, n:`Old` RETURN n"
    );
    // A document without labels keeps the old ones.
    let after = Data::Object(fields([
        ("a`b", Data::text("it's")),
        ("total", Data::integer(5)),
    ]));
    assert_eq!(
        text(replace(before.clone(), after)),
        "MATCH (n) WHERE elementId(n) = '4:a:1' AND n.`kept` = 1 AND n.`kept` IS :: INTEGER NOT NULL REMOVE n.`kept` RETURN n"
    );
    assert_eq!(text(replace(before.clone(), before)), "");
}

#[test]
fn a_condition_has_a_form_for_each_old_value() {
    let before = node(&["Shop"], [("a", Data::Number("NaN".to_owned()))]);
    let after = node(
        &["Shop"],
        [
            ("a", Data::Number("NaN".to_owned())),
            ("b", Data::Bool(true)),
        ],
    );
    assert_eq!(
        text(replace(before.clone(), after)),
        "MATCH (n) WHERE elementId(n) = '4:a:1' AND n.`b` IS NULL SET n.`b` = true RETURN n"
    );
    let after = node(&["Shop"], [("a", Data::integer(1))]);
    assert!(text(replace(before, after)).contains(" AND n.`a` <> n.`a` SET"));
    // The server compares only the values of two numbers.
    let condition = |value: &str| {
        let before = node(&["Shop"], [("a", Data::parse(value).unwrap())]);
        text(replace(before, node(&["Shop"], [])))
    };
    for (value, kind) in [
        ("1.0", "FLOAT NOT NULL"),
        ("[1, 2]", "LIST<INTEGER NOT NULL> NOT NULL"),
        ("[1.5, NaN]", "LIST<FLOAT NOT NULL> NOT NULL"),
    ] {
        let text = condition(value);
        let expected = format!(" AND n.`a` = {value} AND n.`a` IS :: {kind} REMOVE");
        assert!(text.contains(&expected), "{text}");
    }
    for value in ["'1'", "[]", "true"] {
        let text = condition(value);
        assert!(!text.contains("::"), "{text}");
    }
    let empty = node(&[], []);
    let after = node(&[], [("a", Data::integer(1))]);
    assert_eq!(
        text(replace(empty, after)),
        "MATCH (n) WHERE elementId(n) = '4:a:1' AND n.`a` IS NULL SET n.`a` = 1 RETURN n"
    );
}

#[test]
fn a_new_part_of_the_graph_has_its_values() {
    let shop = DocumentChange::Insert(Data::Object(fields([
        ("name", Data::text("A")),
        ("none", Data::Null),
    ])));
    assert_eq!(text(shop), "CREATE (n:`Shop` {`name`: 'A'}) RETURN n");
    let shop = DocumentChange::Insert(node(&["A", "B"], []));
    assert_eq!(text(shop), "CREATE (n:`A`:`B` {}) RETURN n");
    let bought = DocumentChange::Insert(relationship("4:a:9", [("k", Data::integer(1))]));
    assert_eq!(
        text(bought),
        "MATCH (a), (b) WHERE elementId(a) = '4:a:1' AND elementId(b) = '4:a:9' \
         CREATE (a)-[r:`BOUGHT` {`k`: 1}]->(b) RETURN r"
    );
    let place = Place::new(PlaceKind::RelationshipType, ["neo4j", "BOUGHT"]);
    let change = DocumentChange::Insert(Data::Object(Fields::new()));
    let error = write_changes(&place, &[change]).unwrap_err();
    assert!(error.to_string().contains("two nodes"), "{error}");
    assert!(problem(DocumentChange::Insert(relationship("", []))).contains("two nodes"));
}

#[test]
fn a_deletion_checks_the_whole_content() {
    let shop = node(&["Shop", "V`ip"], [("a", Data::text("x"))]);
    assert_eq!(
        text(DocumentChange::Delete(document(shop))),
        "MATCH (n) WHERE elementId(n) = '4:a:1' AND n.`a` = 'x' AND size(keys(n)) = 1 \
         AND n:`Shop` AND n:`V``ip` AND size(labels(n)) = 2 DELETE n RETURN 1 AS done"
    );
    let drafts = drafts(&place(), &[DocumentChange::Delete(document(node(&[], [])))]).unwrap();
    // The comparison after the lock has the same conditions.
    let target = drafts[0].as_ref().unwrap().target.as_ref().unwrap();
    assert_eq!(
        target.check.statement().unwrap().text,
        "MATCH (n) WHERE elementId(n) = $p0 AND size(keys(n)) = 0 AND size(labels(n)) = 0 \
         RETURN 1 AS found"
    );
    let bought = relationship("4:a:9", []);
    assert_eq!(
        text(DocumentChange::Delete(document(bought))),
        "MATCH ()-[r]->() WHERE elementId(r) = '5:a:2' AND size(keys(r)) = 0 \
         DELETE r RETURN 1 AS done"
    );
}

#[test]
fn a_relationship_changes_its_properties() {
    let before = relationship("4:a:9", [("a", Data::integer(1)), ("b", Data::text("x"))]);
    let after = relationship("4:a:9", [("a", Data::integer(2))]);
    assert_eq!(
        text(replace(before, after)),
        "MATCH ()-[r]->() WHERE elementId(r) = '5:a:2' AND r.`a` = 1 \
         AND r.`a` IS :: INTEGER NOT NULL AND r.`b` = 'x' SET r.`a` = 2 REMOVE r.`b` RETURN r"
    );
}

#[test]
fn a_relationship_keeps_its_nodes_and_its_type() {
    let before = relationship("4:a:9", []);
    assert!(problem(replace(before.clone(), relationship("4:a:8", []))).contains("Delete"));
    assert!(problem(replace(before.clone(), node(&[], []))).contains("Delete"));
    let mut other = node(&["Shop"], []);
    if let Data::Node(node) = &mut other {
        node.id = "4:a:7".to_owned();
    }
    assert!(problem(replace(node(&["Shop"], []), other)).contains("identifier"));
}

#[test]
fn the_statement_of_the_server_has_parameters() {
    let before = node(&["Shop"], [("a", Data::text("old"))]);
    let after = node(&["Shop"], [("a", Data::text("secret"))]);
    let drafts = drafts(&place(), &[replace(before, after)]).unwrap();
    let statement = drafts[0].as_ref().unwrap().change.statement().unwrap();
    assert_eq!(statement.access, Access::Write);
    assert_eq!(
        statement.text,
        "MATCH (n) WHERE elementId(n) = $p0 AND n.`a` = $p1 SET n.`a` = $p2 RETURN n"
    );
    let target = drafts[0].as_ref().unwrap().target.as_ref().unwrap();
    assert_eq!(target.id, "4:a:1");
    assert_eq!(
        target.check.statement().unwrap().text,
        "MATCH (n) WHERE elementId(n) = $p0 AND n.`a` = $p1 RETURN 1 AS found"
    );
    assert_eq!(statement.parameters["p2"]["_value"], "secret");
}

#[test]
fn the_undo_restores_only_the_changed_values() {
    let before = node(
        &["Shop", "Old"],
        [("a", Data::integer(1)), ("b", Data::integer(1))],
    );
    let after = node(
        &["Shop", "New"],
        [
            ("a", Data::integer(2)),
            ("b", Data::integer(1)),
            ("c", Data::Null),
        ],
    );
    // Another user changed `b` at the same time.
    let now = node(
        &["Shop", "New"],
        [("a", Data::integer(2)), ("b", Data::integer(9))],
    );
    let undo = undo(&[replace(before, after)], &[Some(now.clone())]);
    let restored = node(
        &["Shop", "Old"],
        [("a", Data::integer(1)), ("b", Data::integer(9))],
    );
    assert_eq!(undo, [replace(now, restored)]);
}

#[test]
fn the_undo_of_a_property_keeps_the_labels_of_another_user() {
    let before = node(&["Shop", "Old"], [("a", Data::integer(1))]);
    let now = node(&["Shop", "Vip"], [("a", Data::integer(2))]);
    let with_labels = node(&["Shop", "Old"], [("a", Data::integer(2))]);
    let without_labels = Data::Object(fields([("a", Data::integer(2))]));
    for after in [with_labels, without_labels] {
        let change = replace(before.clone(), after);
        let undo = undo(&[change], &[Some(now.clone())]);
        let restored = node(&["Shop", "Vip"], [("a", Data::integer(1))]);
        assert_eq!(undo, [replace(now.clone(), restored)]);
        let text = text(undo[0].clone());
        assert!(!text.contains("Vip") && !text.contains("Old"), "{text}");
    }
}

#[test]
fn the_undo_has_the_reverse_order() {
    let shop = |value| node(&["Shop"], [("a", Data::integer(value))]);
    let created = DocumentChange::Insert(shop(1));
    let changes = [created, replace(shop(5), shop(6))];
    assert_eq!(
        undo(&changes, &[Some(shop(1)), Some(shop(6))]),
        [
            replace(shop(6), shop(5)),
            DocumentChange::Delete(document(shop(1)))
        ]
    );
    // A change without a difference needs no undo.
    assert!(undo(&[replace(shop(1), shop(1))], &[None]).is_empty());
}

#[test]
fn a_deleted_node_returns_with_another_identifier() {
    let shop = node(&["Shop"], [("a", Data::integer(1))]);
    let bought = relationship("4:a:9", []);
    let delete = |value: &Data| DocumentChange::Delete(document(value.clone()));
    let list = undo(&[delete(&shop)], &[None]);
    let [DocumentChange::Insert(Data::Node(restored))] = list.as_slice() else {
        panic!("a deletion becomes an insertion");
    };
    assert_eq!((restored.id.as_str(), restored.labels.len()), ("", 1));
    // The relationship needs the old identifier of the node.
    assert!(undo(&[delete(&bought), delete(&shop)], &[None, None]).is_empty());
    let changes = [replace(node(&["Shop"], []), shop.clone()), delete(&shop)];
    assert!(undo(&changes, &[Some(shop.clone()), None]).is_empty());
}
