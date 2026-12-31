//! The nodes and the relationships of the Neo4j server in the memory.

use yorozu_core::{
    ChangeReport, Data, Direction, Document, DocumentChange, DocumentQuery, Documents, Node,
    Relationship,
};

use super::*;

fn label(name: &str) -> Place {
    Place::new(PlaceKind::Label, ["neo4j", name])
}

fn bought() -> Place {
    Place::new(PlaceKind::RelationshipType, ["neo4j", "BOUGHT"])
}

fn read(server: &GraphServer, place: &Place, filter: &str) -> Vec<Document> {
    let query = DocumentQuery {
        filter: filter.to_owned(),
        sort: vec![("name".to_owned(), Direction::Ascending)],
        page_size: 1_000,
    };
    let page = server.page(place, &query, None, &Control::default());
    page.unwrap().documents
}

fn apply(
    server: &GraphServer,
    place: &Place,
    changes: &[DocumentChange],
) -> Result<ChangeReport<DocumentChange>, Error> {
    let permit = connect(RECOMMENDATIONS, server).permit().unwrap();
    server.apply(place, changes, permit, &Control::default())
}

fn node(document: &Document) -> Node {
    match &document.value {
        Data::Node(node) => (**node).clone(),
        other => panic!("{other:?} is not a node"),
    }
}

fn mina(server: &GraphServer) -> Document {
    read(server, &label("Customer"), "n.name = 'Mina Sato'").remove(0)
}

/// Changes the city of a customer.
fn move_to(document: &Document, city: &str) -> DocumentChange {
    let mut after = node(document);
    let city = Data::text(city);
    match after.properties.iter_mut().find(|(name, _)| name == "city") {
        Some((_, value)) => *value = city,
        None => after.properties.push(("city".to_owned(), city)),
    }
    DocumentChange::Replace {
        before: document.clone(),
        after: Data::Node(Box::new(after)),
    }
}

#[test]
fn a_condition_is_a_comparison_of_a_property() {
    let server = GraphServer::new();
    let products = label("Product");
    assert_eq!(read(&server, &products, "").len(), 48);
    let count = |filter: &str| read(&server, &products, filter).len();
    assert_eq!(count("n.price > 24") + count("n.price <= 24"), 48);
    assert_eq!(count("n.`price` = 24.0"), 4);
    assert_eq!(count("n.price <> 24"), 44);
    assert_eq!(count("n.missing <> 24"), 0);
    assert!(!read(&server, &bought(), "r.quantity >= 2").is_empty());
    assert_eq!(server.check(&server.example(&products)), Ok(()));
    assert_eq!(server.check(&server.example(&bought())), Ok(()));
    let problem = server.check("n.price > 1 RETURN n").unwrap_err();
    assert_eq!(problem.range, 12..13);
    assert!(server.check("m.price > 1").is_err());
    // Only the server knows the variables of a place.
    let error = server.count(&products, "r.price > 1", &Control::default());
    assert!(matches!(error, Err(Error::Server(_))));
}

#[test]
fn a_change_has_a_cypher_text_and_a_way_back() {
    let server = GraphServer::new();
    let place = label("Customer");
    let customer = mina(&server);
    let change = move_to(&customer, "Osaka");
    let plan = Documents::plan(&server, &place, std::slice::from_ref(&change)).unwrap();
    assert!(plan.is_atomic);
    let old = node(&customer);
    let city = old.properties.iter().find(|(name, _)| name == "city");
    let (id, city) = (&old.id, city.unwrap().1.as_text().unwrap());
    assert_eq!(
        plan.commands,
        [format!(
            "MATCH (n) WHERE elementId(n) = '{id}' AND n.`city` = '{city}' \
             SET n.`city` = 'Osaka' RETURN n"
        )]
    );
    let report = apply(&server, &place, &[change]).unwrap();
    assert_ne!(mina(&server), customer);
    apply(&server, &place, &report.undo).unwrap();
    assert_eq!(mina(&server), customer);
}

