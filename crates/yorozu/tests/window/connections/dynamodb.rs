//! The settings of a connection to DynamoDB.

use yorozu_core::{DatabaseKind, Server, StoreKind, Target};

use super::*;

const REGION_MISSING: &str = "Enter the region, such as ap-northeast-1.";
/// The positions in the choice of the databases.
const POSTGRE_SQL: usize = 0;
const REDIS: usize = 5;
const DYNAMO_DB: usize = 8;
/// The positions in the choice of the encryption.
const ENCRYPT_ONLY: usize = 1;
const OFF: usize = 2;
/// The positions in the choice of the source.
const COMMAND: usize = 2;
const NO_PASSWORD: usize = 3;
/// The field that only the check of the certificate shows.
const CA_FILE: &str = "File with the certificates";

/// Returns the server of a connection to DynamoDB.
fn server(saved: &SavedConnection) -> &Server {
    match &saved.profile.target {
        Target::DynamoDb(server) => server,
        other => panic!("{other:?} is not DynamoDB"),
    }
}

impl Desk<'_> {
    /// Returns the names of the places for the secret key or the password.
    fn sources(&mut self) -> Vec<String> {
        self.act(|window, _| {
            let sources = (0_usize..4).filter_map(|index| window.within("source").try_find(index));
            sources
                .map(|source| source.label().unwrap().to_string())
                .collect()
        })
    }

    fn add_dynamodb(&mut self) {
        self.press("cmd-n");
        self.select_value("kinds", DYNAMO_DB);
    }
}

#[gpui_kit::test]
fn the_fields_have_the_words_of_aws(cx: &mut TestAppContext) {
    let mut desk = Desk::new(cx);
    desk.add_dynamodb();
    for (name, example) in [
        ("Host", "dynamodb.<region>.amazonaws.com"),
        ("Access key ID", "Leave empty for the key of a command"),
        ("Region", "ap-northeast-1"),
        ("Secret access key", "Secret access key"),
    ] {
        assert_eq!(desk.example(name).as_deref(), Some(example), "{name}");
    }
    assert!(desk.has_choice("Secret access key"));
    assert_eq!(desk.label("other-product"), None);
    for name in ["User", "Database name", "Password"] {
        assert_eq!(desk.example(name), None, "{name}");
    }

    // Every request needs a key.
    let sources = ["Keep in the Keychain", "Ask each time", "Run a command"];
    assert_eq!(desk.sources(), sources);

    desk.select_value("source", COMMAND);
    let example = desk.example("Command").unwrap();
    assert_eq!(example, "aws configure export-credentials --profile <name>");
    let explanation = desk.label("command-explanation").unwrap();
    assert!(explanation.contains(&example), "{explanation}");

    assert!(!explanation.contains("password"), "{explanation}");

    desk.select_value("kinds", POSTGRE_SQL);
    assert_eq!(desk.sources()[3], "No password");
    for (name, example) in [
        ("Host", "127.0.0.1"),
        ("User", "User"),
        ("Database name", "The server selects one"),
        ("Command", "aws rds generate-db-auth-token --hostname …"),
    ] {
        assert_eq!(desk.example(name).as_deref(), Some(example), "{name}");
    }
    let explanation = desk.label("command-explanation").unwrap();
    assert!(explanation.contains("is the password"), "{explanation}");
}

#[gpui_kit::test]
fn the_app_checks_the_certificate_of_dynamodb(cx: &mut TestAppContext) {
    let mut desk = Desk::new(cx);
    desk.press("cmd-n");
    desk.select_value("encryption", ENCRYPT_ONLY);
    desk.select_value("kinds", DYNAMO_DB);
    assert!(desk.example(CA_FILE).is_some());
    // The other kind gets the earlier choice back.
    desk.select_value("kinds", REDIS);
    assert_eq!(desk.example(CA_FILE), None);
    assert!(desk.has("encryption-explanation"));

    // A choice for DynamoDB stays.
    desk.select_value("kinds", DYNAMO_DB);
    desk.select_value("encryption", OFF);
    assert_eq!(
        desk.label("encryption-explanation").as_deref(),
        Some("The network can read the data.")
    );
    desk.select_value("kinds", REDIS);
    assert_eq!(
        desk.label("encryption-explanation").as_deref(),
        Some("The network can read the password and the data.")
    );
}

