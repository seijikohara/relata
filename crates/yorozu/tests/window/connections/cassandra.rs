//! The settings of a connection to Cassandra.

use yorozu_core::{Server, Target};

use super::*;

/// The position in the choice of the databases.
const CASSANDRA: usize = 9;
const READABLE_PASSWORD: &str = "The password crosses the network as readable text. Turn on \
                                 encryption, or use an SSH tunnel.";

/// Returns the server of a connection to Cassandra.
fn server(saved: &SavedConnection) -> &Server {
    match &saved.profile.target {
        Target::Cassandra(server) => server,
        other => panic!("{other:?} is not Cassandra"),
    }
}

#[gpui_kit::test]
fn a_keyspace_and_a_sign_in_are_optional(cx: &mut TestAppContext) {
    let mut desk = Desk::new(cx);
    desk.press("cmd-n");
    desk.select_value("kinds", CASSANDRA);
    for (name, example) in [
        ("Host", "127.0.0.1"),
        ("User", "User"),
        ("Password", "Password"),
        ("Keyspace", "Optional"),
    ] {
        assert_eq!(desk.example(name).as_deref(), Some(example), "{name}");
    }
    assert_eq!(desk.example("Database name"), None);
    assert_eq!(desk.label("other-product"), None);
    desk.click("perform");
    let saved = desk.last_connection();
    let server = server(&saved);
    assert_eq!((server.host.as_str(), server.port), ("127.0.0.1", 9042));
    assert_eq!((server.user.as_str(), &server.database), ("", &None));
    assert_eq!(saved.password, PasswordSource::None);
}

#[gpui_kit::test]
fn a_saved_connection_to_cassandra_returns(cx: &mut TestAppContext) {
    let mut desk = Desk::new(cx);
    desk.paste_url("jdbc:cassandra://db1:9043,db2:9043/shop?localdatacenter=dc1&user=mina");
    desk.fill_field("Password", "cat");
    desk.click("perform");
    let saved = desk.last_connection();
    assert_eq!(saved.name, "shop on db1");
    assert_eq!(saved.password, PasswordSource::Keychain);
    assert_eq!(
        (server(&saved).port, &server(&saved).tls),
        (9043, &Tls::Off)
    );
    let id = saved.id.clone();

    desk.shell(|shell, window, cx| shell.edit_connection(&id, window, cx));
    for (name, text) in [
        ("Host", "db1"),
        ("Port", "9043"),
        ("User", "mina"),
        ("Keyspace", "shop"),
    ] {
        assert_eq!(desk.field_text(name), text, "{name}");
    }
    desk.click("perform");
    assert_eq!(desk.last_connection(), saved);

    desk.shell(|shell, window, cx| shell.duplicate_connection(&id, window, cx));
    desk.click("perform");
    let copy = desk.last_connection();
    assert_ne!(copy.id, saved.id);
    assert_eq!(copy.profile, saved.profile);
}

#[gpui_kit::test]
fn a_password_without_encryption_has_a_warning(cx: &mut TestAppContext) {
    let mut desk = Desk::new(cx);
    desk.paste_url("cassandra://mina:cat@db.example.com/shop");
    let warning = desk.label("password-warning");
    assert_eq!(warning.as_deref(), Some(READABLE_PASSWORD));
    // A server on this Mac gets no password from the network.
    desk.fill_field("Host", "localhost");
    assert!(!desk.has("password-warning"));
}
