//! Redis and Valkey.

mod changes;
mod console;
mod keys;
mod sign_in;
mod transactions;

use std::{
    fs,
    process::{Child, ChildStdin},
    thread,
    time::{Duration, Instant},
};

use yorozu_core::{
    ChangeReport, Control, Data, DataStore, Error, KeyChange, KeyContent, KeyItems, KeyName,
    Password, Place, PlaceKind, Profile, Reply, Server, Target, Tls,
};

use crate::servers::{Files, PASSWORD, USER, free_port, program, supervise};

/// The time that a server can take to start.
const START_LIMIT: Duration = Duration::from_secs(20);

/// Creates the tests for both products.
macro_rules! for_both {
    ($($name:ident),+ $(,)?) => {
        mod on_redis {
            $(#[test]
            #[ignore = "needs a server, see docs/development.md"]
            fn $name() {
                super::$name($crate::stores::redis::Product::Redis);
            })+
        }

        mod on_valkey {
            $(#[test]
            #[ignore = "needs a server, see docs/development.md"]
            fn $name() {
                super::$name($crate::stores::redis::Product::Valkey);
            })+
        }
    };
}
use for_both;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Product {
    Redis,
    Valkey,
}

/// A running server. The user [`USER`] has the password [`PASSWORD`], and the default user
/// has none.
struct TestServer {
    port: u16,
    tls_port: u16,
    files: Files,
    input: Option<ChildStdin>,
    process: Child,
}

impl Drop for TestServer {
    fn drop(&mut self) {
        self.stop();
    }
}

impl TestServer {
    fn start(product: Product, arguments: &[&str]) -> Self {
        Self::start_at(product, free_port(), arguments)
    }

    fn start_at(product: Product, port: u16, arguments: &[&str]) -> Self {
        let program = program(match product {
            Product::Redis => "YOROZU_TEST_REDIS",
            Product::Valkey => "YOROZU_TEST_VALKEY",
        });
        let files = Files::new();
        let (tls_port, log) = (free_port(), files.path("log"));
        let folder = files.path("server.pem");
        let folder = folder.parent().unwrap().to_str().unwrap();
        let (port_text, tls_text) = (port.to_string(), tls_port.to_string());
        let (ca, certificate, key) = (
            files.text("ca.pem"),
            files.text("server.pem"),
            files.text("server.key"),
        );
        let mut all = vec![
            "--save",
            "",
            "--appendonly",
            "no",
            "--bind",
            "127.0.0.1",
            "--dir",
            folder,
            "--port",
            &port_text,
            "--tls-port",
            &tls_text,
            "--tls-cert-file",
            &certificate,
            "--tls-key-file",
            &key,
            "--tls-ca-cert-file",
            &ca,
            "--tls-auth-clients",
            "no",
        ];
        all.extend(arguments);
        let mut process = supervise(&program, &all, "KILL", &log);
        let server = Self {
            port,
            tls_port,
            files,
            input: process.stdin.take(),
            process,
        };
        let start = Instant::now();
        while let Err(error) = try_open(server.profile(|_| {}), Password::none()) {
            if start.elapsed() > START_LIMIT {
                panic!("{error}\n{}", fs::read_to_string(&log).unwrap_or_default());
            }
            thread::sleep(Duration::from_millis(20));
        }
        let password = PASSWORD.replace('\\', "\\\\").replace('"', "\\\"");
        let user = format!("ACL SETUSER {USER} on \">{password}\" ~* &* +@all");
        run(&server.open(), &user);
        server
    }

    /// Ends the server at once.
    fn stop(&mut self) {
        self.input = None;
        let _ = self.process.wait();
    }

    /// Returns the settings of the default user without encryption, with a change.
    fn profile(&self, change: impl FnOnce(&mut Server)) -> Profile {
        let mut server = Server {
            host: "localhost".to_owned(),
            port: self.port,
            user: String::new(),
            database: None,
            tls: Tls::Off,
            tunnel: None,
        };
        change(&mut server);
        Profile::new(Target::Redis(server))
    }

    /// Connects as the default user.
    fn open(&self) -> DataStore {
        try_open(self.profile(|_| {}), Password::none()).unwrap()
    }
}

fn try_open(profile: Profile, password: Password) -> Result<DataStore, Error> {
    DataStore::open(profile, password, &Control::default())
}

fn place(number: u32) -> Place {
    Place::new(PlaceKind::KeySpace, [number.to_string()])
}

/// Runs the only command of a text in the first database, and allows changes.
fn try_run(store: &DataStore, text: &str) -> Result<Vec<Reply>, Error> {
    let commands = store.console().plan(text, 0..text.len());
    assert_eq!(commands.len(), 1, "{text}");
    let mut replies = Vec::new();
    store.console().run(
        &commands[0],
        None,
        1000,
        store.permit().ok(),
        &Control::default(),
        &mut |reply| replies.push(reply),
    )?;
    Ok(replies)
}

fn run(store: &DataStore, text: &str) -> Vec<Reply> {
    try_run(store, text).unwrap_or_else(|error| panic!("{error}\n{text}"))
}

/// Returns the value of a command with one value.
fn value(store: &DataStore, text: &str) -> Data {
    match run(store, text).as_slice() {
        [Reply::Value(value)] => value.clone(),
        other => panic!("{other:?} is not one value\n{text}"),
    }
}

/// Reads the first part of a key.
fn content(store: &DataStore, name: &KeyName) -> Option<KeyContent> {
    let keys = store.keys().unwrap();
    keys.read(&place(0), name, None, &Control::default())
        .unwrap()
}

fn elements(store: &DataStore, name: &str) -> KeyItems {
    content(store, &KeyName::new(name)).unwrap().items
}

fn try_apply(store: &DataStore, changes: &[KeyChange]) -> Result<ChangeReport<KeyChange>, Error> {
    let permit = store.permit().unwrap();
    let keys = store.keys().unwrap();
    keys.apply(&place(0), changes, permit, &Control::default())
}

/// Performs all changes, and returns the changes that restore the previous state.
fn apply(store: &DataStore, changes: &[KeyChange]) -> Vec<KeyChange> {
    let report = try_apply(store, changes).unwrap_or_else(|error| panic!("{error}\n{changes:?}"));
    assert_eq!((report.applied, report.failure), (changes.len(), None));
    report.undo
}