#[gpui_kit::test]
fn the_region_or_its_host_is_necessary(cx: &mut TestAppContext) {
    let mut desk = Desk::new(cx);
    desk.add_dynamodb();
    assert_eq!(desk.label("test-result").as_deref(), Some(REGION_MISSING));
    desk.click("perform");
    assert!(desk.has_dialog());
    desk.fill_field("Host", "localhost");
    assert_eq!(desk.label("test-result").as_deref(), Some(REGION_MISSING));
    desk.fill_field("Host", "dynamodb.us-west-2.amazonaws.com");
    assert_eq!(desk.label("test-result"), None);
    desk.fill_field("Host", "");
    desk.fill_field("Region", "eu-west-1");
    assert_eq!(desk.label("test-result"), None);
    desk.click("perform");
    assert!(!desk.has_dialog());

    let saved = desk.last_connection();
    assert_eq!(saved.name, "DynamoDB in eu-west-1");
    // Every request needs a key, so an empty field does not stand for “No password”.
    assert_eq!(saved.password, PasswordSource::Keychain);
    let server = server(&saved);
    assert_eq!(server.host, "dynamodb.eu-west-1.amazonaws.com");
    assert_eq!(server.port, 443);
    assert_eq!(server.database.as_deref(), Some("eu-west-1"));
    assert_eq!(server.tls, Tls::Verified { ca_file: None });
}

#[gpui_kit::test]
fn a_host_with_a_region_needs_no_other_field(cx: &mut TestAppContext) {
    let mut desk = Desk::new(cx);
    desk.add_dynamodb();
    let host = "dynamodb-fips.us-east-1.amazonaws.com";
    desk.fill_field("Host", host);
    desk.click("perform");
    let saved = desk.last_connection();
    assert_eq!(saved.name, "DynamoDB in us-east-1");
    assert_eq!(server(&saved).host, host);
    assert_eq!(server(&saved).database, None);
}

#[gpui_kit::test]
fn a_url_fills_the_region_and_the_key(cx: &mut TestAppContext) {
    let mut desk = Desk::new(cx);
    // The app selected “No password” for the first URL.
    desk.paste_url("redis://localhost");
    desk.paste_next_url("https://dynamodb.cn-north-1.amazonaws.com.cn/");
    assert_eq!(desk.field_text("Region"), "cn-north-1");
    desk.fill_field("Access key ID", "AKIA1");
    desk.fill_field("Secret access key", "s3cret");
    desk.click("perform");
    let saved = desk.last_connection();
    assert_eq!(saved.name, "DynamoDB in cn-north-1");
    assert_eq!(server(&saved).user, "AKIA1");
    assert_eq!(server(&saved).host, "dynamodb.cn-north-1.amazonaws.com.cn");
    assert_eq!(saved.password, PasswordSource::Keychain);
    let password = desk.secrets.read(&saved.id).unwrap();
    assert_eq!(password.as_deref(), Some("s3cret"));
    let file = desk.folder.path().join("settings/connections.json");
    assert!(!std::fs::read_to_string(file).unwrap().contains("s3cret"));
}

#[gpui_kit::test]
fn the_region_of_a_url_can_change(cx: &mut TestAppContext) {
    let mut desk = Desk::new(cx);
    // The URL has no separate region. The name of its host contains the region.
    desk.paste_url("https://dynamodb.us-east-1.amazonaws.com");
    assert_eq!(desk.field_text("Region"), "us-east-1");
    assert_eq!(desk.field_text("Host"), "");
    desk.fill_field("Region", "eu-west-1");
    desk.click("perform");
    let saved = desk.last_connection();
    assert_eq!(saved.name, "DynamoDB in eu-west-1");
    assert_eq!(server(&saved).host, "dynamodb.eu-west-1.amazonaws.com");
    assert_eq!(server(&saved).database.as_deref(), Some("eu-west-1"));

    // The region alone does not select the host with FIPS.
    let host = "dynamodb-fips.us-east-1.amazonaws.com";
    desk.paste_url(&format!("https://{host}"));
    assert_eq!(desk.field_text("Region"), "us-east-1");
    assert_eq!(desk.field_text("Host"), host);
    desk.click("perform");
    assert_eq!(server(&desk.last_connection()).host, host);
}

