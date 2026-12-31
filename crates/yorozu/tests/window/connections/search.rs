//! The settings of a connection to a search engine.

use yorozu_core::{DatabaseKind, Engine, Profile, Server, StoreKind, Target};

use super::*;

const PATH_IGNORED: &str = "Yorozu uses only the host and the port of the URL. It does not \
                            support a path, for example the path of a reverse proxy.";
/// The positions in the choice of the databases.
const MONGO_DB: usize = 4;
const REDIS: usize = 5;
const NEO4J: usize = 6;
const SEARCH: usize = 7;

impl Desk<'_> {
    fn select_search(&mut self) {
        self.select_value("kinds", SEARCH);
    }
}

/// Returns the server of a connection to a search engine.
fn server(saved: &SavedConnection) -> &Server {
    match &saved.profile.target {
        Target::Search(server) => server,
        other => panic!("{other:?} is not a search engine"),
    }
}

#[gpui_kit::test]
fn a_note_names_the_other_product(cx: &mut TestAppContext) {
    let mut desk = Desk::new(cx);
    desk.press("cmd-n");
    assert_eq!(desk.label("other-product"), None);
    for (index, expected) in [
        (SEARCH, Some("The connection also works with OpenSearch.")),
        (REDIS, Some("The connection also works with Valkey.")),
        (MONGO_DB, None),
        (NEO4J, None),
    ] {
        desk.select_value("kinds", index);
        assert_eq!(desk.label("other-product").as_deref(), expected, "{index}");
    }
}

#[gpui_kit::test]
fn the_name_of_a_database_does_not_reach_a_search_engine(cx: &mut TestAppContext) {
    let mut desk = Desk::new(cx);
    desk.paste_url("postgres://mina:cat@localhost/shop");
    desk.select_search();
    desk.click("perform");
    let saved = desk.last_connection();
    let server = server(&saved);
    assert_eq!((server.host.as_str(), server.port), ("localhost", 9200));
    assert_eq!((server.user.as_str(), &server.database), ("mina", &None));
    assert_eq!(saved.name, "localhost");
}

#[gpui_kit::test]
fn an_api_key_needs_no_user_name(cx: &mut TestAppContext) {
    let mut desk = Desk::new(cx);
    desk.paste_url("https://:a2V5@search.example.com:9243");
    desk.press("enter");
    let saved = desk.last_connection();
    let server = server(&saved);
    assert_eq!((server.user.as_str(), server.port), ("", 9243));
    assert_eq!(server.tls, Tls::Verified { ca_file: None });
    assert_eq!(saved.password, PasswordSource::Keychain);
    let password = desk.secrets.read(&saved.id).unwrap();
    assert_eq!(password.as_deref(), Some("a2V5"));
    let file = desk.folder.path().join("settings/connections.json");
    assert!(!std::fs::read_to_string(file).unwrap().contains("a2V5"));

    // A server without a sign-in needs no password.
    desk.paste_url("http://localhost:9200");
    desk.press("enter");
    let saved = desk.last_connection();
    assert_eq!(saved.kind(), DatabaseKind::Store(StoreKind::Search));
    assert_eq!(saved.password, PasswordSource::None);
}

#[gpui_kit::test]
fn a_path_of_a_url_has_an_explanation(cx: &mut TestAppContext) {
    let mut desk = Desk::new(cx);
    desk.paste_url("https://elastic:cat@example.com/search");
    assert_eq!(desk.label("test-result").as_deref(), Some(PATH_IGNORED));
    // The next change of a field removes the explanation, and the user can save.
    desk.select_value("encryption", 1);
    assert_eq!(desk.label("test-result"), None);
    desk.click("perform");
    let saved = desk.last_connection();
    let server = server(&saved);
    assert_eq!((server.host.as_str(), server.port), ("example.com", 443));
    assert_eq!(server.tls, Tls::Unverified);
}

#[gpui_kit::test]
fn a_saved_search_engine_can_change(cx: &mut TestAppContext) {
    let mut desk = Desk::new(cx);
    desk.paste_url("opensearch://admin:cat@search:9201");
    desk.press("enter");
    let saved = desk.last_connection();
    let id = saved.id.clone();
    desk.shell(|shell, window, cx| shell.edit_connection(&id, window, cx));
    assert!(desk.has("other-product"));
    // The fields keep the user, the port, and the password.
    desk.click(("color", 5_usize));
    desk.click("perform");
    let changed = desk.last_connection();
    assert_eq!((changed.id.clone(), changed.color), (saved.id.clone(), 5));
    assert_eq!(changed.profile, saved.profile);
    let password = desk.secrets.read(&saved.id).unwrap();
    assert_eq!(password.as_deref(), Some("cat"));

    // The copy has settings of its own, and no password in the Keychain.
    desk.shell(|shell, window, cx| shell.duplicate_connection(&id, window, cx));
    desk.click("perform");
    let copy = desk.last_connection();
    assert_ne!(copy.id, saved.id);
    assert_eq!(copy.profile, saved.profile);
    assert_eq!(desk.secrets.read(&copy.id).unwrap(), None);

    // Another kind takes the common fields.
    desk.shell(|shell, window, cx| shell.edit_connection(&id, window, cx));
    desk.select_value("kinds", 0);
    desk.click("perform");
    let other = desk.cx.update(|cx| {
        let connections = desk.shell.read(cx).connections().read(cx);
        connections.entry(&id).unwrap().saved.clone()
    });
    assert_eq!(other.engine(), Some(Engine::PostgreSql));
    let expected = Profile::new(Target::PostgreSql(server(&saved).clone()));
    assert_eq!(other.profile.target, expected.target);
}
