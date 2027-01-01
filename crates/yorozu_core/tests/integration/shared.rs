//! Tests that apply to all servers.

use std::{
    fmt::Write as _,
    fs,
    net::TcpListener,
    sync::Mutex,
    thread,
    time::{Duration, Instant},
};

use yorozu_core::{
    Access, Comparison, Condition, Connection, Control, Direction, Engine, Error, Event, Filter,
    Password, Position, Row, Session, Statement, TableName, TableQuery, TableStructure, Test, Tls,
    Value,
};

use crate::changes;
use crate::compare::check_compare;
use crate::exchange::{check_copy, check_large_files};
use crate::servers::{
    PASSWORD, ROW_COUNT, TestServer, change, events, open, rows, rows_of, try_open, try_run, value,
    wait_until, write,
};
use crate::suggest::check_suggestions;

/// The time that a cancellation can take on a busy computer. The statements run longer.
const SHORT: Duration = Duration::from_secs(20);
/// The idle time after which Yorozu checks a connection.
const IDLE: Duration = Duration::from_millis(2_100);

/// Defines a test for each function of this module.
macro_rules! shared_tests {
    ($server:path; $($name:ident)*) => {
        $(
            #[test]
            #[ignore = "needs a server, see docs/development.md"]
            fn $name() {
                $crate::shared::$name(&$server());
            }
        )*
    };
    ($server:path) => {
        $crate::shared::shared_tests! {
            $server;
            a_canceled_statement_ends_on_the_server
            a_cancellation_does_not_hit_the_next_statement
            a_canceled_result_ends_on_the_server
            a_canceled_change_has_no_effect
            a_waiting_change_is_cancelable
            a_task_behind_another_task_is_cancelable
            a_result_pauses_at_the_limit
            another_statement_closes_a_paused_result
            a_dropped_result_ends_on_the_server
            a_change_with_many_rows_ends_completely
            a_statement_of_the_user_does_not_run_after_a_reconnection
            a_read_of_the_app_connects_again
            a_query_of_the_user_does_not_run_twice
            a_change_does_not_run_twice
            a_lost_transaction_is_an_error
            a_protected_connection_rejects_changes_on_the_server
            changes_apply_together_or_not_at_all
            a_transaction_belongs_to_its_session
            a_closed_connection_leaves_no_session
            a_dropped_session_leaves_no_session
            a_token_is_renewed_after_a_rejection
            no_error_or_log_contains_the_password
            a_mistake_does_not_show_a_password
            the_certificate_is_checked
            a_startup_statement_runs_in_each_session
            a_silent_server_does_not_block_forever
            pages_contain_all_rows_in_order
            a_filter_finds_the_rows
            random_edits_apply_and_revert
            a_change_of_another_user_stops_the_edits
            the_database_chooses_the_missing_values
            a_new_key_names_the_changed_tables
            equal_rows_of_two_databases_have_no_difference
            names_complete_from_the_structure
            a_file_keeps_the_values_of_a_table
            a_large_file_is_complete_or_has_no_effect
        }
    };
}
pub(crate) use shared_tests;

fn canceled_after(control: &Control, time: Duration) -> thread::JoinHandle<()> {
    let control = control.clone();
    thread::spawn(move || {
        thread::sleep(time);
        control.cancel();
    })
}

fn run_with(session: &Session, statement: &Statement, control: &Control) -> Result<(), Error> {
    session
        .run(statement, usize::MAX, control, &mut |_| {})
        .map(drop)
}

/// Creates an empty table with the columns `id` and `a`.
fn table(session: &Session, name: &str) {
    write(
        session,
        &format!("CREATE TABLE {name} (id int NOT NULL PRIMARY KEY, a int)"),
    );
}

pub fn a_canceled_statement_ends_on_the_server(server: &TestServer) {
    let connection = server.connect();
    let observer = connection.main();
    let session = connection.open_session(&Control::default()).unwrap();
    let id = server.session_id(&session);
    let control = Control::default();
    let start = Instant::now();
    let statement = Statement::read(server.sql.sleep);
    let result = thread::scope(|scope| {
        let runner = scope.spawn(|| run_with(&session, &statement, &control));
        wait_until(|| server.is_active(observer, &id));
        control.cancel();
        runner.join().unwrap()
    });
    assert_eq!(result, Err(Error::Canceled));
    assert!(start.elapsed() < SHORT);
    // The function returned after the end on the server.
    assert!(!server.is_active(observer, &id));
    // The connection still works.
    assert_eq!(server.session_id(&session), id);
}

pub fn a_cancellation_does_not_hit_the_next_statement(server: &TestServer) {
    let connection = server.connect();
    let session = connection.main();
    let id = server.session_id(session);
    for round in 0..60 {
        let control = Control::default();
        // The cancellation arrives before, during, or after the statement.
        let canceler = canceled_after(&control, Duration::from_micros(round * 50));
        let text = "SELECT COUNT(*) FROM numbers WHERE label LIKE '%7%'";
        let result = run_with(session, &Statement::read(text), &control);
        assert!(
            matches!(result, Ok(()) | Err(Error::Canceled)),
            "{result:?}"
        );
        assert_eq!(value(session, "SELECT 1"), Value::Integer(1));
        canceler.join().unwrap();
    }
    assert_eq!(server.session_id(session), id);
}

