//! The settings of the connections, and the work that ends with a connection.

mod cassandra;
mod dynamodb;
mod search;

use gpui_kit::{ClipboardItem, component::WindowExt as _, point, px};
use yorozu::model::{ConnectionId, PasswordSource, SavedConnection, State};
use yorozu_core::Tls;

use super::*;

impl Desk<'_> {
    /// Returns the connection with the staging database.
    fn staging(&mut self) -> ConnectionId {
        ConnectionId::from("staging".to_owned())
    }

    fn is_open(&mut self) -> bool {
        self.cx.update(|cx| {
            let connections = self.shell.read(cx).connections().read(cx);
            let entry = connections.entry("staging");
            entry.is_some_and(|entry| matches!(entry.state, State::Open(_)))
        })
    }

    fn is_known(&mut self) -> bool {
        self.cx.update(|cx| {
            let connections = self.shell.read(cx).connections().read(cx);
            connections.entry("staging").is_some()
        })
    }

    /// Copies the text of the field with the focus.
    fn copied_text(&mut self) -> Option<String> {
        self.act(|_, cx| cx.write_to_clipboard(ClipboardItem::new_string("nothing".to_owned())));
        self.press("cmd-a");
        self.press("cmd-c");
        self.act(|_, cx| cx.read_from_clipboard())
            .and_then(|item| item.text())
            .filter(|text| text != "nothing")
    }

    /// Gives the focus to the field with the password.
    fn focus_password(&mut self) {
        self.act(|window, cx| {
            let button = window.find("toggle-mask").bounds();
            let field = button.center() - point(px(60.), px(0.));
            window.drag(field, field, cx);
        });
    }

    /// Opens a table, and changes one of its values.
    fn start_work(&mut self) {
        self.open("staging", "customers");
        self.edit(6, 3, "Osaka");
        assert!(self.unfinished_work().is_some());
    }
}

