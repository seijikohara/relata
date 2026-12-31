//! The lists of databases and collections, and the description of a collection.

use mongodb::bson::{Bson, doc};
use yorozu_core::{Control, DataStore, Error, Password, Place, PlaceKind, Structure};

use super::server::{Mongo, Settings, collection, single, try_open};
use crate::servers::{PASSWORD, wait_until};

/// Returns the names, the kinds, and the counts of the collections of a database.
fn collections(store: &DataStore, database: &str) -> Vec<(String, PlaceKind, Option<u64>)> {
    let parent = Place::new(PlaceKind::Database, [database]);
    let entries = store.places(Some(&parent), &Control::default()).unwrap();
    entries
        .into_iter()
        .filter(|entry| !entry.is_system)
        .map(|entry| (entry.place.name().to_owned(), entry.place.kind, entry.count))
        .collect()
}

fn rows<'a>(structure: &'a Structure, title: &str) -> &'a [Vec<String>] {
    let listing = structure
        .listings
        .iter()
        .find(|listing| listing.title == title);
    listing.map_or(&[], |listing| listing.rows.as_slice())
}

#[test]
#[ignore = "needs a server, see docs/development.md"]
fn of_mongo_have_kinds_and_counts() {
    let server = single();
    let database = "of_places";
    server.run(
        database,
        doc! { "insert": "orders", "documents": [{ "a": 1 }, { "a": 2 }] },
    );
    server.run(database, doc! { "create": "empty-1" });
    server.run(
        database,
        doc! { "create": "open", "viewOn": "orders", "pipeline": [] },
    );
    let series = doc! { "timeField": "at", "metaField": "sensor" };
    server.run(
        database,
        doc! { "create": "readings", "timeseries": series },
    );

    let store = server.open();
    let databases = store.places(None, &Control::default()).unwrap();
    let find = |name: &str| databases.iter().find(|entry| entry.place.name() == name);
    assert!(find("admin").unwrap().is_system);
    let entry = find(database).unwrap();
    assert_eq!(entry.place, Place::new(PlaceKind::Database, [database]));
    assert!(!entry.is_system);
    let expected = [
        ("empty-1", PlaceKind::Collection, Some(0)),
        ("open", PlaceKind::View, None),
        ("orders", PlaceKind::Collection, Some(2)),
        ("readings", PlaceKind::TimeSeries, None),
    ];
    let expected = expected.map(|(name, kind, count)| (name.to_owned(), kind, count));
    assert_eq!(collections(&store, database), expected);
}

#[test]
#[ignore = "needs a server, see docs/development.md"]
fn of_mongo_contain_the_database_of_the_connection() {
    let server = Mongo::start(Settings::default());
    let names = |store: &DataStore| -> Vec<(String, bool)> {
        let entries = store.places(None, &Control::default()).unwrap().into_iter();
        entries
            .filter(|entry| !entry.is_system)
            .map(|entry| (entry.place.name().to_owned(), entry.is_missing()))
            .collect()
    };
    let missing = |name: &str| (name.to_owned(), true);
    let created = |name: &str| (name.to_owned(), false);
    assert_eq!(names(&server.open()), [missing("test")]);
    let shop = try_open(server.with(|cluster| {
        cluster.server.database = Some("shop".to_owned());
    }))
    .unwrap();
    server.run("crm", doc! { "insert": "users", "documents": [{ "a": 1 }] });
    assert_eq!(names(&server.open()), [created("crm")]);
    assert_eq!(names(&shop), [created("crm"), missing("shop")]);
    assert_eq!(collections(&shop, "shop"), []);
    server.run(
        "shop",
        doc! { "insert": "orders", "documents": [{ "a": 1 }] },
    );
    assert_eq!(names(&shop), [created("crm"), created("shop")]);
}

#[test]
#[ignore = "needs a server, see docs/development.md"]
fn of_mongo_are_only_the_permitted_ones() {
    let server = Mongo::start(Settings {
        has_users: true,
        ..Settings::default()
    });
    for name in ["orders", "secrets"] {
        server.run("shop", doc! { "insert": name, "documents": [{ "a": 1 }] });
    }
    server.run("crm", doc! { "insert": "users", "documents": [{ "a": 1 }] });
    let resource = doc! { "db": "shop", "collection": "orders" };
    let privilege = doc! { "resource": resource, "actions": ["find"] };
    let role = doc! { "createRole": "reader", "privileges": [privilege], "roles": [] };
    server.run("shop", role);
    let user = doc! { "createUser": "guest", "pwd": PASSWORD, "roles": ["reader"] };
    server.run("shop", user);
    let store = try_open(server.with(|cluster| {
        cluster.server.user = "guest".to_owned();
        cluster.server.database = Some("shop".to_owned());
        cluster.options = "authSource=shop".to_owned();
    }))
    .unwrap();
    let databases = store.places(None, &Control::default()).unwrap();
    let names: Vec<&str> = databases.iter().map(|entry| entry.place.name()).collect();
    assert_eq!(names, ["shop"]);
    // The user must not count the documents.
    let expected = [("orders".to_owned(), PlaceKind::Collection, None)];
    assert_eq!(collections(&store, "shop"), expected);
    let structure = store.structure(&collection("shop", "orders"), &Control::default());
    assert!(
        matches!(structure, Err(Error::Server(_)) | Ok(_)),
        "{structure:?}"
    );
}