pub fn a_canceled_result_ends_on_the_server(server: &TestServer) {
    let connection = server.connect();
    let session = connection.open_session(&Control::default()).unwrap();
    let id = server.session_id(&session);
    let control = Control::default();
    let start = Instant::now();
    let statement = Statement::read("SELECT a.n, b.label FROM numbers a CROSS JOIN numbers b");
    let mut count = 0;
    let result = session.run(&statement, usize::MAX, &control, &mut |event| {
        if let Event::Rows(rows) = event {
            count += rows.len();
            control.cancel();
        }
    });
    assert_eq!(result.map(drop), Err(Error::Canceled));
    assert!(count > 0);
    assert!(start.elapsed() < SHORT);
    assert!(!server.is_active(connection.main(), &id));
    assert_eq!(server.session_id(&session), id);
}

pub fn a_canceled_change_has_no_effect(server: &TestServer) {
    let connection = server.connect();
    let session = connection.main();
    table(session, "canceled_change");
    write(session, "INSERT INTO canceled_change VALUES (1, 0)");
    let control = Control::default();
    let text = server.sql.slow_change.replace("{table}", "canceled_change");
    let canceler = canceled_after(&control, Duration::from_millis(300));
    let result = run_with(session, &Statement::write(text), &control);
    canceler.join().unwrap();
    assert_eq!(result, Err(Error::Canceled));
    let a = value(session, "SELECT a FROM canceled_change");
    assert_eq!(a, Value::Integer(0));
}

pub fn a_waiting_change_is_cancelable(server: &TestServer) {
    let connection = server.connect();
    let session = connection.main();
    table(session, "waiting_change");
    write(session, "INSERT INTO waiting_change VALUES (1, 0)");
    let other = connection.open_session(&Control::default()).unwrap();
    write(&other, "BEGIN");
    write(&other, "UPDATE waiting_change SET a = 1");
    assert!(other.is_in_transaction());
    let control = Control::default();
    let canceler = canceled_after(&control, Duration::from_millis(300));
    let statement = Statement::write("UPDATE waiting_change SET a = 2");
    let start = Instant::now();
    let result = run_with(session, &statement, &control);
    canceler.join().unwrap();
    assert_eq!(result, Err(Error::Canceled));
    assert!(start.elapsed() < SHORT);
    other.commit().unwrap();
    let a = value(session, "SELECT a FROM waiting_change");
    assert_eq!(a, Value::Integer(1));
}

pub fn a_task_behind_another_task_is_cancelable(server: &TestServer) {
    let connection = server.connect();
    let session = connection.open_session(&Control::default()).unwrap();
    let id = server.session_id(&session);
    let (first, second) = (Control::default(), Control::default());
    let sleep = Statement::read(server.sql.sleep);
    thread::scope(|scope| {
        let runner = scope.spawn(|| run_with(&session, &sleep, &first));
        wait_until(|| server.is_active(connection.main(), &id));
        let canceler = canceled_after(&second, Duration::from_millis(100));
        let start = Instant::now();
        let result = run_with(&session, &Statement::write("DROP TABLE numbers"), &second);
        assert_eq!(result, Err(Error::Canceled));
        assert!(start.elapsed() < SHORT);
        canceler.join().unwrap();
        // The first task still runs.
        assert!(server.is_active(connection.main(), &id));
        first.cancel();
        assert_eq!(runner.join().unwrap(), Err(Error::Canceled));
    });
    // The second task never ran.
    assert_eq!(
        value(&session, "SELECT 1 FROM numbers WHERE n = 1"),
        Value::Integer(1)
    );
}

pub fn a_result_pauses_at_the_limit(server: &TestServer) {
    let connection = server.connect();
    let session = connection.main();
    let statement = Statement::read("SELECT n FROM numbers ORDER BY n");
    let (first, mut outcome) = events(session, &statement, 1_000).unwrap();
    assert!(matches!(&first[0], Event::Columns(columns) if columns[0].name == "n"));
    let mut all = rows_of(first);
    assert_eq!(all.len(), 1_000);
    let mut parts = 1;
    while let Some(rest) = outcome.rest {
        let mut more = Vec::new();
        outcome = rest
            .more(50_000, &Control::default(), &mut |event| more.push(event))
            .unwrap();
        all.extend(rows_of(more));
        parts += 1;
    }
    assert_eq!(parts, 4);
    let expected: Vec<Row> = (1..=ROW_COUNT).map(|n| vec![Value::Integer(n)]).collect();
    assert!(all == expected);
    // A result with exactly the number of rows of the limit has no more rows.
    let statement = Statement::read("SELECT n FROM numbers WHERE n <= 10");
    let (events, outcome) = events(session, &statement, 10).unwrap();
    assert_eq!(rows_of(events).len(), 10);
    assert!(outcome.rest.is_none());
}

pub fn another_statement_closes_a_paused_result(server: &TestServer) {
    let connection = server.connect();
    let session = connection.main();
    let statement = Statement::read("SELECT n FROM numbers");
    let (_, outcome) = events(session, &statement, 10).unwrap();
    assert_eq!(value(session, "SELECT 1"), Value::Integer(1));
    let rest = outcome.rest.unwrap();
    let result = rest.more(10, &Control::default(), &mut |_| {});
    assert_eq!(result.map(drop), Err(Error::ResultClosed));
}

