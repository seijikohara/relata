//! The sign-in, the encryption, and the end of a server.

use yorozu_core::{Control, DataStore, Error, Tls};

use super::{LIMITED_INDEX, LIMITED_USER, TestServer, all, index, try_open};
use crate::servers::PASSWORD;

fn count(store: &DataStore, name: &str) -> Result<u64, Error> {
    let documents = store.documents().unwrap();
    documents.count(&index(name), "", &Control::default())
}

#[test]
#[ignore = "needs a server, see docs/development.md"]
fn only_the_right_password_opens_the_store() {
    let server = TestServer::secured();
    let store = server.open();
    assert_eq!(store.info().product, "OpenSearch");
    let user = |name: &str| server.profile(|server| server.user = name.to_owned());
    for (user, password) in [
        (user("yorozu"), "wrong-password"),
        (user("yorozu"), ""),
        (user("nobody"), PASSWORD),
        (user(""), ""),
        // The server reads the password as an API key.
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
fn a_user_with_few_rights_can_read() {
    let server = TestServer::secured();
    let administrator = server.open();
    let path = server.files.text("ca.pem");
    for (method, path_of_request, body) in [
        ("PUT", format!("/{LIMITED_INDEX}"), "{}"),
        (
            "PUT",
            format!("/{LIMITED_INDEX}/_doc/1?refresh=true"),
            r#"{"n": 1}"#,
        ),
        (
            "PUT",
            format!("/{LIMITED_INDEX}/_doc/2?refresh=true"),
            r#"{"n": 2}"#,
        ),
    ] {
        let output = std::process::Command::new("curl")
            .args(["--silent", "--show-error", "--fail", "--cacert", &path])
            .args(["--user", &format!("yorozu:{PASSWORD}"), "--request", method])
            .args(["--header", "Content-Type: application/json", "--data", body])
            .arg(format!(
                "https://localhost:{}{path_of_request}",
                server.port
            ))
            .output()
            .unwrap();
        assert!(output.status.success(), "{output:?}");
    }
    assert_eq!(count(&administrator, LIMITED_INDEX), Ok(2));

    let profile = server.profile(|server| server.user = LIMITED_USER.to_owned());
    let store = try_open(profile, PASSWORD).unwrap();
    assert_eq!(store.info().product, "OpenSearch");
    assert_eq!(store.info().version, "(unknown version)");
    assert_eq!(count(&store, LIMITED_INDEX), Ok(2));
    let query = yorozu_core::DocumentQuery {
        page_size: 1,
        ..all()
    };
    let documents = store.documents().unwrap();
    let control = Control::default();
    // The user cannot create a point in time.
    let page = documents
        .page(&index(LIMITED_INDEX), &query, None, &control)
        .unwrap();
    let next = page.next.unwrap();
    assert!(next.0.contains("from"), "{next:?}");
    let last = documents.page(&index(LIMITED_INDEX), &query, Some(&next), &control);
    let last = last.unwrap();
    assert_ne!(page.documents, last.documents);
    assert_eq!(last.next, None);
    let error = count(&store, "other").unwrap_err();
    assert!(matches!(error, Error::Server(_)), "{error:?}");
}

#[test]
#[ignore = "needs a server, see docs/development.md"]
fn each_encryption_works() {
    let server = TestServer::secured();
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
    ] {
        open(host, tls).unwrap();
    }
    // The certificate has the name `localhost`, and the system does not know the authority.
    for (host, tls) in [
        ("127.0.0.1", verified(Some("ca.pem"))),
        ("localhost", verified(None)),
    ] {
        let error = open(host, tls).unwrap_err();
        assert!(matches!(error, Error::Tls(_)), "{error:?}");
    }
    let error = open("localhost", Tls::Off).unwrap_err();
    assert!(matches!(error, Error::Connect { .. }), "{error:?}");
}

#[test]
#[ignore = "needs a server, see docs/development.md"]
fn a_wrong_port_has_an_explanation() {
    let server = TestServer::shared();
    let profile = server.profile(|settings| settings.port = server.transport_port);
    let error = try_open(profile, "").unwrap_err();
    assert!(error.to_string().contains("ort"), "{error}");
    // The server does not encrypt its answers.
    let profile = server.profile(|settings| settings.tls = Tls::Unverified);
    let error = try_open(profile, "").unwrap_err();
    assert!(
        matches!(error, Error::Tls(_) | Error::Connect { .. }),
        "{error:?}"
    );
}

#[test]
#[ignore = "needs a server, see docs/development.md"]
fn a_store_continues_after_the_restart_of_the_server() {
    let mut server = TestServer::start(false);
    let store = server.open();
    server.send("PUT", "/kept", "{}");
    server.fill("kept", [("1".to_owned(), "{}".to_owned())]);
    assert_eq!(count(&store, "kept"), Ok(1));
    server.stop();
    let error = count(&store, "kept").unwrap_err();
    assert!(
        matches!(error, Error::Connect { .. } | Error::ConnectionLost(_)),
        "{error:?}"
    );
    server.run();
    // The server restores its indexes after it starts to answer.
    server.send(
        "GET",
        "/_cluster/health/kept?wait_for_status=yellow&timeout=60s",
        "",
    );
    assert_eq!(count(&store, "kept"), Ok(1));
}
