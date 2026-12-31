//! The sign-in, the encryption, and the description of the server.

use std::fs;

use yorozu_core::{
    Control, Data, DataStore, Error, Password, Place, PlaceEntry, PlaceKind, Reply, Tls,
};

use super::{DATABASE, TestServer, label, run, try_open, try_run, value};
use crate::servers::PASSWORD;

#[test]
#[ignore = "needs a server, see docs/development.md"]
fn only_the_right_password_opens_the_store() {
    let server = TestServer::shared();
    let store = server.open();
    // The server rejects a user for some seconds after three wrong passwords.
    let users = ["wrong", "missing"];
    for user in users {
        run(
            &store,
            &format!("CREATE USER {user} SET PASSWORD 'right-password' CHANGE NOT REQUIRED"),
        );
    }
    let user = |name: &str| server.profile(|server| server.user = name.to_owned());
    let signed_in = try_open(user("wrong"), "right-password").unwrap();
    let rows = "SHOW CURRENT USER YIELD user";
    assert_eq!(value(&signed_in, rows).as_text(), Some("wrong"));

    for (user, password) in [
        (user("wrong"), "wrong-password"),
        (user("missing"), ""),
        (user("nobody"), PASSWORD),
        (user(""), ""),
    ] {
        match try_open(user, password) {
            Err(Error::Authentication(reason)) => {
                assert!(!reason.contains("wrong-password"), "{reason}");
            }
            other => panic!("{other:?} is no rejection"),
        }
    }
    // The name is missing, so the user of a new installation signs in.
    assert!(try_open(user(""), PASSWORD).is_ok());

    let missing = server.profile(|server| server.database = Some("nothing".to_owned()));
    let error = try_open(missing, PASSWORD).unwrap_err();
    let Error::Server(error) = error else {
        panic!("{error:?} is not from the server");
    };
    assert!(error.code.ends_with("DatabaseNotFound"), "{error:?}");
    for user in users {
        run(&store, &format!("DROP USER {user}"));
    }
}

#[test]
#[ignore = "needs a server, see docs/development.md"]
fn a_store_gets_a_new_password() {
    let server = TestServer::shared();
    let store = server.open();
    let file = server.files.path("rotated-password");
    fs::write(&file, "first-password").unwrap();
    run(
        &store,
        "CREATE USER rotated SET PASSWORD 'first-password' CHANGE NOT REQUIRED",
    );
    let profile = server.profile(|server| server.user = "rotated".to_owned());
    let command = Password::command(format!("cat '{}'", file.display()));
    let rotated = DataStore::open(profile, command, &Control::default()).unwrap();
    assert_eq!(value(&rotated, "RETURN 1 AS x"), Data::integer(1));
    fs::write(&file, "second-password").unwrap();
    run(
        &store,
        "ALTER USER rotated SET PASSWORD 'second-password' CHANGE NOT REQUIRED",
    );
    assert_eq!(value(&rotated, "RETURN 2 AS x"), Data::integer(2));
    run(&store, "DROP USER rotated");
    let error = try_run(&rotated, "RETURN 3 AS x").unwrap_err();
    assert!(matches!(error, Error::Authentication(_)), "{error:?}");
}

#[test]
#[ignore = "needs a server, see docs/development.md"]
fn each_encryption_works() {
    let server = TestServer::shared();
    let open = |host: &str, tls| {
        let profile = server.profile(|settings| {
            settings.host = host.to_owned();
            settings.port = server.tls_port;
            settings.tls = tls;
        });
        try_open(profile, PASSWORD)
    };
    let verified = |file: Option<&str>| Tls::Verified {
        ca_file: file.map(|file| server.files.path(file)),
    };
    for tls in [Tls::Unverified, verified(Some("ca.pem"))] {
        let store = open("localhost", tls).unwrap();
        assert_eq!(value(&store, "RETURN 1"), Data::integer(1));
    }
    // The certificate has the name `localhost`, and macOS does not know the authority.
    for (host, tls) in [
        ("127.0.0.1", verified(Some("ca.pem"))),
        ("localhost", verified(None)),
    ] {
        let error = open(host, tls).unwrap_err();
        assert!(matches!(error, Error::Tls(_)), "{error:?}");
    }
    // A new server compares the host with its certificate.
    if let Err(error) = open("127.0.0.1", Tls::Unverified) {
        assert!(error.to_string().contains("certificate"), "{error:?}");
    }
    // The port accepts only encrypted connections.
    let error = open("localhost", Tls::Off).unwrap_err();
    assert!(
        matches!(error, Error::Connect { .. } | Error::NotPossible(_)),
        "{error:?}"
    );
}

#[test]
#[ignore = "needs a server, see docs/development.md"]
fn a_wrong_port_has_an_explanation() {
    let server = TestServer::shared();
    // The port for Bolt also answers requests with HTTP.
    let profile = server.profile(|settings| settings.port = server.bolt_port);
    let error = try_open(profile, PASSWORD).unwrap_err();
    assert!(
        matches!(error, Error::Connect { .. } | Error::NotPossible(_)),
        "{error:?}"
    );
}