#[gpui_kit::test]
fn the_window_tells_the_user_about_a_damaged_connection(cx: &mut TestAppContext) {
    let folder = tempfile::tempdir().unwrap();
    let file = folder.path().join("connections.json");
    std::fs::write(file, r#"[{ "id": "1", "name": "Old shop" }]"#).unwrap();
    let store = Store::in_folder(folder.path());
    let mut desk = Desk::with_store(store, folder, cx);
    assert_eq!(desk.act(|window, cx| window.notifications(cx).len()), 1);
}

#[gpui_kit::test]
fn other_settings_do_not_discard_the_changes_without_a_question(cx: &mut TestAppContext) {
    let mut desk = Desk::new(cx);
    desk.start_work();
    let id = desk.staging();
    desk.shell(|shell, window, cx| shell.edit_connection(&id, window, cx));
    desk.click("protected");
    desk.click("perform");
    assert!(desk.is_open(), "the connection closed without a question");
    assert!(desk.unfinished_work().is_some());

    // The question gives the focus to "Cancel", which returns to the settings.
    desk.press("enter");
    assert!(desk.has_dialog());
    assert!(desk.is_open());
    desk.click("perform");
    desk.press("tab");
    desk.press("enter");
    assert!(!desk.has_dialog());
    assert!(!desk.is_open());
    assert!(desk.cx.update(|cx| desk.shell.read(cx).table().is_none()));
}

#[gpui_kit::test]
fn a_new_name_keeps_the_changes_and_asks_nothing(cx: &mut TestAppContext) {
    let mut desk = Desk::new(cx);
    desk.start_work();
    let id = desk.staging();
    desk.shell(|shell, window, cx| shell.edit_connection(&id, window, cx));
    desk.click(("color", 5usize));
    desk.click("perform");
    assert!(!desk.has_dialog());
    assert!(desk.is_open());
    assert!(desk.unfinished_work().is_some());
}

#[gpui_kit::test]
fn the_deletion_of_a_connection_asks_first(cx: &mut TestAppContext) {
    let mut desk = Desk::new(cx);
    desk.start_work();
    let id = desk.staging();
    desk.shell(|shell, window, cx| shell.delete_connection(&id, window, cx));
    desk.click("cancel");
    assert!(desk.is_open());
    desk.shell(|shell, window, cx| shell.delete_connection(&id, window, cx));
    desk.click("perform");
    assert!(!desk.is_known());
}

#[gpui_kit::test]
fn the_end_of_a_connection_asks_first(cx: &mut TestAppContext) {
    let mut desk = Desk::new(cx);
    desk.start_work();
    let id = desk.staging();
    desk.shell(|shell, window, cx| shell.disconnect(&id, window, cx));
    assert!(desk.is_open());
    desk.click("perform");
    assert!(!desk.is_open());
}

#[gpui_kit::test]
fn the_settings_are_saved_although_the_user_presses_escape(cx: &mut TestAppContext) {
    let mut desk = Desk::new(cx);
    desk.press("cmd-n");
    desk.write("mysql://leo:se%40cret@db.example.com:3307/shop");
    // The Keychain answers after both steps.
    desk.act(|window, cx| {
        window.click("perform", cx);
        window.press("escape", cx);
        assert!(window.has_active_dialog(cx));
    });
    assert!(!desk.has_dialog());
    let saved = desk.cx.update(|cx| {
        let connections = desk.shell.read(cx).connections().read(cx);
        connections.entries().last().unwrap().saved.clone()
    });
    assert_eq!(saved.name, "shop on db.example.com");
    let password = desk.secrets.read(&saved.id).unwrap();
    assert_eq!(password.as_deref(), Some("se@cret"));
}

#[gpui_kit::test]
fn the_form_hides_the_password(cx: &mut TestAppContext) {
    let mut desk = Desk::new(cx);
    desk.press("cmd-n");
    // The URL fills the field of the password.
    desk.write("mysql://leo:se%40cret@db.example.com:3307/shop");
    desk.focus_password();
    assert_eq!(desk.copied_text(), None);
    desk.click("toggle-mask");
    desk.focus_password();
    assert_eq!(desk.copied_text().as_deref(), Some("se@cret"));
}

#[gpui_kit::test]
fn the_field_for_a_url_does_not_keep_the_password(cx: &mut TestAppContext) {
    let url = "mysql://leo:cat@db.example.com/shop";
    let mut desk = Desk::new(cx);
    // Only the front window reports that a field lost the focus.
    desk.act(|window, _| window.activate_window());
    desk.press("cmd-n");
    desk.act(|_, cx| cx.write_to_clipboard(ClipboardItem::new_string(url.to_owned())));
    desk.press("cmd-v");
    assert_eq!(desk.copied_text(), None);
    desk.press("escape");

    // The user can also type the text. The field keeps it until the user leaves
    // the field.
    desk.press("cmd-n");
    for character in url.chars() {
        desk.write(&character.to_string());
    }
    assert_eq!(desk.copied_text().as_deref(), Some(url));
    desk.press("tab");
    desk.press("shift-tab");
    assert_eq!(desk.copied_text(), None);
    desk.press("enter");
    let saved = desk.cx.update(|cx| {
        let connections = desk.shell.read(cx).connections().read(cx);
        connections.entries().last().unwrap().saved.clone()
    });
    assert_eq!(saved.name, "shop on db.example.com");
    let password = desk.secrets.read(&saved.id).unwrap();
    assert_eq!(password.as_deref(), Some("cat"));
}

impl Desk<'_> {
    /// Pastes a URL into the settings of a new connection.
    fn paste_url(&mut self, url: &str) {
        self.press("cmd-n");
        self.paste_next_url(url);
    }

    /// Pastes a URL into the settings that are open.
    fn paste_next_url(&mut self, url: &str) {
        self.act(|_, cx| cx.write_to_clipboard(ClipboardItem::new_string(url.to_owned())));
        self.press("cmd-v");
    }

    /// Gives the focus to the field for a URL, which is above the kinds of the databases.
    fn focus_url(&mut self) {
        self.act(|window, cx| {
            let kind = window.within("kinds").find(0_usize).bounds();
            let field = kind.origin + point(px(60.), px(-22.));
            window.drag(field, field, cx);
        });
    }

    fn last_connection(&mut self) -> SavedConnection {
        self.cx.update(|cx| {
            let connections = self.shell.read(cx).connections().read(cx);
            connections.entries().last().unwrap().saved.clone()
        })
    }
}

/// The controls of the dialog before the last field, and some more.
const CONTROLS: usize = 40;

impl Desk<'_> {
    /// Returns the example in a field. The result is `None` if the dialog has no such field.
    fn example(&mut self, name: &str) -> Option<String> {
        let tree = self.accessibility_tree();
        let mut nodes = tree["nodes"].as_object()?.values();
        let aria = nodes.find_map(|node| {
            let aria = &node["aria"];
            (aria["label"] == name && aria["placeholder"].is_string()).then_some(aria)
        })?;
        Some(aria["placeholder"].as_str()?.to_owned())
    }

    /// Returns whether VoiceOver has a choice between values with the name.
    fn has_choice(&mut self, name: &str) -> bool {
        let tree = self.accessibility_tree();
        let mut nodes = tree["nodes"].as_object().unwrap().values();
        nodes.any(|node| node["aria"]["label"] == name && node["aria"]["role"] == "Group")
    }

    /// Gives the focus to a field.
    fn focus_field(&mut self, name: &str) {
        for _ in 0..CONTROLS {
            let tree = self.accessibility_tree();
            let focus = tree["gpui_focus"].as_str().unwrap_or_default();
            if tree["nodes"][focus]["aria"]["label"] == name {
                return;
            }
            self.press("tab");
        }
        panic!("the key Tab does not reach {name}");
    }

    /// Replaces the text of a field.
    fn fill_field(&mut self, name: &str, text: &str) {
        self.focus_field(name);
        self.press("cmd-a");
        self.press("backspace");
        if !text.is_empty() {
            self.write(text);
        }
    }

    /// Returns the text of a field.
    fn field_text(&mut self, name: &str) -> String {
        self.focus_field(name);
        self.focused_text().expect("the field has a text")
    }
}