pub fn a_dropped_result_ends_on_the_server(server: &TestServer) {
    let connection = server.connect();
    let session = connection.open_session(&Control::default()).unwrap();
    let id = server.session_id(&session);
    let statement = Statement::read("SELECT a.n, b.label FROM numbers a CROSS JOIN numbers b");
    let (_, outcome) = events(&session, &statement, 1_000).unwrap();
    assert!(outcome.rest.is_some());
    drop(outcome);
    wait_until(|| !server.is_active(connection.main(), &id));
    assert_eq!(server.session_id(&session), id);
}

pub fn a_change_with_many_rows_ends_completely(server: &TestServer) {
    let connection = server.connect();
    let session = connection.main();
    // The caller does not know whether the statement changes something.
    let statement = Statement::write("SELECT n FROM numbers");
    let (events, outcome) = events(session, &statement, 10).unwrap();
    assert!(outcome.rest.is_none());
    assert!(events.contains(&Event::Truncated));
    assert_eq!(rows_of(events).len(), 10);
    assert_eq!(value(session, "SELECT 1"), Value::Integer(1));
}

/// Ends the connection of a session. After [`IDLE`], Yorozu notices the end before
/// the next statement. At once, the next statement fails.
fn lose(server: &TestServer, connection: &Connection, session: &Session, idle: Duration) {
    let id = server.session_id(session);
    server.kill(connection.main(), &id);
    thread::sleep(idle);
}

pub fn a_statement_of_the_user_does_not_run_after_a_reconnection(server: &TestServer) {
    let connection = server.connect();
    let session = connection.open_session(&Control::default()).unwrap();
    table(&session, "after_reconnection");
    write(&session, "INSERT INTO after_reconnection VALUES (1, 0)");
    for (access, text) in [
        (Access::Write, "DELETE FROM after_reconnection"),
        // The settings also decide which rows a statement reads.
        (Access::Read, "SELECT a FROM after_reconnection"),
    ] {
        let id = server.session_id(&session);
        lose(server, &connection, &session, IDLE);
        let mut events = Vec::new();
        let statement = Statement {
            text: text.to_owned(),
            access,
        };
        let result = session.run(&statement, 10, &Control::default(), &mut |event| {
            events.push(event);
        });
        assert_eq!(result.map(drop), Err(Error::SettingsLost));
        assert_eq!(events, []);
        let count = value(connection.main(), "SELECT COUNT(*) FROM after_reconnection");
        assert_eq!(count, Value::Integer(1));
        // The user knows about the loss now.
        assert_ne!(server.session_id(&session), id);
    }

    // The plan depends on the settings too.
    lose(server, &connection, &session, IDLE);
    let explain = || session.explain("SELECT 1", &Control::default());
    assert_eq!(explain(), Err(Error::SettingsLost));
    assert!(explain().is_ok());

    // The statement finds out about the end of the connection itself.
    lose(server, &connection, &session, Duration::ZERO);
    let run = || try_run(&session, Access::Write, "DELETE FROM after_reconnection");
    let result = run();
    assert!(
        matches!(result, Err(Error::ConnectionLost(_))),
        "{result:?}"
    );
    assert_eq!(run(), Err(Error::SettingsLost));
    let count = value(connection.main(), "SELECT COUNT(*) FROM after_reconnection");
    assert_eq!(count, Value::Integer(1));
    assert_eq!(run(), Ok(Vec::new()));
    assert_eq!(
        value(&session, "SELECT COUNT(*) FROM after_reconnection"),
        Value::Integer(0)
    );
}

pub fn a_read_of_the_app_connects_again(server: &TestServer) {
    let connection = server.connect();
    let session = connection.open_session(&Control::default()).unwrap();
    let control = Control::default();
    let schemas = session.schemas(&control).unwrap();
    let schema = session.info().database.clone().unwrap();
    let schema = match session.engine() {
        Engine::PostgreSql => "public".to_owned(),
        Engine::SqlServer => "dbo".to_owned(),
        _ => schema,
    };
    let name = TableName {
        schema,
        name: "numbers".to_owned(),
    };
    let numbers = session.table(&name, &control).unwrap();
    for idle in [Duration::ZERO, IDLE] {
        lose(server, &connection, &session, idle);
        assert_eq!(session.schemas(&control).unwrap(), schemas);
        // The next statement of the user could need the lost settings.
        let result = try_run(&session, Access::Read, "SELECT 1");
        assert_eq!(result, Err(Error::SettingsLost));
        lose(server, &connection, &session, idle);
        let page = session.table_page(&numbers, &TableQuery::default(), None, &control);
        assert_eq!(page.unwrap().rows[0][0], Value::Integer(1));
        let result = try_run(&session, Access::Read, "SELECT 1");
        assert_eq!(result, Err(Error::SettingsLost));
    }
}

