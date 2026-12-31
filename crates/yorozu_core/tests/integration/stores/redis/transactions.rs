//! Transactions that the server rejects, interrupts, or performs only in part.

use std::{
    thread,
    time::{Duration, Instant},
};

use yorozu_core::{
    ChangeReport, Control, Data, DataStore, Error, KeyChange, KeyItems, KeyName, Password, Reply,
    StreamEntry,
};

use super::{
    Product, TestServer,
    changes::{bytes, name, push, set_score, set_text},
    console::{SCRIPT_LIMIT, cancel},
    elements, for_both, place, run, try_apply, try_open, try_run, value,
};

for_both!(
    a_value_that_the_server_rejects_changes_nothing,
    a_failure_in_a_transaction_warns_about_the_other_changes,
    a_server_without_transactions_changes_nothing,
    a_canceled_script_keeps_the_other_changes,
    a_cancellation_waits_for_the_changes,
    a_lost_change_does_not_run_again,
);

fn create(items: KeyItems, expires_in: Option<Duration>) -> KeyChange {
    KeyChange::Create {
        name: name("new"),
        items,
        expires_in,
    }
}

fn a_value_that_the_server_rejects_changes_nothing(product: Product) {
    let server = TestServer::start(product, &[]);
    let store = server.open();
    run(&store, "RPUSH list a");
    run(&store, "ZADD zset 1 a");
    let entry = |id: &str| StreamEntry {
        id: id.to_owned(),
        fields: vec![(bytes("f"), bytes("v"))],
    };
    // The entries start with the newest one.
    let streams = [
        vec![entry("x")],
        vec![entry("5-1"), entry("5-1")],
        vec![entry("5-1"), entry("7-1")],
        vec![entry("0-0")],
        vec![entry("5-1"), entry("")],
    ];
    let mut changes: Vec<KeyChange> = streams
        .into_iter()
        .map(|entries| create(KeyItems::Stream(entries), None))
        .collect();
    changes.extend([
        set_score("zset", "a", Some("1"), Some("1e400")),
        set_score("zset", "b", None, Some("-1e400")),
        create(
            KeyItems::SortedSet(vec![(bytes("a"), "1e400".to_owned())]),
            None,
        ),
        create(KeyItems::Text(bytes("a")), Some(Duration::MAX)),
        KeyChange::SetExpiry {
            name: name("zset"),
            expires_in: Some(Duration::MAX),
        },
    ]);
    for change in changes {
        let error = try_apply(&store, &[change.clone(), push("list", "x", false)]).unwrap_err();
        assert!(
            matches!(error, Error::NotPossible(_)),
            "{change:?} {error:?}"
        );
        assert_eq!(value(&store, "LLEN list"), Data::integer(1), "{change:?}");
        assert_eq!(value(&store, "EXISTS new"), Data::integer(0), "{change:?}");
    }
    // The server rejects this text, but not its normal form.
    let change = set_score("zset", "a", Some("1"), Some("1e-400"));
    assert_eq!(try_apply(&store, &[change]).unwrap().applied, 1);
    let scores = vec![(bytes("a"), "0".to_owned())];
    assert_eq!(elements(&store, "zset"), KeyItems::SortedSet(scores));
}

fn a_failure_in_a_transaction_warns_about_the_other_changes(product: Product) {
    let server = TestServer::start(product, &[]);
    let store = server.open();
    run(&store, "RPUSH list a");
    let restore = KeyChange::Restore {
        name: name("new"),
        dump: bytes("not a dump"),
        expires_at: None,
    };
    let Err(Error::Incomplete(reason)) = try_apply(&store, &[restore, push("list", "x", false)])
    else {
        panic!("the transaction has no failure");
    };
    assert!(reason.starts_with("DUMP payload"), "{reason}");
    assert_eq!(value(&store, "LLEN list"), Data::integer(2));
}

/// Opens a store for a user who can do everything except one command.
pub fn open_without(server: &TestServer, command: &str) -> DataStore {
    let user = format!("ACL SETUSER limited on nopass ~* &* +@all -{command}");
    run(&server.open(), &user);
    let profile = server.profile(|server| server.user = "limited".to_owned());
    try_open(profile, Password::none()).unwrap()
}

