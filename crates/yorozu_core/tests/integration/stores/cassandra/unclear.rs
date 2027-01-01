//! The changes without a clear result.

use std::{
    slice,
    sync::{
        Arc, Mutex,
        atomic::{AtomicU8, Ordering},
    },
    thread,
    time::{Duration, Instant},
};

use yorozu_core::{ChangeReport, Control, DataStore, Document, DocumentChange, Error, Place};

use super::{
    Reaction, TestServer, WRITE_TIMEOUT, apply, console::shell, data, documents, intercept,
    replace, table, texts, try_open,
};
use crate::servers::PASSWORD;

const COLUMNS: &str = "shop text, id int, city text static, total int, PRIMARY KEY (shop, id)";
const ROW: &str = r#"{"shop": "a", "id": 1, "city": "b", "total": 5}"#;
/// The codes for a partial `TRUNCATE` and for an unexpected failure of the server.
const TRUNCATE_ERROR: i32 = 0x1003;
const SERVER_ERROR: i32 = 0x0000;
/// The time until the user stops an operation.
const PATIENCE: Duration = Duration::from_secs(1);
/// The time that the relay holds a request back.
const SLOW: Duration = Duration::from_secs(5);

/// A store behind a relay that reacts to chosen requests.
struct Stage {
    store: DataStore,
    place: Place,
    /// A part of the next request, and what happens to it. Each reaction happens one time.
    plan: Arc<Mutex<Vec<(&'static str, Reaction)>>>,
    requests: Arc<Mutex<Vec<Vec<u8>>>>,
}

impl Stage {
    /// Creates a keyspace with the row [`ROW`].
    fn new(server: &TestServer, keyspace: &str) -> Self {
        let cql = server.prepare(keyspace, COLUMNS);
        cql.run(&format!(
            "INSERT INTO {keyspace}.t (shop, id, city, total) VALUES ('a', 1, 'b', 5)"
        ));
        let plan = Arc::new(Mutex::new(Vec::<(&str, Reaction)>::new()));
        let requests = Arc::new(Mutex::new(Vec::new()));
        let port = intercept(server.port, {
            let (plan, requests) = (plan.clone(), requests.clone());
            move |request| {
                requests.lock().unwrap().push(request.to_vec());
                let text = String::from_utf8_lossy(request);
                let mut plan = plan.lock().unwrap();
                let position = plan.iter().position(|(part, _)| text.contains(part));
                position.map_or(Reaction::Pass(Duration::ZERO), |index| plan.remove(index).1)
            }
        });
        let profile = server.profile(|settings| settings.port = port);
        Self {
            store: try_open(profile, PASSWORD).unwrap(),
            place: table(keyspace),
            plan,
            requests,
        }
    }

    fn row(&self) -> Document {
        documents(&self.store, &self.place, "").remove(0)
    }

    fn texts(&self) -> Vec<String> {
        texts(&self.store, &self.place, "")
    }

