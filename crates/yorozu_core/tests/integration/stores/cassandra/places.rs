//! The lists of the places, and their descriptions.

use yorozu_core::{Control, Place, PlaceEntry, PlaceKind};

use super::{TestServer, documents, table};

#[test]
#[ignore = "needs a server, see docs/development.md"]
fn a_keyspace_lists_its_tables_and_views() {
    let server = TestServer::shared();
    let cql = server.prepare("listed", "id int PRIMARY KEY, a int");
    cql.run("CREATE TABLE listed.\"A\" (id int PRIMARY KEY)");
    cql.run(
        "CREATE MATERIALIZED VIEW listed.by_a AS SELECT * FROM listed.t WHERE a IS NOT NULL \
         AND id IS NOT NULL PRIMARY KEY (a, id)",
    );
    let store = server.open();
    let control = Control::default();
    let keyspaces = store.places(None, &control).unwrap();
    let find = |name: &str| {
        let mut entries = keyspaces.iter();
        entries.find(|entry| entry.place.path == [name]).unwrap()
    };
    assert_eq!(
        *find("listed"),
        PlaceEntry {
            place: Place::new(PlaceKind::Namespace, ["listed"]),
            count: None,
            is_system: false,
        }
    );
    for name in [
        "system",
        "system_schema",
        "system_views",
        "system_virtual_schema",
    ] {
        assert!(find(name).is_system, "{name}");
    }
    assert!(keyspaces.is_sorted_by_key(|entry| &entry.place.path));

    let tables = store.places(Some(&find("listed").place), &control).unwrap();
    let tables: Vec<_> = tables
        .iter()
        .map(|entry| (entry.place.kind, entry.place.name(), entry.is_system))
        .collect();
    assert_eq!(
        tables,
        [
            (PlaceKind::Table, "A", false),
            (PlaceKind::View, "by_a", false),
            (PlaceKind::Table, "t", false),
        ]
    );
    assert_eq!(
        store.places(Some(&table("listed")), &control),
        Ok(Vec::new())
    );
    let calculated = store.places(Some(&find("system_views").place), &control);
    let calculated = calculated.unwrap();
    let settings = calculated
        .iter()
        .find(|entry| entry.place.name() == "settings")
        .unwrap();
    assert!(settings.is_system && settings.place.kind == PlaceKind::Table);
    assert!(!documents(&store, &settings.place, "").is_empty());
}

#[test]
#[ignore = "needs a server, see docs/development.md"]
fn a_table_has_a_description() {
    let server = TestServer::shared();
    let cql = server.prepare("described", "id int PRIMARY KEY");
    cql.run(
        "CREATE TABLE described.orders (b text, a text, at timestamp, n int, city text static, \
         tags frozen<list<int>>, \"Z\" int, PRIMARY KEY ((b, a), at, n)) \
         WITH CLUSTERING ORDER BY (at DESC, n ASC) AND comment = 'The orders' \
         AND default_time_to_live = 60 AND gc_grace_seconds = 5",
    );
    cql.run("CREATE INDEX by_z ON described.orders (\"Z\")");
    cql.run("CREATE INDEX by_tags ON described.orders (FULL(tags)) USING 'sai'");
    cql.run(
        "CREATE MATERIALIZED VIEW described.by_n AS SELECT b, a, at, n FROM described.orders \
         WHERE b IS NOT NULL AND a IS NOT NULL AND at IS NOT NULL AND n IS NOT NULL \
         PRIMARY KEY ((n, a), b, at)",
    );
    let store = server.open();
    let control = Control::default();
    let orders = Place::new(PlaceKind::Table, ["described", "orders"]);
    let structure = store.structure(&orders, &control).unwrap();
    let listing = |title: &str| {
        let mut listings = structure.listings.iter();
        listings.find(|listing| listing.title == title).unwrap()
    };
    assert_eq!(
        listing("Columns").rows,
        [
            ["b", "text", "Partition key"],
            ["a", "text", "Partition key"],
            ["at", "timestamp", "Clustering key, descending"],
            ["n", "int", "Clustering key"],
            ["Z", "int", ""],
            ["city", "text", "Static"],
            ["tags", "frozen<list<int>>", ""],
        ]
    );
    let indexes = &listing("Indexes").rows;
    assert_eq!(
        *indexes,
        [
            ["by_tags", "full(tags)", "sai"],
            ["by_z", "\"Z\"", "COMPOSITES"],
        ]
    );
    let views = &listing("Materialized views").rows;
    assert_eq!(*views, [["by_n", "(n, a), b, at"]]);
    let settings = &listing("Settings").rows;
    let setting = |name: &str| {
        let mut settings = settings.iter();
        settings.find(|row| row[0] == name).unwrap()[1].as_str()
    };
    assert_eq!(setting("Comment"), "The orders");
    assert_eq!(setting("Default time to live (seconds)"), "60");
    assert!(setting("Compaction").contains("Strategy"), "{settings:?}");
    assert!(setting("Caching").contains("keys: ALL"), "{settings:?}");
    let definition = structure.definition.unwrap();
    for part in [
        "CREATE TABLE described.orders (",
        "CREATE INDEX by_z",
        "CREATE MATERIALIZED VIEW described.by_n",
    ] {
        assert!(definition.contains(part), "{definition}");
    }

    let view = Place::new(PlaceKind::View, ["described", "by_n"]);
    let structure = store.structure(&view, &control).unwrap();
    let titles: Vec<&str> = structure
        .listings
        .iter()
        .map(|listing| listing.title.as_str())
        .collect();
    assert_eq!(titles, ["Columns", "Settings"]);
    let definition = structure.definition.unwrap();
    assert!(
        definition.starts_with("CREATE MATERIALIZED VIEW"),
        "{definition}"
    );

    let calculated = Place::new(PlaceKind::Table, ["system_views", "settings"]);
    let structure = store.structure(&calculated, &control).unwrap();
    assert_eq!(structure.definition, None);
    let columns = &structure.listings[0].rows;
    assert_eq!(columns[0], ["name", "text", "Partition key"]);
    let missing = Place::new(PlaceKind::Table, ["described", "missing"]);
    let error = store.structure(&missing, &control).unwrap_err();
    assert!(error.to_string().contains("described.missing"), "{error}");
}