/// Checks that a statement never reaches a table with the same name in the
/// default schema. `enter` selects the other schema for the session.
pub fn check_lost_schema(server: &TestServer, connection: &Connection, create: &str, enter: &str) {
    let session = connection.open_session(&Control::default()).unwrap();
    table(&session, "same_name");
    write(&session, "INSERT INTO same_name VALUES (1, 0)");
    write(&session, create);
    write(&session, enter);
    table(&session, "same_name");
    write(&session, "INSERT INTO same_name VALUES (1, 0), (2, 0)");
    lose(server, connection, &session, IDLE);
    let delete = || try_run(&session, Access::Write, "DELETE FROM same_name");
    assert_eq!(delete(), Err(Error::SettingsLost));
    write(&session, enter);
    assert_eq!(delete(), Ok(Vec::new()));
    let count = "SELECT COUNT(*) FROM same_name";
    assert_eq!(value(&session, count), Value::Integer(0));
    assert_eq!(value(connection.main(), count), Value::Integer(1));
}

pub fn a_query_of_the_user_does_not_run_twice(server: &TestServer) {
    let connection = server.connect();
    let observer = connection.main();
    let session = connection.open_session(&Control::default()).unwrap();
    let id = server.session_id(&session);
    let start = Instant::now();
    // The query could call a function that changes data.
    let result = thread::scope(|scope| {
        let runner = scope.spawn(|| try_run(&session, Access::Read, server.sql.sleep));
        wait_until(|| server.is_active(observer, &id));
        server.kill(observer, &id);
        runner.join().unwrap()
    });
    assert!(
        matches!(result, Err(Error::ConnectionLost(_))),
        "{result:?}"
    );
    assert!(start.elapsed() < SHORT);
}

pub fn a_change_does_not_run_twice(server: &TestServer) {
    let connection = server.connect();
    let observer = connection.main();
    let session = connection.open_session(&Control::default()).unwrap();
    table(&session, "single_change");
    write(&session, "INSERT INTO single_change VALUES (1, 0)");
    let id = server.session_id(&session);
    let text = server.sql.slow_change.replace("{table}", "single_change");
    let result = thread::scope(|scope| {
        let runner = scope.spawn(|| try_run(&session, Access::Write, &text));
        wait_until(|| server.is_active(observer, &id));
        server.kill(observer, &id);
        runner.join().unwrap()
    });
    assert!(
        matches!(result, Err(Error::ConnectionLost(_))),
        "{result:?}"
    );
    // The next statement connects again.
    let text = "SELECT a FROM single_change";
    let result = try_run(&session, Access::Read, text);
    assert_eq!(result, Err(Error::SettingsLost));
    let a = value(&session, text);
    assert_eq!(a, Value::Integer(0));
}

pub fn a_lost_transaction_is_an_error(server: &TestServer) {
    let connection = server.connect();
    let session = connection.open_session(&Control::default()).unwrap();
    table(&session, "lost_transaction");
    for idle in [Duration::ZERO, IDLE] {
        let id = server.session_id(&session);
        write(&session, "BEGIN");
        write(&session, "INSERT INTO lost_transaction VALUES (1, 0)");
        assert!(session.is_in_transaction());
        server.kill(connection.main(), &id);
        thread::sleep(idle);
        let result = try_run(&session, Access::Read, "SELECT 1");
        assert_eq!(result, Err(Error::TransactionLost));
        assert!(!session.is_in_transaction());
        // The rest of the transaction does not run without its start.
        let insert = "INSERT INTO lost_transaction VALUES (2, 0)";
        let result = try_run(&session, Access::Write, insert);
        assert_eq!(result, Err(Error::SettingsLost));
        let count = value(&session, "SELECT COUNT(*) FROM lost_transaction");
        assert_eq!(count, Value::Integer(0));
    }
    write(&session, "BEGIN");
    write(&session, "INSERT INTO lost_transaction VALUES (1, 0)");
    let id = server.session_id(&session);
    server.kill(connection.main(), &id);
    // The server can have received the statement before the connection ended.
    assert_eq!(session.commit(), Err(Error::CommitUnknown));
}

pub fn a_protected_connection_rejects_changes_on_the_server(server: &TestServer) {
    let mut profile = server.profile.clone();
    let normal = server.connect();
    table(normal.main(), "protected");
    write(normal.main(), "INSERT INTO protected VALUES (1, 0)");
    profile.is_protected = true;
    let connection = open(profile);
    let session = connection.main();
    assert!(!connection.allows_changes());

    let text = "UPDATE protected SET a = 1";
    let result = try_run(session, Access::Write, text);
    assert_eq!(result, Err(Error::Protected));
    // The server is the second check if the caller is wrong.
    for text in [
        text,
        "DELETE FROM protected",
        "DROP TABLE protected",
        "CREATE TABLE protected_2 (a int)",
    ] {
        let result = try_run(session, Access::Read, text);
        assert!(
            matches!(result, Err(Error::Server(_))),
            "{text}: {result:?}"
        );
        assert!(!session.is_in_transaction());
    }
    let result = session.apply(vec![change(text, None)], &Control::default());
    assert_eq!(result, Err(Error::Protected));
    assert_eq!(value(session, "SELECT a FROM protected"), Value::Integer(0));
    // A result that pauses is protected too.
    let statement = Statement::read("SELECT n FROM numbers");
    let (_, outcome) = events(session, &statement, 10).unwrap();
    let mut count = 0;
    let rest = outcome.rest.unwrap();
    let outcome = rest.more(10, &Control::default(), &mut |event| {
        count += rows_of(vec![event]).len();
    });
    assert_eq!(count, 10);
    drop(outcome);

    // The permission applies to all sessions.
    let other = connection.open_session(&Control::default()).unwrap();
    connection.set_allows_changes(true);
    assert_eq!(write(&other, text), 1);
    connection.set_allows_changes(false);
    assert_eq!(try_run(&other, Access::Write, text), Err(Error::Protected));
    assert_eq!(value(session, "SELECT a FROM protected"), Value::Integer(1));
}

