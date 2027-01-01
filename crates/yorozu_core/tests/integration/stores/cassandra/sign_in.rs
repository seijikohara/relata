//! The sign-in, the encryption, and the end of a server.

use std::time::Duration;

use yorozu_core::{Control, DataStore, Error, Tls};

use super::{LIMITED_USER, TestServer, relay, table, texts, try_open, try_page};
use crate::servers::{PASSWORD, USER, free_port};

fn places(store: &DataStore) -> Result<usize, Error> {
    let places = store.places(None, &Control::default());
    places.map(|places| places.len())
}

#[test]
#[ignore = "needs a server, see docs/development.md"]
fn only_the_right_password_opens_the_store() {
    let server = TestServer::shared();
    let store = server.open();
    let info = store.info();
    assert_eq!(info.product, "Apache Cassandra");
    assert!(info.version.starts_with(['4', '5']), "{info:?}");
    assert_eq!(info.database, None);
    let user = |name: &str| server.profile(|server| server.user = name.to_owned());
    for (user, password) in [
        (user(USER), "wrong-password"),
        (user(USER), ""),
        (user("nobody"), PASSWORD),
        (user(""), ""),
        (user(""), "wrong-password"),
    ] {
        match try_open(user, password) {
            Err(Error::Authentication(reason)) => {
                assert!(!reason.contains("wrong-password"), "{reason}");
            }
            other => panic!("{other:?} is no rejection"),
        }
    }
}

#[test]
#[ignore = "needs a server, see docs/development.md"]
fn the_keyspace_of_the_settings_must_exist() {
    let server = TestServer::shared();
    let open = |keyspace: &str| {
        let keyspace = Some(keyspace.to_owned());
        try_open(
            server.profile(|server| server.database = keyspace),
            PASSWORD,
        )
    };
    let store = open("system_schema").unwrap();
    assert_eq!(store.info().database.as_deref(), Some("system_schema"));
    assert_eq!(open("").unwrap().info().database, None);
    let error = open("missing'keyspace").unwrap_err();
    assert!(error.to_string().contains("missing'keyspace"), "{error}");
}

#[test]
#[ignore = "needs a server, see docs/development.md"]
fn a_user_with_few_rights_can_see_the_tables() {
    let server = TestServer::shared();
    server
        .prepare("rights", "id int PRIMARY KEY, a int")
        .run("INSERT INTO rights.t (id, a) VALUES (1, 2)");
    let profile = server.profile(|server| server.user = LIMITED_USER.to_owned());
    let store = try_open(profile, PASSWORD).unwrap();
    let control = Control::default();
    assert!(places(&store).unwrap() > 1);
    let structure = store.structure(&table("rights"), &control).unwrap();
    assert!(structure.definition.unwrap().contains("CREATE TABLE"));
    match try_page(&store, &table("rights"), &super::all()) {
        Err(Error::Server(error)) => {
            assert_eq!(error.code, "2100");
            assert!(error.message.contains("limited"), "{error:?}");
        }
        other => panic!("{other:?} is no rejection"),
    }
}

#[test]
#[ignore = "needs a server, see docs/development.md"]
fn each_encryption_works() {
    let server = TestServer::shared();
    let open = |host: &str, tls| {
        let profile = server.profile(|settings| {
            settings.host = host.to_owned();
            settings.tls = tls;
        });
        try_open(profile, PASSWORD)
    };
    let verified = |file: Option<&str>| Tls::Verified {
        ca_file: file.map(|file| server.files.path(file)),
    };
    for (host, tls) in [
        ("localhost", verified(Some("ca.pem"))),
        ("localhost", Tls::Unverified),
        ("127.0.0.1", Tls::Unverified),
        ("localhost", Tls::Off),
    ] {
        places(&open(host, tls).unwrap()).unwrap();
    }
    // The certificate has the name `localhost`, and the system does not know the authority.
    for (host, tls) in [
        ("127.0.0.1", verified(Some("ca.pem"))),
        ("localhost", verified(None)),
    ] {
        let error = open(host, tls).unwrap_err();
        assert!(matches!(error, Error::Tls(_)), "{error:?}");
    }
}

#[test]
#[ignore = "needs a server, see docs/development.md"]
fn a_port_without_a_server_has_an_explanation() {
    let server = TestServer::shared();
    let profile = server.profile(|settings| settings.port = free_port());
    let error = try_open(profile, PASSWORD).unwrap_err();
    assert!(matches!(error, Error::Connect { .. }), "{error:?}");
}

#[test]
#[ignore = "needs a server, see docs/development.md"]
fn a_request_needs_no_list_of_the_servers() {
    let server = TestServer::shared();
    // The driver reads the list on a connection of its own.
    let port = relay(server.port, |request| {
        let is_list = request.contains("system.peers");
        (!is_list).then_some(Duration::ZERO)
    });
    let store = try_open(server.profile(|settings| settings.port = port), PASSWORD).unwrap();
    for _ in 0..3 {
        assert!(places(&store).unwrap() > 1);
    }
}

#[test]
#[ignore = "needs a server, see docs/development.md"]
fn a_store_continues_after_the_restart_of_the_server() {
    let mut server = TestServer::start();
    server
        .prepare("kept", "id int PRIMARY KEY, a int")
        .run("INSERT INTO kept.t (id, a) VALUES (1, 2)");
    let store = server.open();
    let expected = [r#"{"id": 1, "a": 2}"#];
    assert_eq!(texts(&store, &table("kept"), ""), expected);
    server.stop();
    let error = try_page(&store, &table("kept"), &super::all()).unwrap_err();
    assert!(
        matches!(error, Error::ConnectionLost(_) | Error::Connect { .. }),
        "{error:?}"
    );
    server.run();
    assert_eq!(texts(&store, &table("kept"), ""), expected);
}
