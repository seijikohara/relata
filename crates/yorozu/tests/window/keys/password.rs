//! The warning about a password that everybody in the network can read.

use gpui_kit::component::WindowExt as _;

use super::*;

const WARNING: &str = "The password crosses the network as readable text. Turn on encryption, \
                       or use an SSH tunnel.";

/// Returns the warning in the dialog for a new connection.
fn warning(desk: &mut Browser<'_>, url: &str) -> Option<String> {
    desk.press("cmd-n");
    desk.write(url);
    let warning = desk.label("password-warning");
    desk.press("escape");
    warning
}

#[gpui_kit::test]
fn a_readable_password_has_a_warning(cx: &mut TestAppContext) {
    let mut desk = Browser::new(cx);
    for url in [
        "redis://:secret@db.example.com:6379/0",
        "redis://leo:secret@192.0.2.7:6379",
        "neo4j://neo4j:secret@db.example.com:7474",
        "http://elastic:secret@db.example.com:9200",
        // An API key.
        "opensearch://:secret@db.example.com",
    ] {
        assert_eq!(warning(&mut desk, url).as_deref(), Some(WARNING), "{url}");
    }
}

#[gpui_kit::test]
fn a_safe_connection_has_no_warning(cx: &mut TestAppContext) {
    let mut desk = Browser::new(cx);
    for url in [
        "rediss://:secret@db.example.com:6379/0",
        "redis://:secret@localhost:6379/0",
        "redis://:secret@LOCALHOST:6379/0",
        "redis://:secret@127.0.0.1:6379/0",
        "redis://:secret@[::1]:6379/0",
        "redis://db.example.com:6379/0",
        "https://elastic:secret@db.example.com:9200",
        "elasticsearch://elastic:secret@localhost",
        // The server receives only a proof of the password.
        "mysql://leo:secret@db.example.com/shop",
    ] {
        assert_eq!(warning(&mut desk, url), None, "{url}");
    }
}

#[gpui_kit::test]
fn the_warning_does_not_prevent_the_connection(cx: &mut TestAppContext) {
    let mut desk = Browser::new(cx);
    desk.press("cmd-n");
    desk.write("redis://:secret@db.example.com:6379/0");
    assert!(desk.has("password-warning"));
    desk.select_value("encryption", 0);
    assert!(!desk.has("password-warning"));
    desk.select_value("encryption", 2);
    assert!(desk.has("password-warning"));
    desk.click("perform");
    assert!(desk.act(|window, cx| !window.has_active_dialog(cx)));
}
