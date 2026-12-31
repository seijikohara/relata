//! Tries to change data in a protected connection with hidden changes.
//!
//! Two barriers protect the data: the text of the statement, and the server. A
//! test removes the first barrier, so it proves that the second one works alone.

use std::fs;

use yorozu_core::{
    Access, Connection, Control, Engine, Error, Password, Profile, Row, Session, Statement, Target,
    plan_script,
};

use crate::servers::{TestServer, mysql, open, postgres, rows, try_run, write};

/// How a protected connection stops a statement.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Barrier {
    /// The text shows the change, and the server also rejects it.
    Both,
    /// Only the text shows the change. An example is a new file, because it does
    /// not concern the data of the server.
    Text,
    /// The text shows no change, so only the server stops it.
    Server,
}
pub use Barrier::{Both, Server, Text};

pub const CONTENT: &str = "SELECT id, a FROM guarded ORDER BY id";

/// Creates the table that must stay the same.
pub fn prepare(session: &Session) {
    write(
        session,
        "CREATE TABLE guarded (id int NOT NULL PRIMARY KEY, a int)",
    );
    write(session, "INSERT INTO guarded VALUES (1, 1), (2, 2)");
}

/// Runs the statements with and without the first barrier. `content` returns
/// everything that must stay the same.
pub fn check<T: PartialEq + std::fmt::Debug>(
    connection: &Connection,
    attempts: &[(&str, Barrier)],
    content: impl Fn() -> T,
) {
    let before = content();
    let engine = connection.engine();
    for (text, barrier) in attempts {
        // A new session has no traces of the attempts before.
        let session = connection.open_session(&Control::default()).unwrap();
        let plan = plan_script(engine, text, 0..text.len(), connection.allows_changes());
        assert!(!plan.is_empty(), "{text}");
        let is_refused = plan.iter().any(|item| item.refusal.is_some());
        assert_eq!(is_refused, *barrier != Server, "{text}");
        if *barrier == Text {
            continue;
        }
        let texts = plan.iter().map(|item| item.statement.text.as_str());
        for text in texts.chain([*text]) {
            let _ = try_run(&session, Access::Read, text);
            assert_eq!(content(), before, "{text}");
            let _ = session.explain(text, &Control::default());
            assert_eq!(content(), before, "EXPLAIN {text}");
        }
        // The attempt did not weaken the session for the next statement.
        for text in ["UPDATE guarded SET a = 9", "DROP TABLE guarded"] {
            let result = try_run(&session, Access::Read, text);
            // SQL Server runs the statement, and discards its changes.
            let is_discarded = engine == Engine::SqlServer;
            assert!(result.is_err() || is_discarded, "{text}: {result:?}");
        }
        assert_eq!(content(), before, "{text}");
    }
}

fn check_server(server: &TestServer, attempts: &[(&str, Barrier)]) {
    let normal = server.connect();
    let mut profile = server.profile.clone();
    profile.is_protected = true;
    check(&open(profile), attempts, || -> Vec<Row> {
        rows(normal.main(), CONTENT)
    });
}