fn a_server_without_transactions_changes_nothing(product: Product) {
    let server = TestServer::start(product, &[]);
    run(&server.open(), "SET text one");
    let store = open_without(&server, "multi");
    let is_rejected = |error: &Error| {
        matches!(error, Error::Server(error)
            if error.code == "NOPERM" && error.message.contains("multi"))
    };
    let error = try_apply(&store, &[set_text("text", "one", "two")]).unwrap_err();
    assert!(is_rejected(&error), "{error:?}");
    let error = try_run(&store, "MULTI\nSET text two\nEXEC").unwrap_err();
    assert!(is_rejected(&error), "{error:?}");
    assert_eq!(value(&store, "GET text"), Data::text("one"));
}

fn a_canceled_script_keeps_the_other_changes(product: Product) {
    let server = TestServer::start(product, SCRIPT_LIMIT);
    let store = server.open();
    let text = "MULTI\nSET a 1\nEVAL \"while true do end\" 0\nSET b 1\nEXEC";
    let (result, time) = cancel(&store, text);
    let replies = result.unwrap();
    let [Reply::Rows { rows, .. }] = replies.as_slice() else {
        panic!("{replies:?} is no table");
    };
    assert_eq!(rows[0][1], Data::text("OK"));
    assert_eq!(rows[1][1].type_name(), "Error");
    assert_eq!(rows[2][1], Data::text("OK"));
    assert!(time < Duration::from_secs(3), "{time:?}");
    assert_eq!(value(&store, "EXISTS a b"), Data::integer(2));
}

/// Applies a change in another thread, and cancels it.
fn cancel_change(
    store: &DataStore,
    change: KeyChange,
) -> (Result<ChangeReport<KeyChange>, Error>, Duration) {
    let control = Control::default();
    thread::scope(|scope| {
        let running = scope.spawn(|| {
            let keys = store.keys().unwrap();
            keys.apply(&place(0), &[change], store.permit().unwrap(), &control)
        });
        thread::sleep(Duration::from_millis(500));
        assert!(!running.is_finished());
        let start = Instant::now();
        control.cancel();
        (running.join().unwrap(), start.elapsed())
    })
}

fn a_cancellation_waits_for_the_changes(product: Product) {
    let server = TestServer::start(product, &[]);
    let (store, other) = (server.open(), server.open());
    run(&store, "SET text one");
    // The other user stops only the changes, so the transaction is already on its way.
    run(&other, "CLIENT PAUSE 2000 WRITE");
    let (result, time) = cancel_change(&store, set_text("text", "one", "two"));
    assert_eq!(result.unwrap().applied, 1);
    assert!(time > Duration::from_millis(500), "{time:?}");
    assert_eq!(elements(&store, "text"), KeyItems::Text(bytes("two")));

    // The other user stops all commands, so the transaction does not start.
    run(&other, "CLIENT PAUSE 2000 ALL");
    let (result, time) = cancel_change(&store, set_text("text", "two", "three"));
    assert_eq!(result.unwrap_err(), Error::Canceled);
    assert!(time < Duration::from_secs(1), "{time:?}");
    assert_eq!(
        elements(&server.open(), "text"),
        KeyItems::Text(bytes("two"))
    );
}

fn a_lost_change_does_not_run_again(product: Product) {
    let server = TestServer::start(product, &[]);
    let (store, other) = (server.open(), server.open());
    let result = thread::scope(|scope| {
        let waiting = scope.spawn(|| try_run(&store, "BLPOP queue 5"));
        thread::sleep(Duration::from_millis(500));
        run(&other, "CLIENT KILL TYPE normal");
        waiting.join().unwrap()
    });
    assert!(
        matches!(result, Err(Error::ConnectionLost(_))),
        "{result:?}"
    );
    run(&other, "RPUSH queue x");
    assert_eq!(value(&other, "LLEN queue"), Data::integer(1));
    let key = KeyName::new("queue");
    assert!(super::content(&store, &key).is_some());
}