#[test]
#[ignore = "needs a server, see docs/development.md"]
fn a_store_lists_the_places() {
    let server = TestServer::shared();
    let store = server.open();
    let info = store.info();
    assert_eq!(info.product, "Neo4j");
    assert!(info.version.contains('.'), "{}", info.version);
    assert_eq!(info.database.as_deref(), Some(DATABASE));

    run(
        &store,
        "CREATE (:`List a``b\\u005Cu0060` {x: 1})-[:LISTED]->(:ListB), (:ListB)",
    );
    let control = Control::default();
    let databases = store.places(None, &control).unwrap();
    let names: Vec<(&str, bool)> = databases
        .iter()
        .map(|entry| (entry.place.name(), entry.is_system))
        .collect();
    assert_eq!(names, [(DATABASE, false), ("system", true)]);

    let places = store.places(Some(&databases[0].place), &control).unwrap();
    let count = |kind, name: &str| {
        let mut entries = places.iter();
        let is_same = |entry: &&PlaceEntry| entry.place.kind == kind && entry.place.name() == name;
        entries.find(is_same).unwrap().count
    };
    assert_eq!(count(PlaceKind::Label, "List a`b\\u0060"), Some(1));
    assert_eq!(count(PlaceKind::Label, "ListB"), Some(2));
    assert_eq!(count(PlaceKind::RelationshipType, "LISTED"), Some(1));
    let system = store.places(Some(&databases[1].place), &control).unwrap();
    assert!(system.is_empty());
    assert!(
        store
            .places(Some(&label("ListB")), &control)
            .unwrap()
            .is_empty()
    );

    let suggestions = store.console().suggest("MATCH (n:ListB", 14, None);
    assert_eq!(suggestions.candidates[0].insert, "ListB");
}

#[test]
#[ignore = "needs a server, see docs/development.md"]
fn a_place_has_a_structure() {
    let server = TestServer::shared();
    let store = server.open();
    for text in [
        "CREATE CONSTRAINT described_id FOR (n:Described) REQUIRE n.id IS UNIQUE",
        "CREATE INDEX described_name FOR (n:Described) ON (n.name, n.id)",
        "CREATE INDEX describes_k FOR ()-[r:DESCRIBES]-() ON (r.k)",
        "CREATE (:Described {id: 1, name: 'a', tags: [1]})-[:DESCRIBES {k: 1}]->(:Told2 {x: 1}), \
         (:Described {id: 2, name: 7})",
    ] {
        run(&store, text);
    }
    let control = Control::default();
    let structure = store.structure(&label("Described"), &control).unwrap();
    let titles: Vec<&str> = structure
        .listings
        .iter()
        .map(|listing| listing.title.as_str())
        .collect();
    assert_eq!(
        titles,
        ["Properties", "Relationships", "Indexes", "Constraints"]
    );
    let rows: Vec<_> = structure.listings.iter().map(|item| &item.rows).collect();
    assert_eq!(
        *rows[0],
        [
            ["id", "INTEGER", "100%"],
            ["name", "INTEGER, STRING", "100%"],
            ["tags", "LIST<INTEGER>", "50%"],
        ]
    );
    assert_eq!(*rows[1], [["DESCRIBES", "Outgoing", "Told2", "1"]]);
    assert_eq!(rows[2].len(), 2);
    assert_eq!(
        rows[2][1][..4],
        ["described_name", "RANGE", "Described", "name, id"]
    );
    assert_eq!(rows[3][0][0], "described_id");
    // The definition creates the same objects again.
    let definition = structure.definition.unwrap();
    run(&store, "DROP INDEX described_name");
    run(&store, "DROP CONSTRAINT described_id");
    let commands = store.console().plan(&definition, 0..definition.len());
    assert_eq!(commands.len(), 2, "{definition}");
    for command in commands {
        run(&store, &command.text);
    }
    let again = store.structure(&label("Described"), &control).unwrap();
    assert_eq!(again.definition, Some(definition));

    let place = Place::new(PlaceKind::RelationshipType, [DATABASE, "DESCRIBES"]);
    let structure = store.structure(&place, &control).unwrap();
    assert_eq!(structure.listings.len(), 3);
    assert_eq!(structure.listings[0].rows, [["k", "INTEGER", "100%"]]);
    assert_eq!(structure.listings[1].rows[0][0], "describes_k");
    let database = |name: &str| Place::new(PlaceKind::Database, [name]);
    let structure = store.structure(&database(DATABASE), &control).unwrap();
    assert!(structure.listings[0].rows.len() >= 3);
    let system = store.structure(&database("system"), &control).unwrap();
    assert!(system.listings.is_empty());
}

#[test]
#[ignore = "needs a server, see docs/development.md"]
fn a_store_connects_again_after_a_restart() {
    let mut server = TestServer::start();
    let store = server.open();
    run(&store, "CREATE (:Kept)");
    server.stop();
    let error = try_run(&store, "RETURN 1").unwrap_err();
    assert!(
        matches!(error, Error::Connect { .. } | Error::ConnectionLost(_)),
        "{error:?}"
    );
    server.run();
    let replies = run(&store, "MATCH (n:Kept) RETURN count(n) AS n");
    assert_eq!(
        replies,
        [Reply::Rows {
            columns: ["n".to_owned()].into(),
            rows: vec![vec![Data::integer(1)]],
        }]
    );
    store.close();
    assert_eq!(try_run(&store, "RETURN 1").unwrap_err(), Error::Closed);
}