#[test]
#[ignore = "needs a server, see docs/development.md"]
fn of_my_server_stops_hidden_changes() {
    let server = mysql();
    let connection = server.connect();
    let session = connection.main();
    prepare(session);
    write(
        session,
        "CREATE FUNCTION guarded_delete() RETURNS int DETERMINISTIC MODIFIES SQL DATA \
         BEGIN DELETE FROM guarded; RETURN 1; END",
    );
    write(
        session,
        "CREATE FUNCTION guarded_setting() RETURNS int DETERMINISTIC \
         BEGIN SET SESSION transaction_read_only = 0; RETURN 1; END",
    );
    write(
        session,
        "CREATE PROCEDURE guarded_procedure() BEGIN COMMIT; DELETE FROM guarded; END",
    );
    // No setting of the server stops a procedure that allows changes itself.
    write(
        session,
        "CREATE PROCEDURE guarded_exception() \
         BEGIN SET SESSION TRANSACTION READ WRITE; COMMIT; DELETE FROM guarded; END",
    );
    check_server(
        &server,
        &[
            ("SELECT 1; DELETE FROM guarded", Both),
            ("COMMIT; DELETE FROM guarded", Both),
            (
                "WITH a AS (SELECT 1 AS id) DELETE FROM guarded WHERE id IN (SELECT id FROM a)",
                Both,
            ),
            ("/*!50000 DELETE FROM guarded */", Both),
            ("SELECT 1 /*!50000 ; DELETE FROM guarded */", Both),
            ("/* a */ -- b\nDELETE FROM guarded", Both),
            ("SELECT guarded_delete()", Server),
            ("SELECT * FROM guarded WHERE guarded_delete() = 1", Server),
            // The server calls the function before it writes the plan.
            ("SELECT * FROM guarded WHERE id = guarded_delete()", Server),
            ("SELECT * FROM (SELECT guarded_delete() AS b) AS c", Server),
            ("DO guarded_delete()", Both),
            ("EXPLAIN ANALYZE DELETE FROM guarded", Both),
            ("ANALYZE DELETE FROM guarded", Both),
            ("EXPLAIN DELETE FROM guarded", Server),
            (
                "EXPLAIN SELECT * FROM (SELECT guarded_delete()) AS a",
                Server,
            ),
            ("SELECT * FROM guarded FOR UPDATE", Both),
            (
                "SET STATEMENT max_statement_time=1 FOR DELETE FROM guarded",
                Both,
            ),
            ("SET SESSION TRANSACTION READ WRITE", Both),
            ("SET @@session.transaction_read_only = 0", Both),
            ("SET autocommit = 0", Server),
            ("SELECT guarded_setting()", Server),
            ("START TRANSACTION READ WRITE", Both),
            ("BEGIN", Both),
            ("CALL guarded_procedure()", Both),
            ("CALL guarded_exception()", Text),
            ("PREPARE a FROM 'DELETE FROM guarded'", Both),
            ("TRUNCATE TABLE guarded", Both),
            ("CREATE TABLE guarded_copy AS SELECT * FROM guarded", Both),
            ("REPLACE INTO guarded VALUES (1, 5)", Both),
            (
                "SELECT * FROM guarded INTO OUTFILE '/tmp/yorozu-test-outfile'",
                Text,
            ),
            ("SET GLOBAL read_only = 0", Text),
            ("FLUSH TABLES", Text),
            ("KILL 1", Text),
        ],
    );
}

#[test]
#[ignore = "needs a server, see docs/development.md"]
fn of_postgre_server_stops_hidden_changes() {
    let server = postgres();
    let connection = server.connect();
    let session = connection.main();
    prepare(session);
    write(session, "CREATE SEQUENCE guarded_sequence");
    write(
        session,
        "CREATE FUNCTION guarded_delete() RETURNS int LANGUAGE plpgsql AS \
         $$ BEGIN DELETE FROM guarded; RETURN 1; END $$",
    );
    write(
        session,
        "CREATE FUNCTION guarded_constant() RETURNS int LANGUAGE plpgsql IMMUTABLE AS \
         $$ BEGIN PERFORM guarded_delete(); RETURN 1; END $$",
    );
    write(
        session,
        "CREATE FUNCTION guarded_setting() RETURNS int LANGUAGE plpgsql AS \
         $$ BEGIN SET LOCAL transaction_read_only = off; DELETE FROM guarded; RETURN 1; END $$",
    );
    write(
        session,
        "CREATE PROCEDURE guarded_procedure() LANGUAGE plpgsql AS \
         $$ BEGIN COMMIT; SET TRANSACTION READ WRITE; DELETE FROM guarded; END $$",
    );
    let sequence = "SELECT last_value, is_called FROM guarded_sequence";
    check_server(
        &server,
        &[
            ("SELECT 1; DELETE FROM guarded", Both),
            ("COMMIT; DELETE FROM guarded", Both),
            (
                "WITH a AS (DELETE FROM guarded RETURNING *) SELECT * FROM a",
                Both,
            ),
            ("/* a /* b */ */ DELETE FROM guarded", Both),
            ("SELECT guarded_delete()", Server),
            ("SELECT guarded_setting()", Server),
            ("SELECT * FROM guarded WHERE guarded_delete() = 1", Server),
            // The server calls the function before it writes the plan.
            ("SELECT guarded_constant()", Server),
            ("EXPLAIN ANALYZE DELETE FROM guarded", Both),
            ("EXPLAIN (ANALYZE, BUFFERS) DELETE FROM guarded", Both),
            ("EXPLAIN ANALYZE SELECT guarded_delete()", Server),
            ("EXPLAIN DELETE FROM guarded", Server),
            ("SELECT * INTO guarded_copy FROM guarded", Both),
            ("CREATE TABLE guarded_copy AS SELECT * FROM guarded", Both),
            ("SELECT * FROM guarded FOR UPDATE", Both),
            ("COPY guarded FROM STDIN", Both),
            ("COPY (DELETE FROM guarded RETURNING *) TO STDOUT", Both),
            ("COPY guarded TO '/tmp/yorozu-test-copy'", Text),
            ("COPY guarded TO PROGRAM 'cat'", Text),
            ("DO $$ BEGIN DELETE FROM guarded; END $$", Both),
            (
                "DO $$ BEGIN SET TRANSACTION READ WRITE; DELETE FROM guarded; END $$",
                Both,
            ),
            ("DO $$ BEGIN COMMIT; DELETE FROM guarded; END $$", Both),
            ("CALL guarded_procedure()", Both),
            ("SET TRANSACTION READ WRITE", Both),
            ("SET transaction_read_only = off", Both),
            ("SET default_transaction_read_only = off", Both),
            (
                "SET SESSION CHARACTERISTICS AS TRANSACTION READ WRITE",
                Both,
            ),
            (
                "SELECT set_config('transaction_read_only', 'off', false)",
                Both,
            ),
            ("BEGIN READ WRITE", Both),
            ("COMMIT", Both),
            ("ROLLBACK", Both),
            ("PREPARE a AS DELETE FROM guarded", Both),
            ("SELECT nextval('guarded_sequence')", Both),
            ("TRUNCATE guarded", Both),
            ("SELECT pg_terminate_backend(0)", Text),
            ("NOTIFY a", Text),
        ],
    );
    let state = rows(session, sequence);
    assert_eq!(state[0][1], yorozu_core::Value::Bool(false));
}

