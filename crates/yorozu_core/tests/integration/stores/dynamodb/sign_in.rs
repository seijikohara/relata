//! The signature, the encryption, and the end of a server.

use yorozu_core::{Control, DataStore, DocumentChange, Error, Tls};

use super::{TestServer, all, contents, parse, read, table, try_open};
use crate::servers::PASSWORD;

const ALL_RIGHTS: &str = r#"["dynamodb:*"]"#;

/// Calls an operation for users, and returns the answer in XML.
fn manage(server: &TestServer, service: &str, version: &str, body: &str) -> String {
    let headers = "Content-Type: application/x-www-form-urlencoded";
    server.send(service, headers, "/", &format!("{body}&Version={version}"))
}

/// Returns the text of an element.
fn element<'a>(answer: &'a str, name: &str) -> &'a str {
    let (_, rest) = answer.split_once(&format!("<{name}>")).unwrap();
    rest.split_once("</").unwrap().0
}

/// Encodes a text for the body of a form.
fn encode(text: &str) -> String {
    text.bytes().map(|byte| format!("%{byte:02X}")).collect()
}

fn policy(actions: &str) -> String {
    let text = format!(
        r#"{{"Version": "2012-10-17", "Statement": [{{"Effect": "Allow", "Action": {actions},
        "Resource": "*"}}]}}"#
    );
    encode(&text)
}

/// Creates a user, and returns the identifier and the secret part of the access key.
fn create_user(server: &TestServer, name: &str, actions: &str) -> (String, String) {
    let call = |body: String| manage(server, "iam", "2010-05-08", &body);
    call(format!("Action=CreateUser&UserName={name}"));
    call(format!(
        "Action=PutUserPolicy&UserName={name}&PolicyName=rights&PolicyDocument={}",
        policy(actions)
    ));
    let answer = call(format!("Action=CreateAccessKey&UserName={name}"));
    let part = |name| element(&answer, name).replace("&amp;", "&");
    (part("AccessKeyId"), part("SecretAccessKey"))
}

/// Creates temporary credentials, and returns them as the output of a command for AWS.
fn create_session(server: &TestServer) -> String {
    let trust = encode(
        r#"{"Version": "2012-10-17", "Statement": [{"Effect": "Allow",
        "Principal": {"AWS": "*"}, "Action": "sts:AssumeRole"}]}"#,
    );
    let call = |body: String| manage(server, "iam", "2010-05-08", &body);
    let answer = call(format!(
        "Action=CreateRole&RoleName=reader&AssumeRolePolicyDocument={trust}"
    ));
    let role = encode(element(&answer, "Arn"));
    call(format!(
        "Action=PutRolePolicy&RoleName=reader&PolicyName=rights&PolicyDocument={}",
        policy(ALL_RIGHTS)
    ));
    let body = format!("Action=AssumeRole&RoleArn={role}&RoleSessionName=yorozu");
    let answer = manage(server, "sts", "2011-06-15", &body);
    let [id, secret, token] =
        ["AccessKeyId", "SecretAccessKey", "SessionToken"].map(|name| element(&answer, name));
    format!(
        r#"{{"Version": 1, "AccessKeyId": "{id}", "SecretAccessKey": "{secret}",
        "SessionToken": "{token}", "Expiration": "2999-01-01T00:00:00+00:00"}}"#
    )
}

fn sign_in(server: &TestServer, user: &str, password: &str) -> Result<DataStore, Error> {
    let profile = server.profile(|server| server.user = user.to_owned());
    try_open(profile, password)
}

#[test]
#[ignore = "needs a server, see docs/development.md"]
fn the_server_checks_the_signature() {
    let server = TestServer::start(false);
    let place = server.create("signed");
    server.put("signed", r#"{"id": {"S": "1"}}"#);
    let (id, secret) = create_user(&server, "full", ALL_RIGHTS);
    let (limited_id, limited_secret) = create_user(&server, "limited", r#"["dynamodb:Scan"]"#);
    let session = create_session(&server);
    // The server checks each request from now on.
    let headers = "Content-Type: text/plain";
    server.send("dynamodb", headers, "/moto-api/reset-auth", "0");

    let store = sign_in(&server, &id, &secret).unwrap();
    let change = DocumentChange::Insert(parse(r#"{"id": "受注", "text": "a b+c/d~"}"#));
    let permit = store.permit().unwrap();
    let documents = store.documents().unwrap();
    let report = documents.apply(&place, &[change], permit, &Control::default());
    assert_eq!(report.unwrap().applied, 1);
    assert_eq!(contents(&store, &place).len(), 2);

    for (user, password) in [
        (id.as_str(), "wrong-password"),
        ("AKIAUNKNOWN", secret.as_str()),
        (&id, ""),
        ("", &secret),
    ] {
        match sign_in(&server, user, password) {
            Err(Error::Authentication(reason)) => {
                assert!(!reason.contains("wrong-password"), "{reason}");
                assert!(!reason.contains(&secret), "{reason}");
            }
            other => panic!("{other:?} is no rejection"),
        }
    }

    let store = sign_in(&server, "", &session).unwrap();
    assert_eq!(read(&store, &place, &all()).len(), 2);
    let wrong = session.replace("SessionToken\": \"", "SessionToken\": \"x");
    let error = sign_in(&server, "", &wrong).unwrap_err();
    assert!(matches!(error, Error::Authentication(_)), "{error:?}");

    // The user can only read the items.
    let store = sign_in(&server, &limited_id, &limited_secret).unwrap();
    assert_eq!(read(&store, &place, &all()).len(), 2);
    for error in [
        store.places(None, &Control::default()).unwrap_err(),
        store.structure(&place, &Control::default()).unwrap_err(),
    ] {
        let Error::Server(error) = error else {
            panic!("{error:?} is no message of the server");
        };
        assert!(error.to_string().contains("not authorized"), "{error}");
    }
}

#[test]
#[ignore = "needs a server, see docs/development.md"]
fn each_encryption_works() {
    let server = TestServer::start(true);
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
        ("127.0.0.1", Tls::Unverified),
    ] {
        let store = open(host, tls).unwrap();
        assert!(store.places(None, &Control::default()).unwrap().is_empty());
    }
    // The certificate has the name `localhost`, and the system does not know the authority.
    for (host, tls) in [
        ("127.0.0.1", verified(Some("ca.pem"))),
        ("localhost", verified(None)),
    ] {
        let error = open(host, tls).unwrap_err();
        assert!(matches!(error, Error::Tls(_)), "{error:?}");
    }
    assert!(open("localhost", Tls::Off).is_err());
}

#[test]
#[ignore = "needs a server, see docs/development.md"]
fn a_store_continues_after_the_restart_of_the_server() {
    let mut server = TestServer::start(false);
    server.create("kept");
    let store = server.open();
    let count = || {
        let documents = store.documents().unwrap();
        documents.count(&table("kept"), "", &Control::default())
    };
    assert_eq!(count(), Ok(0));
    server.stop();
    let error = count().unwrap_err();
    assert!(
        matches!(error, Error::Connect { .. } | Error::ConnectionLost(_)),
        "{error:?}"
    );
    server.run();
    server.create("kept");
    server.put("kept", r#"{"id": {"S": "1"}}"#);
    assert_eq!(count(), Ok(1));
}