#[gpui_kit::test]
fn a_server_without_a_sign_in_needs_no_password(cx: &mut TestAppContext) {
    let mut desk = Desk::new(cx);
    for (url, expected) in [
        ("redis://localhost:6379", PasswordSource::None),
        ("mongodb://localhost:27017", PasswordSource::None),
        ("redis://leo@localhost", PasswordSource::Keychain),
        ("redis://:cat@localhost", PasswordSource::Keychain),
    ] {
        desk.paste_url(url);
        desk.press("enter");
        assert!(!desk.has_dialog(), "{url}");
        assert_eq!(desk.last_connection().password, expected, "{url}");
    }
}

#[gpui_kit::test]
fn a_second_url_can_need_a_password(cx: &mut TestAppContext) {
    let mut desk = Desk::new(cx);
    let urls = [
        ("postgres://mina@db", PasswordSource::Keychain),
        ("mysql://mina@db", PasswordSource::Keychain),
        ("sqlserver://mina@db", PasswordSource::Keychain),
        ("mongodb://localhost", PasswordSource::None),
        ("redis://localhost", PasswordSource::None),
        ("neo4j://localhost", PasswordSource::None),
        ("mongodb://leo@shop", PasswordSource::Keychain),
        ("redis://leo@cache", PasswordSource::Keychain),
        ("neo4j://leo@graph", PasswordSource::Keychain),
    ];
    for (first, _) in &urls {
        for (second, expected) in &urls {
            desk.paste_url(first);
            desk.paste_next_url(second);
            desk.press("enter");
            assert!(!desk.has_dialog(), "{first}, {second}");
            let source = desk.last_connection().password;
            assert_eq!(source, *expected, "{first}, {second}");
        }
    }
    desk.paste_url("redis://localhost");
    desk.paste_next_url("mongodb://localhost");
    desk.paste_next_url("postgres://mina@db");
    desk.press("enter");
    assert_eq!(desk.last_connection().password, PasswordSource::Keychain);
}

#[gpui_kit::test]
fn a_url_does_not_change_the_choice_of_no_password(cx: &mut TestAppContext) {
    let mut desk = Desk::new(cx);
    // The app can have selected the same source before.
    for first in ["redis://localhost", "postgres://mina@db"] {
        for second in ["mysql://mina@shop", "redis://leo@cache"] {
            desk.paste_url(first);
            // The fourth source is “No password”. The font of the tests is wide, so the dialog
            // cuts the end of its tab.
            let start = point(px(8.), px(8.));
            desk.act(|window, cx| window.within("source").click_at(3_usize, start, cx));
            desk.focus_url();
            desk.paste_next_url(second);
            desk.click("perform");
            let saved = desk.last_connection();
            assert_eq!(saved.password, PasswordSource::None, "{first}, {second}");
            let server = saved.profile.server().unwrap();
            assert!(second.ends_with(&server.host), "{first}, {second}");
        }
    }
}

#[gpui_kit::test]
fn an_empty_password_without_a_user_is_not_saved(cx: &mut TestAppContext) {
    let mut desk = Desk::new(cx);
    desk.paste_url("redis://:cat@localhost");
    // The source is still the Keychain.
    desk.focus_password();
    desk.press("cmd-a");
    desk.press("backspace");
    desk.click("perform");
    assert_eq!(desk.last_connection().password, PasswordSource::None);
}

#[gpui_kit::test]
fn a_secret_option_of_a_url_is_not_saved(cx: &mut TestAppContext) {
    let mut desk = Desk::new(cx);
    let count = |desk: &mut Desk<'_>| {
        desk.cx.update(|cx| {
            let connections = desk.shell.read(cx).connections().read(cx);
            connections.entries().len()
        })
    };
    let before = count(&mut desk);
    for option in [
        "authMechanismProperties=AWS_SESSION_TOKEN:hunter2",
        "proxyPassword=hunter2",
        "tlsCertificateKeyFilePassword=hunter2",
        "unknownOption=hunter2",
    ] {
        desk.paste_url(&format!("mongodb://localhost/shop?{option}"));
        desk.press("enter");
        assert!(desk.has_dialog(), "{option}");
        assert_eq!(count(&mut desk), before, "{option}");
        desk.press("escape");
    }
    desk.paste_url("mongodb://localhost/shop?replicaSet=rs0");
    desk.press("enter");
    assert_eq!(count(&mut desk), before + 1);
    let file = desk.folder.path().join("settings/connections.json");
    assert!(!std::fs::read_to_string(file).unwrap().contains("hunter2"));
}

#[gpui_kit::test]
fn the_certificate_file_of_a_url_fills_its_field(cx: &mut TestAppContext) {
    let mut desk = Desk::new(cx);
    desk.paste_url("mongodb://localhost/shop?tls=true&tlsCAFile=/certificates/shop.pem");
    desk.press("enter");
    let saved = desk.last_connection();
    let ca_file = Some("/certificates/shop.pem".into());
    assert_eq!(
        saved.profile.server().unwrap().tls,
        Tls::Verified { ca_file }
    );
}
