//! The sign-in, the encryption, and the description of the server.

use yorozu_core::{Control, Data, Error, PlaceEntry, PlaceKind, Reply, Tls};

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
    match open("127.0.0.1", Tls::Unverified) {
        Ok(_) => println!("connected"),
        Err(error) => println!("{error:?}"),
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
