//! The sign-in, the encryption, and the description of the server.

use yorozu_core::{Control, Error, KeyKind, KeyName, KeyQuery, Password, PlaceEntry, Reply, Tls};

use super::{Product, TestServer, content, for_both, place, run, try_open, try_run, value};
use crate::servers::{PASSWORD, USER};

for_both!(
    only_the_right_password_opens_the_store,
    each_encryption_works,
    a_store_describes_the_server,
    a_restricted_server_shows_its_keys,
    a_store_connects_again_after_a_restart,
);

fn only_the_right_password_opens_the_store(product: Product) {
    let server = TestServer::start(product, &[]);
    let user = |name: &str| server.profile(|server| server.user = name.to_owned());
    let store = try_open(user(USER), Password::text(PASSWORD)).unwrap();
    assert_eq!(value(&store, "ACL WHOAMI").as_text(), Some(USER));

    let rejected = |profile, password| match try_open(profile, password) {
        Err(Error::Authentication(reason)) => assert!(!reason.contains("wrong-password")),
        other => panic!("{other:?} is no rejection"),
    };
    rejected(user(USER), Password::text("wrong-password"));
    rejected(user(USER), Password::none());
    rejected(user("nobody"), Password::text(PASSWORD));

    // A server can have a password without a name.
    let password = PASSWORD.replace('\\', "\\\\").replace('"', "\\\"");
    run(&store, &format!("CONFIG SET requirepass \"{password}\""));
    assert!(try_open(user(""), Password::text(PASSWORD)).is_ok());
    rejected(user(""), Password::none());
    rejected(user(""), Password::text("wrong-password"));

    let missing = server.profile(|server| server.database = Some("99".to_owned()));
    let error = try_open(missing, Password::text(PASSWORD)).unwrap_err();
    assert!(matches!(error, Error::Server(_)), "{error:?}");
}

fn each_encryption_works(product: Product) {
    let server = TestServer::start(product, &[]);
    let open = |host: &str, tls| {
        let profile = server.profile(|settings| {
            settings.host = host.to_owned();
            settings.port = server.tls_port;
            settings.user = USER.to_owned();
            settings.tls = tls;
        });
        try_open(profile, Password::text(PASSWORD))
    };
    let verified = |file: Option<&str>| Tls::Verified {
        ca_file: file.map(|file| server.files.path(file)),
    };
    for tls in [Tls::Unverified, verified(Some("ca.pem"))] {
        let store = open("localhost", tls).unwrap();
        assert_eq!(value(&store, "PING").as_text(), Some("PONG"));
    }
    // The certificate has the name `localhost`, and macOS does not know the authority.
    for (host, tls) in [
        ("127.0.0.1", verified(Some("ca.pem"))),
        ("localhost", verified(None)),
    ] {
        let error = open(host, tls).unwrap_err();
        assert!(matches!(error, Error::Tls(_)), "{error:?}");
    }
    assert!(open("127.0.0.1", Tls::Unverified).is_ok());
    // The port accepts only encrypted connections.
    let error = open("localhost", Tls::Off).unwrap_err();
    assert!(matches!(error, Error::Connect { .. }), "{error:?}");
}

fn a_store_describes_the_server(product: Product) {
    let server = TestServer::start(product, &[]);
    let store = server.open();
    let info = store.info();
    let name = match product {
        Product::Redis => "Redis",
        Product::Valkey => "Valkey",
    };
    assert_eq!(info.product, name);
    assert!(info.version.contains('.'), "{}", info.version);
    assert_eq!(info.database.as_deref(), Some("0"));

    run(&store, "MSET user:1 a user:2 b plain c");
    run(&store, "EXPIRE plain 1000");
    let control = Control::default();
    let places = store.places(None, &control).unwrap();
    assert_eq!(places.len(), 16);
    let expected = PlaceEntry {
        place: place(0),
        count: Some(3),
        is_system: false,
    };
    assert_eq!(places[0], expected);
    assert_eq!(places[1].count, Some(0));
    assert!(store.places(Some(&place(0)), &control).unwrap().is_empty());

    let listings = store.structure(&place(0), &control).unwrap().listings;
    let titles: Vec<&str> = listings.iter().map(|item| item.title.as_str()).collect();
    assert_eq!(titles, ["Statistics", "Name prefixes", "Types"]);
    assert_eq!(listings[0].rows[0], ["Keys", "3"]);
    assert_eq!(listings[0].rows[1], ["Keys with an expiry", "1"]);
    assert_eq!(listings[1].rows[0][..3], ["user:", "2", "Text"]);
    assert_eq!(listings[2].rows[0][..2], ["Text", "3"]);
    for listing in &listings {
        for row in &listing.rows {
            assert_eq!(row.len(), listing.columns.len());
        }
    }
    let empty = store.structure(&place(5), &control).unwrap();
    assert_eq!(empty.listings[0].rows[0], ["Keys", "0"]);
}

