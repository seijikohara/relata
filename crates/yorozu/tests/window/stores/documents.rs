//! The documents of the MongoDB server in the memory.

use yorozu_core::{
    ChangeReport, Data, Direction, Document, DocumentChange, DocumentQuery, Documents,
};

use super::*;

fn collection(name: &str) -> Place {
    Place::new(PlaceKind::Collection, ["shop", name])
}

fn query(filter: &str, sort: &[(&str, Direction)], page_size: usize) -> DocumentQuery {
    let sort = sort
        .iter()
        .map(|(name, order)| ((*name).to_owned(), *order));
    DocumentQuery {
        filter: filter.to_owned(),
        sort: sort.collect(),
        page_size,
    }
}

fn read(server: &DocumentServer, name: &str, query: &DocumentQuery) -> Vec<Document> {
    let control = Control::default();
    let page = server.page(&collection(name), query, None, &control);
    page.unwrap().documents
}

fn apply(
    server: &DocumentServer,
    place: &Place,
    changes: &[DocumentChange],
) -> Result<ChangeReport<DocumentChange>, Error> {
    let permit = connect(CATALOG, server).permit().unwrap();
    server.apply(place, changes, permit, &Control::default())
}

/// Returns the document with another value of a field.
fn with(document: &Document, name: &str, value: Option<Data>) -> Data {
    let mut fields = document.fields().to_vec();
    match (fields.iter().position(|(field, _)| field == name), value) {
        (Some(position), Some(value)) => fields[position].1 = value,
        (Some(position), None) => drop(fields.remove(position)),
        (None, Some(value)) => fields.push((name.to_owned(), value)),
        (None, None) => {}
    }
    Data::Object(fields)
}

fn replace(document: &Document, name: &str, value: Option<Data>) -> DocumentChange {
    DocumentChange::Replace {
        before: document.clone(),
        after: with(document, name, value),
    }
}

#[test]
fn the_pages_contain_all_documents_once() {
    let server = DocumentServer::new();
    let query = query("", &[("placed_at", Direction::Descending)], 1_000);
    let (mut after, mut documents, mut sizes) = (None, Vec::new(), Vec::new());
    loop {
        let page = server.page(
            &collection("orders"),
            &query,
            after.as_ref(),
            &Control::default(),
        );
        let page = page.unwrap();
        sizes.push(page.documents.len());
        documents.extend(page.documents);
        after = page.next;
        if after.is_none() {
            break;
        }
    }
    assert_eq!(sizes, [1_000, 1_000, 400]);
    let dates = documents.iter().map(|order| order.value.get("placed_at"));
    assert!(dates.is_sorted_by_key(|date| std::cmp::Reverse(date.unwrap().to_text())));
    let mut ids: Vec<String> = documents.iter().map(|order| order.id.to_text()).collect();
    ids.sort();
    ids.dedup();
    assert_eq!(ids.len(), 2_400);
}