#[test]
fn a_conflict_discards_all_changes() {
    let server = GraphServer::new();
    let place = label("Customer");
    let customers = read(&server, &place, "");
    let id = node(&customers[1]).id;
    server.change(&id, "city", Data::text("Nara"));
    let changes = [
        move_to(&customers[0], "Osaka"),
        move_to(&customers[1], "Osaka"),
    ];
    let error = apply(&server, &place, &changes).unwrap_err();
    assert!(matches!(error, Error::Conflict(_)), "{error}");
    assert_eq!(read(&server, &place, "")[0], customers[0]);
    assert_eq!(server.property(&id, "city"), Some(Data::text("Nara")));

    server.delete(&id);
    let error = apply(&server, &place, &changes[1..]).unwrap_err();
    assert!(matches!(error, Error::Conflict(_)), "{error}");
}

#[test]
fn a_node_with_relationships_stays() {
    let server = GraphServer::new();
    let place = label("Customer");
    let delete = DocumentChange::Delete(mina(&server));
    let error = apply(&server, &place, &[delete]).unwrap_err().to_string();
    assert!(
        error.contains("relationships. Delete them first"),
        "{error}"
    );

    let new = Data::Node(Box::new(Node {
        id: String::new(),
        labels: vec!["Customer".to_owned()],
        properties: vec![("name".to_owned(), Data::text("Kai Lund"))],
    }));
    let plan = Documents::plan(&server, &place, &[DocumentChange::Insert(new.clone())]);
    assert_eq!(
        plan.unwrap().commands,
        ["CREATE (n:`Customer` {`name`: 'Kai Lund'}) RETURN n"]
    );
    let report = apply(&server, &place, &[DocumentChange::Insert(new)]).unwrap();
    assert_eq!(read(&server, &place, "n.name = 'Kai Lund'").len(), 1);
    apply(&server, &place, &report.undo).unwrap();
    assert!(read(&server, &place, "n.name = 'Kai Lund'").is_empty());
}

#[test]
fn a_relationship_keeps_its_ends() {
    let server = GraphServer::new();
    let product = read(&server, &label("Product"), "").remove(0);
    let new = Relationship {
        id: String::new(),
        kind: "BOUGHT".to_owned(),
        start: node(&mina(&server)).id,
        end: node(&product).id,
        properties: vec![("quantity".to_owned(), Data::integer(99))],
    };
    let insert = DocumentChange::Insert(Data::Relationship(Box::new(new.clone())));
    let plan = Documents::plan(&server, &bought(), std::slice::from_ref(&insert)).unwrap();
    assert_eq!(
        plan.commands,
        [format!(
            "MATCH (a), (b) WHERE elementId(a) = '{}' AND elementId(b) = '{}' \
             CREATE (a)-[r:`BOUGHT` {{`quantity`: 99}}]->(b) RETURN r",
            new.start, new.end
        )]
    );
    apply(&server, &bought(), std::slice::from_ref(&insert)).unwrap();
    let before = read(&server, &bought(), "r.quantity = 99").remove(0);
    let other = Relationship {
        end: new.start.clone(),
        ..new.clone()
    };
    let change = DocumentChange::Replace {
        before,
        after: Data::Relationship(Box::new(other)),
    };
    let error = Documents::plan(&server, &bought(), &[change])
        .unwrap_err()
        .to_string();
    assert!(error.contains("cannot change"), "{error}");

    // The nodes can disappear before the review ends.
    server.delete(&new.start);
    let error = apply(&server, &bought(), &[insert]).unwrap_err();
    let expected = "A node of the new relationship does not exist. Read the nodes again.";
    assert_eq!(error, Error::NotPossible(expected.to_owned()));
}