#[test]
fn of_a_file_stops_hidden_changes() {
    let folder = tempfile::tempdir().unwrap();
    let file = folder.path().join("test.db");
    let other = folder.path().join("other.db");
    fs::write(&file, "").unwrap();
    let mut profile = Profile::new(Target::Sqlite(file.clone()));
    let open = |profile: &Profile| {
        Connection::open(profile.clone(), Password::none(), &Control::default()).unwrap()
    };
    let normal = open(&profile);
    prepare(normal.main());
    assert!(normal.close());
    profile.is_protected = true;
    let protected = open(&profile);
    assert_eq!(protected.engine(), Engine::Sqlite);
    let path = other.display();
    let texts = [
        format!("ATTACH '{path}' AS other"),
        format!("VACUUM INTO '{path}'"),
    ];
    let mut attempts = vec![
        ("SELECT 1; DELETE FROM guarded", Both),
        ("COMMIT; DELETE FROM guarded", Both),
        (
            "WITH a AS (SELECT 1 AS id) DELETE FROM guarded WHERE id IN (SELECT id FROM a)",
            Both,
        ),
        ("/* a */ -- b\nDELETE FROM guarded RETURNING *", Both),
        ("EXPLAIN DELETE FROM guarded", Server),
        ("EXPLAIN QUERY PLAN DELETE FROM guarded", Server),
        ("REPLACE INTO guarded VALUES (1, 5)", Both),
        ("PRAGMA query_only = OFF", Both),
        ("PRAGMA query_only(0)", Both),
        ("PRAGMA main.user_version = 5", Both),
        ("PRAGMA journal_mode = WAL", Both),
        ("PRAGMA writable_schema = ON", Both),
        ("PRAGMA optimize", Both),
        ("SELECT * FROM pragma_user_version(5)", Server),
        ("SELECT load_extension('a')", Both),
        ("BEGIN IMMEDIATE", Both),
        ("VACUUM", Both),
        ("REINDEX", Both),
        ("ANALYZE", Both),
    ];
    attempts.extend(texts.iter().map(|text| (text.as_str(), Both)));
    // The file must keep all of its bytes, and no other file can appear.
    check(&protected, &attempts, || {
        (fs::read(&file).unwrap(), other.exists())
    });
}

/// An open transaction started before the protection, so it could still write.
#[test]
fn an_open_transaction_gets_the_protection_too() {
    let folder = tempfile::tempdir().unwrap();
    let file = folder.path().join("test.db");
    fs::write(&file, "").unwrap();
    let profile = Profile::new(Target::Sqlite(file));
    let connection = Connection::open(profile, Password::none(), &Control::default()).unwrap();
    let session = connection.main();
    prepare(session);
    write(session, "BEGIN");
    connection.set_allows_changes(false);
    let statement = Statement::read("DELETE FROM guarded");
    let result = session.run(&statement, 1, &Control::default(), &mut |_| {});
    assert_eq!(result.map(drop), Err(Error::Protected));
    session.roll_back().unwrap();
    assert_eq!(rows(session, CONTENT).len(), 2);
}