pub fn changes_apply_together_or_not_at_all(server: &TestServer) {
    let connection = server.connect();
    let session = connection.main();
    let control = Control::default();
    table(session, "applied");
    let apply = |changes| session.apply(changes, &control);
    apply(vec![
        change("INSERT INTO applied VALUES (1, 1), (2, 2)", Some(2)),
        change("UPDATE applied SET a = 10 WHERE id = 1", Some(1)),
        // The row already has this value.
        change("UPDATE applied SET a = 2 WHERE id = 2", Some(1)),
    ])
    .unwrap();
    let expected = [
        vec![Value::Integer(1), Value::Integer(10)],
        vec![Value::Integer(2), Value::Integer(2)],
    ];
    let current = || rows(session, "SELECT id, a FROM applied ORDER BY id");
    assert_eq!(current(), expected);

    let result = apply(vec![
        change("DELETE FROM applied WHERE id = 1", Some(1)),
        change("UPDATE applied SET a = 0 WHERE id = 2 AND a = 5", Some(1)),
    ]);
    assert_eq!(
        result,
        Err(Error::UnexpectedRowCount {
            index: 1,
            expected: 1,
            actual: 0
        })
    );
    assert_eq!(current(), expected);

    let result = apply(vec![
        change("DELETE FROM applied WHERE id = 1", Some(1)),
        change("INSERT INTO applied VALUES (2, 0)", Some(1)),
    ]);
    assert!(matches!(result, Err(Error::Server(_))), "{result:?}");
    assert_eq!(current(), expected);

    // A cancellation discards everything.
    let canceled = Control::default();
    let canceler = canceled_after(&canceled, Duration::from_millis(300));
    let slow = server.sql.slow_change.replace("{table}", "applied");
    let changes = vec![
        change("DELETE FROM applied WHERE id = 1", Some(1)),
        change(slow, None),
    ];
    assert_eq!(session.apply(changes, &canceled), Err(Error::Canceled));
    canceler.join().unwrap();
    assert_eq!(current(), expected);
    assert!(!session.is_in_transaction());

    write(session, "BEGIN");
    let result = apply(vec![change("DELETE FROM applied", None)]);
    assert!(matches!(result, Err(Error::NotPossible(_))), "{result:?}");
    session.roll_back().unwrap();
}

pub fn a_transaction_belongs_to_its_session(server: &TestServer) {
    let connection = server.connect();
    let session = connection.main();
    table(session, "transactions");
    let other = connection.open_session(&Control::default()).unwrap();
    let count = |session| value(session, "SELECT COUNT(*) FROM transactions");
    write(session, "BEGIN");
    // A statement without a change keeps the transaction open.
    assert_eq!(count(session), Value::Integer(0));
    assert!(session.is_in_transaction());
    write(session, "INSERT INTO transactions VALUES (1, 1)");
    // An error does not hide the transaction.
    let result = try_run(session, Access::Write, "INSERT INTO nowhere VALUES (1)");
    assert!(matches!(result, Err(Error::Server(_))), "{result:?}");
    assert!(session.is_in_transaction());
    assert!(!other.is_in_transaction());
    assert_eq!(count(&other), Value::Integer(0));
    session.roll_back().unwrap();
    assert!(!session.is_in_transaction());

    write(session, "BEGIN");
    write(session, "INSERT INTO transactions VALUES (1, 1)");
    session.commit().unwrap();
    assert!(!session.is_in_transaction());
    assert_eq!(count(&other), Value::Integer(1));
    // Without a transaction, the function does nothing.
    session.commit().unwrap();
}

pub fn a_closed_connection_leaves_no_session(server: &TestServer) {
    let observer = server.connect();
    let connection = server.connect();
    let session = connection.open_session(&Control::default()).unwrap();
    let paused = connection.open_session(&Control::default()).unwrap();
    let statement = Statement::read("SELECT n FROM numbers");
    let (_, outcome) = events(&paused, &statement, 10).unwrap();
    let ids = [
        server.session_id(connection.main()),
        server.session_id(&session),
    ];
    let start = Instant::now();
    thread::scope(|scope| {
        let runner = scope.spawn(|| try_run(&session, Access::Read, server.sql.sleep));
        wait_until(|| server.is_active(observer.main(), &ids[1]));
        assert!(connection.close());
        assert_eq!(runner.join().unwrap(), Err(Error::Canceled));
    });
    assert!(start.elapsed() < SHORT);
    for id in &ids {
        wait_until(|| !server.has_session(observer.main(), id));
    }
    let result = outcome
        .rest
        .unwrap()
        .more(1, &Control::default(), &mut |_| {});
    assert!(matches!(result, Err(Error::ResultClosed)), "{result:?}");
    let result = try_run(&session, Access::Read, "SELECT 1");
    assert_eq!(result, Err(Error::Closed));
    let result = connection.open_session(&Control::default());
    assert_eq!(result.map(drop), Err(Error::Closed));
}