    /// Performs changes, and reacts to the requests. The user can stop the changes.
    fn apply(
        &self,
        changes: &[DocumentChange],
        reactions: &[(&'static str, Reaction)],
        is_canceled: bool,
    ) -> Result<ChangeReport<DocumentChange>, Error> {
        self.requests.lock().unwrap().clear();
        *self.plan.lock().unwrap() = reactions.to_vec();
        let control = Control::default();
        let result = thread::scope(|scope| {
            if is_canceled {
                scope.spawn(|| {
                    thread::sleep(PATIENCE);
                    control.cancel();
                });
            }
            let content = self.store.documents().unwrap();
            content.apply(&self.place, changes, self.store.permit().unwrap(), &control)
        });
        assert!(self.plan.lock().unwrap().is_empty(), "{result:?}");
        result
    }

    /// Returns whether a request had the statement with the consistency `LOCAL_SERIAL`.
    fn has_serial(&self, statement: &str) -> bool {
        let part = [statement.as_bytes(), &[0, 9]].concat();
        let requests = self.requests.lock().unwrap();
        let mut requests = requests.iter();
        requests.any(|request| request.windows(part.len()).any(|window| window == part))
    }
}

#[test]
#[ignore = "needs a server, see docs/development.md"]
fn one_statement_happens_completely_or_not_at_all() {
    let server = TestServer::shared();
    let stage = Stage::new(&server, "single");
    let change = replace(
        &stage.row(),
        r#"{"shop": "a", "id": 1, "city": "c", "total": 6}"#,
    );
    for reaction in [
        Reaction::Reject(WRITE_TIMEOUT),
        Reaction::Reject(TRUNCATE_ERROR),
        Reaction::Reject(SERVER_ERROR),
        Reaction::End,
    ] {
        let result = stage.apply(slice::from_ref(&change), &[("SET total", reaction)], false);
        let error = result.unwrap_err();
        assert!(matches!(error, Error::Unclear(_)), "{error:?}");
        assert_eq!(stage.texts(), [ROW]);
    }
    // The error of a later change does not hide the first one.
    let first = DocumentChange::Insert(data(r#"{"shop": "a", "id": 2, "total": 1}"#));
    let reaction = Reaction::Reject(WRITE_TIMEOUT);
    let report = stage.apply(&[first, change], &[("SET total", reaction)], false);
    let report = report.unwrap();
    assert_eq!((report.applied, report.refused), (1, Some(1)));
    assert!(
        matches!(report.failure, Some(Error::Unclear(_))),
        "{report:?}"
    );
    assert_eq!(report.undo.len(), 1);
}

#[test]
#[ignore = "needs a server, see docs/development.md"]
fn the_second_statement_can_have_an_unknown_result() {
    let server = TestServer::shared();
    let stage = Stage::new(&server, "half");
    for (reaction, is_canceled) in [
        (Reaction::Reject(WRITE_TIMEOUT), false),
        (Reaction::End, false),
        (Reaction::Pass(SLOW), true),
    ] {
        let after = r#"{"shop": "a", "id": 1, "city": "c", "total": 6}"#;
        let change = [replace(&stage.row(), after)];
        let report = stage.apply(&change, &[("SET city", reaction)], is_canceled);
        let report = report.unwrap();
        assert_eq!((report.applied, report.refused), (0, Some(0)));
        let error = report.failure.unwrap();
        assert!(matches!(error, Error::Incomplete(_)), "{error:?}");
        let text = error.to_string();
        assert!(text.contains("the row shop = 'a', id = 1"), "{text}");
        assert!(text.contains("static columns"), "{text}");
        assert!(text.contains("is unknown"), "{text}");
        assert!(!text.contains("but not"), "{text}");
        let warning = "The server can have performed a part";
        assert_eq!(text.matches(warning).count(), 1, "{text}");
        // The reversal of the first statement does not touch the static column.
        assert_eq!(report.undo.len(), 1);
        apply(&stage.store, &stage.place, &report.undo);
        assert_eq!(stage.row().value.get("total"), Some(&data("5")));
    }
}

#[test]
#[ignore = "needs a server, see docs/development.md"]
fn a_read_settles_an_unknown_result() {
    let server = TestServer::shared();
    let stage = Stage::new(&server, "settled");
    let change = replace(
        &stage.row(),
        r#"{"shop": "a", "id": 1, "city": "c", "total": 6}"#,
    );
    let changes = [change];
    let rejected = |part| (part, Reaction::Reject(WRITE_TIMEOUT));
    let error = stage.apply(&changes, &[rejected("SET total")], false);
    assert!(matches!(error, Err(Error::Unclear(_))), "{error:?}");
    let of_row = "SELECT shop FROM settled.t WHERE shop = 'a' AND id = 1 LIMIT 1";
    let of_partition = "SELECT shop FROM settled.t WHERE shop = 'a' LIMIT 1";
    assert!(stage.has_serial(of_row));
    let report = stage.apply(&changes, &[rejected("SET city")], false);
    assert!(stage.has_serial(of_partition));
    apply(&stage.store, &stage.place, &report.unwrap().undo);

    // The read has an end, and the error of the change stays.
    let slow = ("LIMIT 1", Reaction::Pass(4 * SLOW));
    let failing = ("LIMIT 1", Reaction::Reject(SERVER_ERROR));
    for (keyspace, reaction, is_canceled, limit) in [
        ("settled_wrong", failing, false, SLOW),
        ("settled_canceled", slow, true, SLOW),
        ("settled_late", slow, false, 3 * SLOW),
    ] {
        // The relay holds the later requests of a slow connection back too.
        let stage = Stage::new(&server, keyspace);
        let after = r#"{"shop": "a", "id": 1, "city": "c", "total": 6}"#;
        let changes = [replace(&stage.row(), after)];
        let start = Instant::now();
        let error = stage.apply(&changes, &[rejected("SET total"), reaction], is_canceled);
        assert!(matches!(error, Err(Error::Unclear(_))), "{error:?}");
        assert!(start.elapsed() < limit, "{:?}", start.elapsed());
    }
}

#[test]
#[ignore = "needs a server, see docs/development.md"]
fn a_canceled_sign_in_sends_no_change() {
    const PASS: u8 = 0;
    const END: u8 = 1;
    const DELAY: u8 = 2;
    let server = TestServer::shared();
    server.prepare("resigned", "id int PRIMARY KEY, a int");
    let mode = Arc::new(AtomicU8::new(PASS));
    let port = intercept(server.port, {
        let mode = mode.clone();
        move |request| match mode.load(Ordering::SeqCst) {
            END => Reaction::End,
            DELAY if !request.is_empty() => Reaction::Pass(2 * PATIENCE),
            _ => Reaction::Pass(Duration::ZERO),
        }
    });
    let profile = server.profile(|settings| settings.port = port);
    let store = try_open(profile, PASSWORD).unwrap();
    let place = table("resigned");
    let shell = shell(&store, "resigned");
    assert_eq!(documents(&store, &place, ""), []);
    shell
        .try_run("SELECT * FROM t", 1, &Control::default())
        .unwrap();
    // Both connections end, and the next ones need more time than the user has.
    mode.store(END, Ordering::SeqCst);
    thread::sleep(PATIENCE);
    mode.store(DELAY, Ordering::SeqCst);
    let canceled = |action: &dyn Fn(&Control) -> Error| {
        let control = Control::default();
        thread::scope(|scope| {
            scope.spawn(|| {
                thread::sleep(PATIENCE);
                control.cancel();
            });
            action(&control)
        })
    };
    let error = canceled(&|control| {
        let change = DocumentChange::Insert(data(r#"{"id": 1}"#));
        let content = store.documents().unwrap();
        let result = content.apply(&place, &[change], store.permit().unwrap(), control);
        result.unwrap_err()
    });
    assert_eq!(error, Error::Canceled);
    let error = canceled(&|control| {
        let result = shell.try_run("INSERT INTO t (id) VALUES (2)", 1, control);
        result.unwrap_err()
    });
    assert_eq!(error, Error::Canceled);
    mode.store(PASS, Ordering::SeqCst);
    assert_eq!(documents(&store, &place, ""), []);
}