#[test]
#[ignore = "needs a server, see docs/development.md"]
fn of_mongo_have_a_structure() {
    let server = single();
    let database = "of_structure";
    let rule = doc! { "total": { "$gte": 0 } };
    server.run(database, doc! { "create": "orders", "validator": &rule });
    let documents: Vec<Bson> = (0..1_500)
        .map(|number| {
            let items = vec![doc! { "name": "Tea", "count": number }; 2];
            let mut order = doc! { "_id": number, "total": 1.5, "items": items };
            if number % 2 == 0 {
                order.insert("note", "x");
            }
            order.into()
        })
        .collect();
    server.run(
        database,
        doc! { "insert": "orders", "documents": documents },
    );
    let index = doc! {
        "key": { "total": -1 },
        "name": "by total",
        "unique": false,
        "partialFilterExpression": { "note": "x" },
    };
    server.run(
        database,
        doc! { "createIndexes": "orders", "indexes": [index] },
    );

    let store = server.open();
    let place = collection(database, "orders");
    let structure = store.structure(&place, &Control::default()).unwrap();
    let fields = rows(&structure, "Fields");
    let field = |path: &str| fields.iter().find(|row| row[0] == path).unwrap();
    assert_eq!(field("_id")[1..], ["int", "100%"]);
    assert_eq!(field("total")[1..], ["double", "100%"]);
    assert_eq!(field("items[].name")[1..], ["string", "100%"]);
    let share: u32 = field("note")[2].trim_end_matches('%').parse().unwrap();
    assert!((35..=65).contains(&share), "{share}");
    let note = structure.listings[0].note.as_deref().unwrap();
    assert!(note.contains("a sample of 1000 documents"), "{note}");

    let indexes = rows(&structure, "Indexes");
    assert_eq!(indexes[0], ["_id_", r#"{"_id": 1}"#, ""]);
    let by_total = ["by total", r#"{"total": -1}"#, r#"partial: {"note": "x"}"#];
    assert_eq!(indexes[1], by_total);
    let options = rows(&structure, "Options");
    assert!(options.contains(&vec![
        "validator".to_owned(),
        r#"{"total": {"$gte": 0}}"#.to_owned()
    ]));
    let statistics = rows(&structure, "Statistics");
    assert_eq!(statistics[0], ["Documents", "1500"]);
    assert_eq!(statistics.len(), 5, "{statistics:?}");
    let definition = structure.definition.unwrap();
    assert!(definition.starts_with(r#"db.createCollection("orders", {"validator""#));
    assert!(definition.contains(r#"db.orders.createIndex({"total": -1}, {"name": "by total""#));

    server.run(
        database,
        doc! { "create": "open", "viewOn": "orders", "pipeline": [] },
    );
    let view = Place::new(PlaceKind::View, [database, "open"]);
    let structure = store.structure(&view, &Control::default()).unwrap();
    let titles: Vec<&str> = structure
        .listings
        .iter()
        .map(|part| part.title.as_str())
        .collect();
    assert_eq!(titles, ["Fields", "Options"]);
    let missing = store.structure(&collection(database, "none"), &Control::default());
    assert!(missing.unwrap_err().to_string().contains("does not exist"));
}

#[test]
#[ignore = "needs a server, see docs/development.md"]
fn of_mongo_return_after_a_restart() {
    let server = Mongo::start(Settings::default());
    server.run(
        "shop",
        doc! { "insert": "orders", "documents": [{ "a": 1 }] },
    );
    let mut profile = server.profile();
    profile.connect_timeout = std::time::Duration::from_secs(3);
    let store = DataStore::open(profile, Password::none(), &Control::default()).unwrap();
    assert_eq!(collections(&store, "shop").len(), 1);
    server.stop();
    let error = store.places(None, &Control::default()).unwrap_err();
    let Error::Connect { address, .. } = &error else {
        panic!("{error:?}");
    };
    assert_eq!(*address, format!("localhost:{}", server.port));
    server.launch();
    // The driver notices the server without a request.
    wait_until(|| store.places(None, &Control::default()).is_ok());
    assert_eq!(collections(&store, "shop").len(), 1);
}