pub fn a_dropped_session_leaves_no_session(server: &TestServer) {
    let connection = server.connect();
    let session = connection.open_session(&Control::default()).unwrap();
    let id = server.session_id(&session);
    assert!(server.has_session(connection.main(), &id));
    drop(session);
    wait_until(|| !server.has_session(connection.main(), &id));
    let other = server.connect();
    let id = server.session_id(other.main());
    drop(other);
    wait_until(|| !server.has_session(connection.main(), &id));
}

pub fn a_token_is_renewed_after_a_rejection(server: &TestServer) {
    let connection = server.connect();
    let session = connection.main();
    let set_password = |password: &str| {
        let text = match connection.engine() {
            Engine::MySql => {
                format!("ALTER USER 'token'@'localhost' IDENTIFIED BY '{password}'")
            }
            _ => format!("ALTER USER token PASSWORD '{password}'"),
        };
        write(session, &text);
    };
    match connection.engine() {
        Engine::MySql => write(
            session,
            "CREATE USER 'token'@'localhost' IDENTIFIED BY 'first-token'",
        ),
        _ => write(session, "CREATE USER token PASSWORD 'first-token'"),
    };
    let file = server.folder.path("token");
    fs::write(&file, "first-token\n").unwrap();
    let mut profile = server.with(|server| {
        server.user = "token".to_owned();
        server.database = None;
    });
    if connection.engine() == Engine::PostgreSql {
        profile = server.with(|server| server.user = "token".to_owned());
    }
    let command = Password::command(format!("cat '{}'", file.display()));
    let token = Connection::open(profile, command, &Control::default()).unwrap();
    // The server accepts only a new token now.
    set_password("second-token");
    fs::write(&file, "second-token\n").unwrap();
    let other = token.open_session(&Control::default()).unwrap();
    assert_eq!(value(&other, "SELECT 1"), Value::Integer(1));
    // The command cannot help if its output is wrong too.
    set_password("third-token");
    let result = token.open_session(&Control::default());
    assert!(
        matches!(result, Err(Error::Authentication(_))),
        "{result:?}"
    );
}

/// The log of all crates and of all tests that run at the same time.
struct Log(Mutex<String>);

static LOG: Log = Log(Mutex::new(String::new()));

impl log::Log for Log {
    fn enabled(&self, _: &log::Metadata<'_>) -> bool {
        true
    }

    fn log(&self, record: &log::Record<'_>) {
        let mut text = self.0.lock().unwrap();
        writeln!(text, "{} {}", record.target(), record.args()).unwrap();
    }

    fn flush(&self) {}
}

pub fn no_error_or_log_contains_the_password(server: &TestServer) {
    // The tests with another server can set the same logger first.
    let _ = log::set_logger(&LOG);
    log::set_max_level(log::LevelFilter::Trace);
    let wrong = "wrong-password-8f2c";
    let passwords = [
        Password::text(wrong),
        Password::command(format!("echo {wrong}")),
        Password::command(format!("echo {wrong}; echo {wrong} >&2; exit 3")),
    ];
    for password in passwords {
        for tls in [Tls::Off, Tls::Unverified] {
            let profile = server.with(|server| server.tls = tls.clone());
            assert!(!format!("{password:?}").contains(wrong));
            let result = Connection::open(profile, password.clone(), &Control::default());
            let Err(error) = result else {
                panic!("the server accepted a wrong password");
            };
            assert!(!format!("{error} {error:?}").contains(wrong), "{error:?}");
        }
    }
    let connection = server.connect();
    let session = connection.main();
    let error = try_run(session, Access::Read, "SELECT nothing FROM nowhere").unwrap_err();
    let output = format!("{connection:?} {session:?} {error:?} {error}");
    // The messages can contain an escaped form of the password.
    assert!(PASSWORD.contains("battery") && !output.contains("battery"));
    drop(connection);
    let log = LOG.0.lock().unwrap();
    // The library for TLS writes to the log, so the test sees all crates.
    assert!(log.contains("rustls"), "{log}");
    for password in [wrong, "battery"] {
        let line = log.lines().find(|line| line.contains(password));
        assert_eq!(line, None);
    }
}

pub fn the_certificate_is_checked(server: &TestServer) {
    let ca_file = Some(server.folder.path("ca.pem"));
    let verified = Tls::Verified { ca_file };
    let connection = open(server.with(|server| server.tls = verified.clone()));
    assert_eq!(value(connection.main(), "SELECT 1"), Value::Integer(1));
    // The certificate contains another name.
    let result = try_open(server.with(|server| {
        server.tls = verified;
        server.host = "127.0.0.1".to_owned();
    }));
    assert!(matches!(result, Err(Error::Tls(_))), "{result:?}");
    // macOS does not know the authority.
    let unknown = Tls::Verified { ca_file: None };
    let result = try_open(server.with(|server| server.tls = unknown));
    assert!(matches!(result, Err(Error::Tls(_))), "{result:?}");
}