#[test]
fn a_node_has_its_properties_in_the_order_of_their_names() {
    let server = GraphServer::new();
    let place = label("Customer");
    let names = |properties: &[(String, Data)]| {
        let names = properties.iter().map(|(name, _)| name.clone());
        names.collect::<Vec<_>>()
    };
    let customer = node(&mina(&server));
    assert_eq!(
        names(&customer.properties),
        ["city", "email", "name", "since"]
    );
    let since = &customer.properties[3].1;
    assert_eq!(since.type_name(), "Date");

    // A value without labels belongs to the label of the place. A property with the value null
    // does not exist.
    let new = Data::parse("{name: 'Kai Lund', none: null, city: 'Kobe'}").unwrap();
    apply(&server, &place, &[DocumentChange::Insert(new)]).unwrap();
    let new = node(&read(&server, &place, "n.name = 'Kai Lund'").remove(0));
    assert_eq!(names(&new.properties), ["city", "name"]);
    assert_eq!(new.labels, ["Customer"]);
}

#[test]
fn a_conflict_of_the_graph_has_no_identifier() {
    let server = GraphServer::new();
    let place = label("Customer");
    let customer = mina(&server);
    let with_labels = |labels: &[&str]| {
        let mut node = node(&customer);
        node.labels = labels.iter().map(|label| (*label).to_owned()).collect();
        DocumentChange::Replace {
            before: customer.clone(),
            after: Data::Node(Box::new(node)),
        }
    };
    // A change without a difference needs no undo.
    let report = apply(&server, &place, &[with_labels(&["Customer"])]).unwrap();
    assert_eq!((report.applied, report.undo), (1, Vec::new()));

    let change = with_labels(&["Customer", "Vip"]);
    let report = apply(&server, &place, std::slice::from_ref(&change)).unwrap();
    // The label exists now, and the user did not see it.
    let error = apply(&server, &place, &[change]).unwrap_err();
    assert_eq!(error, Error::Conflict("the node".to_owned()));
    // The undo keeps the change of another user.
    server.change(&node(&customer).id, "city", Data::text("Nara"));
    let [DocumentChange::Replace { before, .. }] = report.undo.as_slice() else {
        panic!("{:?}", report.undo);
    };
    assert_eq!(node(before).labels, ["Customer", "Vip"]);
    apply(&server, &place, &report.undo).unwrap();
    let customer = node(&mina(&server));
    assert_eq!(customer.labels, ["Customer"]);
    assert_eq!(customer.properties[0].1, Data::text("Nara"));

    let purchase = read(&server, &bought(), "").remove(0);
    server.change(
        purchase.id.as_text().unwrap(),
        "quantity",
        Data::integer(77),
    );
    let error = apply(&server, &bought(), &[DocumentChange::Delete(purchase)]).unwrap_err();
    assert_eq!(error, Error::Conflict("the relationship".to_owned()));
}

#[test]
fn a_deleted_node_returns_only_without_its_other_changes() {
    let server = GraphServer::new();
    let place = label("Customer");
    let new = Data::parse("{name: 'Kai Lund'}").unwrap();
    apply(&server, &place, &[DocumentChange::Insert(new)]).unwrap();
    let find = || read(&server, &place, "n.name = 'Kai Lund'").remove(0);
    let report = apply(&server, &place, &[DocumentChange::Delete(find())]).unwrap();
    assert_eq!(report.undo.len(), 1);
    apply(&server, &place, &report.undo).unwrap();

    // The restored node has another identifier, so the earlier change has no way back.
    let before = find();
    let change = move_to(&before, "Osaka");
    let DocumentChange::Replace { after, .. } = &change else {
        panic!("{change:?}");
    };
    let after = Document {
        value: after.clone(),
        ..before
    };
    let report = apply(&server, &place, &[change, DocumentChange::Delete(after)]).unwrap();
    assert_eq!((report.applied, report.undo), (2, Vec::new()));
}

#[test]
fn a_label_describes_its_neighbors() {
    let server = GraphServer::new();
    let structure = server
        .structure(&label("Product"), &Control::default())
        .unwrap();
    let find = |title: &str| {
        let mut listings = structure.listings.iter();
        &listings.find(|list| list.title == title).unwrap().rows
    };
    assert_eq!(find("Relationships").len(), 3);
    assert!(find("Properties").iter().any(|row| row[0] == "sku"));
    assert_eq!(find("Constraints").len(), 1);
}
