//! The sign-in, the encryption, and the SSH tunnel.

use std::{
    fs,
    process::Command,
    time::{Duration, Instant},
};

use mongodb::bson::doc;
use yorozu_core::{Control, Data, DataStore, DocumentChange, Error, Password, Profile, Tls};

use super::server::{Mongo, Settings, collection, single, try_open};
use crate::{
    servers::{PASSWORD, USER, free_port, wait_until},
    tunnel::SshServer,
};

fn with_users() -> Mongo {
    Mongo::start(Settings {
        has_users: true,
        ..Settings::default()
    })
}

#[test]
#[ignore = "needs a server, see docs/development.md"]
fn of_mongo_needs_the_right_password() {
    let server = with_users();
    let store = server.open();
    let info = store.info();
    assert_eq!(info.product, "MongoDB");
    assert!(info.version.contains('.'), "{info:?}");
    store.close();
    let result = store.places(None, &Control::default());
    assert_eq!(result.unwrap_err(), Error::Closed);

    let open = |profile: Profile, password: Password| {
        let error = DataStore::open(profile, password, &Control::default()).unwrap_err();
        assert!(!format!("{error} {error:?}").contains(PASSWORD));
        error
    };
    let wrong = open(server.profile(), Password::text("wrong"));
    assert!(matches!(wrong, Error::Authentication(_)), "{wrong:?}");
    let empty = open(server.profile(), Password::none());
    assert!(matches!(empty, Error::Authentication(_)), "{empty:?}");
    let nobody = server.with(|cluster| cluster.server.user.clear());
    let nobody = open(nobody, Password::none());
    assert!(matches!(nobody, Error::Authentication(_)), "{nobody:?}");
    // The user belongs to the database `admin`.
    let options = |text: &str| server.with(|cluster| cluster.options = text.to_owned());
    let other = open(options("authSource=shop"), Password::text(PASSWORD));
    assert!(matches!(other, Error::Authentication(_)), "{other:?}");
    assert!(try_open(options("authSource=admin")).is_ok());
    let secret = open(options("password=secret"), Password::none());
    assert!(matches!(secret, Error::NotPossible(_)), "{secret:?}");
}

#[test]
#[ignore = "needs a server, see docs/development.md"]
fn of_mongo_checks_the_certificate() {
    let server = Mongo::start(Settings {
        has_users: true,
        has_tls: true,
        ..Settings::default()
    });
    let open = |tls: Tls, host: &str| {
        let profile = server.with(|cluster| {
            cluster.server.tls = tls;
            cluster.server.host = host.to_owned();
        });
        try_open(profile).map(drop)
    };
    let ca_file = Some(server.files.path("ca.pem"));
    let verified = Tls::Verified { ca_file };
    assert_eq!(open(Tls::Unverified, "localhost"), Ok(()));
    assert_eq!(open(Tls::Unverified, "127.0.0.1"), Ok(()));
    assert_eq!(open(verified.clone(), "localhost"), Ok(()));
    // The certificate contains only the name `localhost`.
    let wrong_name = open(verified, "127.0.0.1").unwrap_err();
    assert!(matches!(wrong_name, Error::Tls(_)), "{wrong_name:?}");
    let unknown = open(Tls::Verified { ca_file: None }, "localhost").unwrap_err();
    assert!(matches!(unknown, Error::Tls(_)), "{unknown:?}");
    let plain = open(Tls::Off, "localhost").unwrap_err();
    assert!(matches!(plain, Error::Connect { .. }), "{plain:?}");
    // A server without encryption cannot answer an encrypted request.
    let server = single();
    let profile = server.with(|cluster| cluster.server.tls = Tls::Unverified);
    let error = try_open(profile).unwrap_err();
    assert!(
        matches!(error, Error::Tls(_) | Error::Connect { .. }),
        "{error:?}"
    );
}