pub fn a_startup_statement_runs_in_each_session(server: &TestServer) {
    let mut profile = server.profile.clone();
    profile.startup = vec!["CREATE TEMPORARY TABLE startup (a int)".to_owned()];
    let connection = open(profile.clone());
    let session = connection.open_session(&Control::default()).unwrap();
    for session in [connection.main(), &session] {
        assert_eq!(rows(session, "SELECT a FROM startup"), [] as [Row; 0]);
    }
    profile.startup = vec!["SELECT nothing FROM nowhere".to_owned()];
    let result = try_open(profile);
    assert!(matches!(result, Err(Error::Startup(_))), "{result:?}");
}

pub fn a_silent_server_does_not_block_forever(server: &TestServer) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let mut profile = server.with(|server| server.port = port);
    profile.connect_timeout = Duration::from_secs(1);
    let start = Instant::now();
    let result = try_open(profile.clone());
    assert!(matches!(result, Err(Error::Connect { .. })), "{result:?}");
    assert!(start.elapsed() < Duration::from_secs(3));

    profile.connect_timeout = Duration::from_secs(60);
    let control = Control::default();
    let canceler = canceled_after(&control, Duration::from_millis(200));
    let start = Instant::now();
    let result = Connection::open(profile.clone(), Password::none(), &control);
    canceler.join().unwrap();
    assert_eq!(result.map(drop), Err(Error::Canceled));
    assert!(start.elapsed() < Duration::from_secs(2));

    drop(listener);
    let result = try_open(profile);
    assert!(matches!(result, Err(Error::Connect { .. })), "{result:?}");
}

/// Returns the structure of a table with missing and equal values.
fn mixed_table(connection: &Connection, name: &str) -> TableStructure {
    let session = connection.main();
    write(
        session,
        &format!(
            "CREATE TABLE {name} (id int NOT NULL, part varchar(10) NOT NULL, a int, \
             b varchar(20), PRIMARY KEY (id, part))"
        ),
    );
    let values: Vec<String> = (0..60)
        .map(|n| {
            let a = match n % 4 {
                0 => "NULL".to_owned(),
                n => n.to_string(),
            };
            let b = match n % 5 {
                0 => "NULL".to_owned(),
                n => format!("'it''s {n}%'"),
            };
            format!("({}, 'p{}', {a}, {b})", n / 2, n % 2)
        })
        .collect();
    write(
        session,
        &format!("INSERT INTO {name} VALUES {}", values.join(", ")),
    );
    structure(connection, name)
}

pub fn structure(connection: &Connection, name: &str) -> TableStructure {
    let schema = match connection.engine() {
        Engine::MySql => crate::servers::DATABASE,
        Engine::PostgreSql => "public",
        Engine::Sqlite => "main",
        Engine::SqlServer => "dbo",
    };
    let table = TableName {
        schema: schema.to_owned(),
        name: name.to_owned(),
    };
    connection
        .main()
        .table(&table, &Control::default())
        .unwrap()
}

pub fn pages_contain_all_rows_in_order(server: &TestServer) {
    check_pages(&server.connect());
}

/// Compares the pages with the complete result for all orders.
pub fn check_pages(connection: &Connection) {
    let table = mixed_table(connection, "pages");
    let session = connection.main();
    let directions = [Direction::Ascending, Direction::Descending];
    let mut orders = vec![Vec::new()];
    for first in directions {
        orders.push(vec![("part".to_owned(), first)]);
        for second in directions {
            orders.push(vec![("a".to_owned(), first), ("b".to_owned(), second)]);
        }
    }
    for order in orders {
        let mut query = TableQuery {
            order,
            page_size: 1_000,
            ..TableQuery::default()
        };
        let read = |query: &TableQuery, position: Option<&Position>| {
            session.table_page(&table, query, position, &Control::default())
        };
        let complete = read(&query, None).unwrap();
        assert_eq!(complete.rows.len(), 60);
        assert_eq!(complete.next, None);
        query.page_size = 7;
        let mut all = Vec::new();
        let mut position = None;
        let mut pages = 0;
        loop {
            let page = read(&query, position.as_ref()).unwrap();
            if connection.engine() != Engine::SqlServer {
                assert!(!page.statement.contains("OFFSET"), "{}", page.statement);
            }
            all.extend(page.rows);
            pages += 1;
            position = page.next;
            if position.is_none() {
                break;
            }
        }
        assert_eq!(pages, 9);
        assert_eq!(all, complete.rows, "{:?}", query.order);
    }
    // A table without a primary key also has pages.
    write(session, "CREATE TABLE pages_without_key (a int)");
    write(
        session,
        "INSERT INTO pages_without_key VALUES (1), (2), (3)",
    );
    let table = structure(connection, "pages_without_key");
    let query = TableQuery {
        page_size: 2,
        order: vec![("a".to_owned(), Direction::Descending)],
        ..TableQuery::default()
    };
    let first = session
        .table_page(&table, &query, None, &Control::default())
        .unwrap();
    let second = session
        .table_page(&table, &query, first.next.as_ref(), &Control::default())
        .unwrap();
    assert_eq!(first.rows.len(), 2);
    assert_eq!(second.rows, [[Value::Integer(1)]]);
    assert_eq!(second.next, None);
}