#[gpui_kit::test]
fn the_kind_ends_the_automatic_choice_of_no_password(cx: &mut TestAppContext) {
    let mut desk = Desk::new(cx);
    desk.paste_url("redis://localhost");
    desk.select_value("kinds", DYNAMO_DB);
    desk.fill_field("Host", "");
    desk.fill_field("Region", "eu-west-1");
    desk.click("perform");
    assert_eq!(desk.last_connection().password, PasswordSource::Keychain);
}

#[gpui_kit::test]
fn the_kind_ends_the_choice_of_no_password(cx: &mut TestAppContext) {
    let mut desk = Desk::new(cx);
    desk.press("cmd-n");
    desk.select_value("kinds", REDIS);
    // The font of the tests is wide, so the dialog cuts the end of the name.
    let start = point(px(8.), px(8.));
    desk.act(|window, cx| window.within("source").click_at(NO_PASSWORD, start, cx));
    desk.select_value("kinds", DYNAMO_DB);
    desk.fill_field("Region", "eu-west-1");
    desk.click("perform");
    assert_eq!(desk.last_connection().password, PasswordSource::Keychain);
}

#[gpui_kit::test]
fn a_command_needs_no_key(cx: &mut TestAppContext) {
    let mut desk = Desk::new(cx);
    desk.add_dynamodb();
    desk.fill_field("Region", "ap-northeast-1");
    desk.select_value("source", COMMAND);
    desk.fill_field("Command", "print-key");
    desk.click("perform");
    let saved = desk.last_connection();
    let command = PasswordSource::Command("print-key".to_owned());
    assert_eq!(
        (server(&saved).user.as_str(), &saved.password),
        ("", &command)
    );
}

#[gpui_kit::test]
fn the_settings_of_dynamodb_never_warn_about_the_password(cx: &mut TestAppContext) {
    let mut desk = Desk::new(cx);
    desk.paste_url("http://AKIA1:s3cret@dynamodb.us-east-1.amazonaws.com");
    assert!(desk.has("encryption-explanation"));
    assert!(!desk.has("password-warning"));
}

#[gpui_kit::test]
fn a_saved_region_can_change(cx: &mut TestAppContext) {
    let mut desk = Desk::new(cx);
    desk.add_dynamodb();
    desk.fill_field("Access key ID", "AKIA1");
    desk.fill_field("Region", "eu-west-1");
    desk.fill_field("Secret access key", "s3cret");
    desk.click("perform");
    let saved = desk.last_connection();
    let id = saved.id.clone();

    // The fields contain the earlier values.
    desk.shell(|shell, window, cx| shell.edit_connection(&id, window, cx));
    assert_eq!(desk.field_text("Host"), "");
    assert_eq!(desk.field_text("Access key ID"), "AKIA1");
    assert_eq!(desk.field_text("Region"), "eu-west-1");
    assert_eq!(
        desk.example("Secret access key").as_deref(),
        Some("Leave empty to keep the secret key")
    );
    desk.click("perform");
    assert_eq!(desk.last_connection(), saved);

    // The copy has another region and no key.
    desk.shell(|shell, window, cx| shell.duplicate_connection(&id, window, cx));
    assert_eq!(
        desk.example("Secret access key").as_deref(),
        Some("The copy does not contain the secret key")
    );
    desk.fill_field("Region", "us-west-2");
    desk.click("perform");
    let copy = desk.last_connection();
    assert_ne!(copy.id, saved.id);
    assert_eq!(copy.kind(), DatabaseKind::Store(StoreKind::DynamoDb));
    assert_eq!(server(&copy).host, "dynamodb.us-west-2.amazonaws.com");
    assert_eq!(desk.secrets.read(&copy.id).unwrap(), None);
    let password = desk.secrets.read(&saved.id).unwrap();
    assert_eq!(password.as_deref(), Some("s3cret"));
}