#[test]
fn a_condition_selects_documents() {
    let server = DocumentServer::new();
    let count = |name: &str, filter: &str| {
        server
            .count(&collection(name), filter, &Control::default())
            .unwrap()
    };
    assert_eq!(count("products", ""), 48);
    assert_eq!(count("products", r#"sku: "brass-pen-blue""#), 1);
    // A number has no difference between its types, and a list matches by its elements.
    assert_eq!(count("products", "{ price: 24, tags: 'paper' }"), 4);
    let (less, more) = ("price: {$lt: 24}", "price: {$gt: 24}");
    assert_eq!(count("products", less) + count("products", more), 44);
    assert_eq!(count("products", "price: {$gt: 'a'}"), 0);
    let city = count("customers", r#"city: null"#);
    assert_eq!(city, 320 / 11);
    let orders = read(
        &server,
        "orders",
        &query("'items.sku': 'cedar-soap-sand'", &[], 10),
    );
    assert_eq!(orders.len(), 10);
    assert!(
        orders
            .iter()
            .all(|order| order.value.to_text().contains("cedar-soap-sand"))
    );
}

#[test]
fn an_unknown_condition_has_a_position() {
    let server = DocumentServer::new();
    assert_eq!(server.check(""), Ok(()));
    assert_eq!(server.check(&server.example(&collection("orders"))), Ok(()));
    let problem = server
        .check("{ total: { $regex: \"a\" } }")
        .expect_err("the server does not know the operator");
    assert_eq!(problem.range, 11..17);
    assert_eq!(server.check("total: ").unwrap_err().range, 7..7);
    let result = server.count(&collection("orders"), "$or: []", &Control::default());
    assert!(matches!(result, Err(Error::Syntax(_))));
}

#[test]
fn a_change_has_the_text_of_the_shell_and_a_way_back() {
    let server = DocumentServer::new();
    let place = collection("customers");
    let customer = read(&server, "customers", &query("name: 'Mina Sato'", &[], 1)).remove(0);
    let new = Data::parse("{name: 'Kai Lund'}").unwrap();
    let new = server.settle(new, true).unwrap();
    let new_id = new.get("_id").unwrap().to_text();
    let changes = [
        replace(&customer, "city", Some(Data::text("Osaka"))),
        DocumentChange::Insert(new),
    ];
    let plan = Documents::plan(&server, &place, &changes).unwrap();
    assert!(!plan.is_atomic);
    let id = customer.id.to_text();
    let city = customer.value.get("city").unwrap().to_text();
    assert_eq!(
        plan.commands,
        [
            format!(
                r#"db.customers.updateOne({{"_id": {{"$eq": {id}}}, "$expr": {{"$and": [{{"$eq": ["$city", {{"$literal": {city}}}]}}]}}}}, {{"$set": {{"city": "Osaka"}}}}, {{"collation": {{"locale": "simple"}}}})"#
            ),
            format!(r#"db.customers.insertOne({{"_id": {new_id}, "name": "Kai Lund"}})"#),
        ]
    );
    let report = apply(&server, &place, &changes).unwrap();
    assert_eq!((report.applied, report.failure), (2, None));
    let stored = |filter: &str| read(&server, "customers", &query(filter, &[], 9));
    assert_eq!(
        stored("name: 'Mina Sato'")[0].value.get("city"),
        Some(&Data::text("Osaka"))
    );
    assert_eq!(stored("name: 'Kai Lund'").len(), 1);

    let report = apply(&server, &place, &report.undo).unwrap();
    assert_eq!(report.applied, 2);
    assert_eq!(stored("name: 'Mina Sato'"), [customer]);
    assert!(stored("name: 'Kai Lund'").is_empty());
}

#[test]
fn a_new_document_needs_its_identifier() {
    let server = DocumentServer::new();
    let place = collection("customers");
    let new = Data::parse("{name: 'Kai Lund'}").unwrap();
    assert_eq!(server.settle(new.clone(), false), Ok(new.clone()));
    let settled = server.settle(new.clone(), true).unwrap();
    assert_eq!(server.settle(settled.clone(), true), Ok(settled));
    let change = [DocumentChange::Insert(new)];
    for error in [
        Documents::plan(&server, &place, &change).unwrap_err(),
        apply(&server, &place, &change).unwrap_err(),
    ] {
        assert!(error.to_string().contains("no field _id"), "{error}");
    }
}

#[test]
fn another_user_stops_only_a_change_of_the_same_field() {
    let server = DocumentServer::new();
    let place = collection("products");
    let products = read(&server, "products", &query("", &[], 3));
    server.change(&place, &products[1].id, "stock", Data::integer(1));
    let stock = |product: &Document| replace(product, "stock", Some(Data::integer(7)));

    // The first change stays, because the server has no transaction.
    let changes = [
        stock(&products[0]),
        stock(&products[1]),
        stock(&products[2]),
    ];
    let report = apply(&server, &place, &changes).unwrap();
    assert_eq!(report.applied, 1);
    assert!(matches!(report.failure, Some(Error::Conflict(_))));
    assert_eq!(report.undo.len(), 1);
    let error = apply(&server, &place, &changes[1..]).unwrap_err();
    assert!(matches!(error, Error::Conflict(_)), "{error}");

    // The other user changed another field, and the change keeps it.
    let change = replace(&products[1], "rating", None);
    apply(&server, &place, &[change]).unwrap();
    let product = read(&server, "products", &query("stock: 1", &[], 1)).remove(0);
    assert_eq!(product.id, products[1].id);
    assert_eq!(product.value.get("rating"), None);

    server.delete(&place, &products[2].id);
    let change = DocumentChange::Delete(products[2].clone());
    assert!(matches!(
        apply(&server, &place, &[change]),
        Err(Error::Conflict(_))
    ));
}

#[test]
fn a_view_and_a_time_series_refuse_changes() {
    let server = DocumentServer::new();
    let view = Place::new(PlaceKind::View, ["shop", "order_totals"]);
    let series = Place::new(PlaceKind::TimeSeries, ["shop", "page_views"]);
    let new = Data::parse("{duration_ms: 5}").unwrap();
    let insert = DocumentChange::Insert(server.settle(new, true).unwrap());
    let problem = |place: &Place, change: &DocumentChange| {
        let result = Documents::plan(&server, place, std::slice::from_ref(change));
        result.unwrap_err().to_string()
    };
    assert!(problem(&view, &insert).contains("read-only"));
    assert!(Documents::plan(&server, &series, std::slice::from_ref(&insert)).is_ok());
    // Nobody can delete the new measurement, so the change has no way back.
    let report = apply(&server, &series, std::slice::from_ref(&insert)).unwrap();
    assert_eq!((report.applied, report.undo), (1, Vec::new()));
    let all = query("", &[], 1);
    let page = server.page(&series, &all, None, &Control::default());
    let document = page.unwrap().documents.remove(0);
    let delete = DocumentChange::Delete(document.clone());
    assert!(problem(&series, &delete).contains("new documents"));
    let change = replace(&document, "_id", Some(Data::integer(1)));
    assert!(problem(&collection("orders"), &change).contains("_id"));
}

#[test]
fn a_collection_describes_its_fields() {
    let server = DocumentServer::new();
    let structure = server
        .structure(&collection("orders"), &Control::default())
        .unwrap();
    let titles: Vec<&str> = structure
        .listings
        .iter()
        .map(|list| list.title.as_str())
        .collect();
    assert_eq!(titles, ["Fields", "Indexes", "Statistics"]);
    let fields = &structure.listings[0].rows;
    assert!(
        fields.contains(
            &["items[].sku", "string", "100%"]
                .map(str::to_owned)
                .to_vec()
        )
    );
    assert!(structure.definition.unwrap().contains("createIndex"));
}