/// A provider can remove commands. The server then also has only the old protocol.
fn a_restricted_server_shows_its_keys(product: Product) {
    let mut arguments = Vec::new();
    for command in ["HELLO", "COMMAND", "CONFIG", "MEMORY"] {
        arguments.extend(["--rename-command", command, ""]);
    }
    let server = TestServer::start(product, &arguments);
    let store = server.open();
    run(&store, "HSET h f v");
    run(&store, "ZADD z 0.1 m");
    let places = store.places(None, &Control::default()).unwrap();
    assert_eq!(places.len(), 1);
    assert_eq!(places[0].count, Some(2));
    let hash = content(&store, &KeyName::new("h")).unwrap();
    assert_eq!((hash.entry.kind, hash.entry.memory), (KeyKind::Hash, None));
    assert!(matches!(
        run(&store, "HGETALL h").as_slice(),
        [Reply::Rows { .. }]
    ));
    assert!(store.structure(&place(0), &Control::default()).is_ok());

    // The built-in list decides what a protected connection can do.
    store.set_allows_changes(false);
    assert!(try_run(&store, "GET a").is_ok());
    assert_eq!(try_run(&store, "SET a 1"), Err(Error::Protected));

    store.set_allows_changes(true);
    run(
        &store,
        "ACL SETUSER limited on nopass ~visible* +@read +@connection",
    );
    run(&store, "SET visible 1");
    let limited = server.profile(|server| server.user = "limited".to_owned());
    let limited = try_open(limited, Password::none()).unwrap();
    assert!(content(&limited, &KeyName::new("visible")).is_some());
    let keys = limited.keys().unwrap();
    let hidden = keys.read(&place(0), &KeyName::new("h"), None, &Control::default());
    let error = hidden.unwrap_err().to_string();
    assert!(error.contains("NOPERM"), "{error}");
    let query = KeyQuery {
        pattern: String::new(),
        kind: None,
        page_size: 10,
    };
    let page = keys.scan(&place(0), &query, None, &Control::default());
    let kinds: Vec<KeyKind> = page.unwrap().entries.iter().map(|key| key.kind).collect();
    assert_eq!(kinds.len(), 3);
    let hidden = kinds.iter().filter(|kind| **kind == KeyKind::Hidden);
    assert_eq!(hidden.count(), 2);
}

fn a_store_connects_again_after_a_restart(product: Product) {
    let mut server = TestServer::start(product, &[]);
    let store = server.open();
    run(&store, "SET a 1");
    assert!(content(&store, &KeyName::new("a")).is_some());
    let port = server.port;
    server.stop();
    let error = try_run(&store, "GET a").unwrap_err();
    assert!(matches!(error, Error::Connect { .. }), "{error:?}");
    let _server = TestServer::start_at(product, port, &[]);
    assert_eq!(content(&store, &KeyName::new("a")), None);
    assert_eq!(value(&store, "DBSIZE").as_integer(), Some(0));

    // The server can also end only the connections.
    run(&store, "CLIENT KILL TYPE normal SKIPME no");
    assert_eq!(content(&store, &KeyName::new("a")), None);
    run(&store, "SET a 1");
    let stopped = run(&store, "SHUTDOWN NOSAVE");
    assert_eq!(stopped, [Reply::Message("The server stopped.".to_owned())]);
    store.close();
    assert_eq!(try_run(&store, "GET a"), Err(Error::Closed));
}