pub fn random_edits_apply_and_revert(server: &TestServer) {
    changes::check_random_edits(&server.connect());
}

pub fn a_change_of_another_user_stops_the_edits(server: &TestServer) {
    changes::check_conflicts(&server.connect());
}

pub fn the_database_chooses_the_missing_values(server: &TestServer) {
    changes::check_missing_values(&server.connect());
}

pub fn a_new_key_names_the_changed_tables(server: &TestServer) {
    changes::check_new_keys(&server.connect());
}

pub fn equal_rows_of_two_databases_have_no_difference(server: &TestServer) {
    check_compare(&server.connect());
}

pub fn names_complete_from_the_structure(server: &TestServer) {
    check_suggestions(&server.connect());
}

pub fn a_file_keeps_the_values_of_a_table(server: &TestServer) {
    check_copy(&server.connect());
}

pub fn a_large_file_is_complete_or_has_no_effect(server: &TestServer) {
    check_large_files(&server.connect());
}

pub fn a_filter_finds_the_rows(server: &TestServer) {
    check_filter(&server.connect());
}

pub fn a_mistake_does_not_show_a_password(server: &TestServer) {
    check_mistakes(&server.connect());
}

/// Runs statements with a mistake near a password. The servers repeat a part of a statement.
pub fn check_mistakes(connection: &Connection) {
    let session = connection.main();
    for sql in [
        "ALTER USER 'a'@'%' IDENTFIED BY 'hunter2'",
        "ALTER USER a IDENTIFIED BU 'hunter''2' REQUIRE SSL",
        "ALTER USER a IDENTIFIED BY 'new hunter2' REPLCE 'old hunter2'",
        "ALTER ROLE a PASWORD 'hunter2'",
        "ALTER ROLE a SET PASWORD 'hunter2'",
        "ALTER ROLE a PASSWORD hunter2",
        "CREATE LOGIN a WITH PASSWORD 'hunter2'",
        "CREATE LOGIN a WITH PASWORD = N'hunter2'",
        "UPDATE missing SET pasword 'hunter2'",
        "ALTER ROLE a PASSWORD = 'hunter2",
        "ALTER USER a IDENTFIED BY 'a long password that a server cuts, because it is not \
         shorter than 80 characters: hunter2'",
    ] {
        let failed = try_run(session, Access::Write, sql).unwrap_err();
        let plan = session.explain(sql, &Control::default());
        for error in [Some(failed), plan.err()].into_iter().flatten() {
            let text = format!("{error} {error:?}");
            let is_hidden = !["hunter", "a long"].iter().any(|part| text.contains(part));
            assert!(is_hidden, "{sql}: {text}");
        }
    }
}

pub fn check_filter(connection: &Connection) {
    let table = mixed_table(connection, "filtered");
    let session = connection.main();
    let count = |conditions: Vec<(&str, Test)>, sql: Option<&str>| {
        let filter = Filter {
            conditions: conditions
                .into_iter()
                .map(|(column, test)| Condition {
                    column: column.to_owned(),
                    test,
                })
                .collect(),
            sql: sql.map(str::to_owned),
        };
        let query = TableQuery {
            filter: filter.clone(),
            ..TableQuery::default()
        };
        let control = Control::default();
        let count = session.count_rows(&table, &filter, &control).unwrap();
        let page = session.table_page(&table, &query, None, &control).unwrap();
        assert_eq!(count, page.rows.len() as u64);
        count
    };
    let compare = |comparison, value| Test::Compare(comparison, value);
    let text = |text: &str| text.to_owned();
    assert_eq!(count(Vec::new(), None), 60);
    assert_eq!(count(vec![("a", Test::IsNull)], None), 15);
    assert_eq!(
        count(vec![("a", compare(Comparison::Equal, Value::Null))], None),
        15
    );
    assert_eq!(count(vec![("a", Test::IsNotNull)], None), 45);
    let one = || Value::Integer(1);
    assert_eq!(
        count(vec![("a", compare(Comparison::Equal, one()))], None),
        15
    );
    assert_eq!(
        count(vec![("a", compare(Comparison::Greater, one()))], None),
        30
    );
    let b = Value::Text(text("it's 1%"));
    assert_eq!(count(vec![("b", compare(Comparison::Equal, b))], None), 12);
    assert_eq!(count(vec![("b", Test::Contains(text("1%")))], None), 12);
    assert_eq!(count(vec![("b", Test::Contains(text("1_")))], None), 0);
    assert_eq!(count(vec![("b", Test::StartsWith(text("it's")))], None), 48);
    assert_eq!(count(vec![("b", Test::EndsWith(text("4%")))], None), 12);
    assert_eq!(count(vec![("id", Test::StartsWith(text("2")))], None), 22);
    let conditions = vec![("a", Test::IsNotNull), ("part", Test::Contains(text("0")))];
    assert_eq!(count(conditions, Some("id < 10 -- the first rows")), 5);

    let filter = Filter {
        sql: Some("nothing = 1".to_owned()),
        ..Filter::default()
    };
    let result = session.count_rows(&table, &filter, &Control::default());
    assert!(matches!(result, Err(Error::Server(_))), "{result:?}");
}