#[test]
#[ignore = "needs a server, see docs/development.md"]
fn of_mongo_explains_a_missing_server() {
    let server = single();
    let port = free_port();
    let start = Instant::now();
    let error = try_open(server.with(|cluster| cluster.server.port = port)).unwrap_err();
    let Error::Connect { address, reason } = &error else {
        panic!("{error:?}");
    };
    assert_eq!(*address, format!("localhost:{port}"));
    assert!(reason.contains("Connection refused"), "{reason}");
    // The driver alone would wait until the time limit ends.
    assert!(start.elapsed() < Duration::from_secs(5));
    // The server is not a member of a group.
    let mut profile = server.with(|cluster| cluster.options = "replicaSet=other".to_owned());
    profile.connect_timeout = Duration::from_secs(2);
    let error = try_open(profile).unwrap_err();
    assert!(matches!(error, Error::Connect { .. }), "{error:?}");
    assert!(error.to_string().contains("primary"), "{error}");

    let control = Control::default();
    control.cancel();
    let error = DataStore::open(server.profile(), Password::none(), &control).unwrap_err();
    assert_eq!(error, Error::Canceled);
}

#[test]
#[ignore = "needs a server, see docs/development.md"]
fn of_mongo_uses_a_tunnel() {
    let (server, ssh) = (
        Mongo::start(Settings {
            has_users: true,
            has_tls: true,
            ..Settings::default()
        }),
        SshServer::start(),
    );
    let ca_file = Some(server.files.path("ca.pem"));
    let profile = server.with(|cluster| {
        cluster.server.tunnel = Some(ssh.tunnel("client"));
        // The certificate contains the name of the database server.
        cluster.server.tls = Tls::Verified { ca_file };
    });
    let store = try_open(profile).unwrap();
    // The tunnel consists of `ssh` and two shells.
    assert_eq!(ssh.tunnels().len(), 3);
    assert!(store.places(None, &Control::default()).is_ok());
    for process in ssh.tunnels() {
        let _ = Command::new("/bin/kill").arg(process.to_string()).status();
    }
    wait_until(|| ssh.tunnels().is_empty());
    assert!(store.places(None, &Control::default()).is_ok());
    assert_eq!(ssh.tunnels().len(), 3);
    store.close();
    assert_eq!(ssh.tunnels(), [0_u32; 0]);

    let port = free_port();
    let unreachable = server.with(|cluster| {
        cluster.server.tunnel = Some(ssh.tunnel("client"));
        cluster.server.port = port;
    });
    let error = try_open(unreachable).unwrap_err();
    assert!(matches!(error, Error::Connect { .. }), "{error:?}");
}

#[test]
#[ignore = "needs a server, see docs/development.md"]
fn of_mongo_runs_the_password_command_again() {
    let server = with_users();
    let file = server.files.path("token");
    fs::write(&file, PASSWORD).unwrap();
    let password = Password::command(format!("cat '{}'", file.display()));
    let store = DataStore::open(server.profile(), password, &Control::default()).unwrap();
    assert!(store.places(None, &Control::default()).is_ok());
    // The server rejects the old token for each new network connection.
    server.admin(doc! { "updateUser": USER, "pwd": "token-2" });
    fs::write(&file, "token-2").unwrap();
    server.stop();
    server.launch();
    assert!(store.places(None, &Control::default()).is_ok());
}

#[test]
#[ignore = "needs a server, see docs/development.md"]
fn of_mongo_sends_a_change_once_after_a_new_password() {
    let server = with_users();
    let file = server.files.path("token");
    fs::write(&file, PASSWORD).unwrap();
    let password = Password::command(format!("cat '{}'", file.display()));
    let store = DataStore::open(server.profile(), password, &Control::default()).unwrap();
    let place = collection("shop", "orders");
    let insert = || {
        let (documents, permit) = (store.documents().unwrap(), store.permit().unwrap());
        // The server would accept a repeated document, because each one has a new identifier.
        let content = Data::parse("{ a: 1 }").unwrap();
        let content = documents.settle(content, true).unwrap();
        let changes = [DocumentChange::Insert(content)];
        let report = documents.apply(&place, &changes, permit, &Control::default());
        report.map(|report| (report.applied, report.failure))
    };
    assert_eq!(insert(), Ok((1, None)));
    server.admin(doc! { "updateUser": USER, "pwd": "token-2" });
    fs::write(&file, "token-2").unwrap();
    server.stop();
    server.launch();
    // The server rejects the old password before it receives the change.
    assert_eq!(insert(), Ok((1, None)));
    let answer = server.run_with("token-2", "shop", doc! { "count": "orders" });
    assert_eq!(answer.get_i32("n").unwrap(), 2);
}
