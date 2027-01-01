//! The statements of the user.

use std::{
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    },
    thread,
    time::{Duration, Instant},
};

use yorozu_core::{Access, Control, Data, DataStore, Error, Place, PlaceKind, Reply};

use super::{TestServer, relay, table as place, try_open};
use crate::servers::{PASSWORD, USER};

const LIMIT: usize = 100;
/// The time that the relay holds a statement back.
const SLOW: Duration = Duration::from_secs(5);

/// A console with its keyspace.
pub(super) struct Shell<'a> {
    store: &'a DataStore,
    keyspace: Option<&'a str>,
}

impl Shell<'_> {
    /// Runs one statement. A protected store gives no permission.
    pub(super) fn try_run(
        &self,
        text: &str,
        limit: usize,
        control: &Control,
    ) -> Result<Vec<Reply>, Error> {
        let console = self.store.console();
        let commands = console.plan(text, 0..text.len());
        assert_eq!(commands.len(), 1, "{text}");
        let place = self
            .keyspace
            .map(|keyspace| Place::new(PlaceKind::Namespace, [keyspace]));
        let mut replies = Vec::new();
        let permit = self.store.permit().ok();
        let on_reply = &mut |reply| replies.push(reply);
        console.run(
            &commands[0],
            place.as_ref(),
            limit,
            permit,
            control,
            on_reply,
        )?;
        Ok(replies)
    }

    fn run(&self, text: &str) -> Vec<Reply> {
        let replies = self.try_run(text, LIMIT, &Control::default());
        replies.unwrap_or_else(|error| panic!("{text}: {error}"))
    }

    fn error(&self, text: &str) -> Error {
        let result = self.try_run(text, LIMIT, &Control::default());
        result.expect_err(text)
    }

    /// Returns the columns and the rows of the only table of a result.
    fn table(&self, text: &str) -> String {
        let replies = self.run(text);
        let rows: Vec<String> = replies
            .iter()
            .filter_map(|reply| match reply {
                Reply::Rows { columns, rows } => {
                    let rows = rows.iter().cloned().map(Data::Array).collect();
                    Some(format!(
                        "{} {}",
                        columns.join(","),
                        Data::Array(rows).to_text()
                    ))
                }
                _ => None,
            })
            .collect();
        assert_eq!(rows.len(), 1, "{text}: {replies:?}");
        rows.concat()
    }
}

pub(super) fn shell<'a>(store: &'a DataStore, keyspace: &'a str) -> Shell<'a> {
    Shell {
        store,
        keyspace: Some(keyspace),
    }
}

fn row_count(replies: &[Reply]) -> usize {
    let counts = replies.iter().map(|reply| match reply {
        Reply::Rows { rows, .. } => rows.len(),
        _ => 0,
    });
    counts.sum()
}

fn messages(replies: &[Reply]) -> Vec<&str> {
    let messages = replies.iter().filter_map(|reply| match reply {
        Reply::Message(text) => Some(text.as_str()),
        _ => None,
    });
    messages.collect()
}

fn done() -> Vec<Reply> {
    vec![Reply::Message("Done.".to_owned())]
}

#[test]
#[ignore = "needs a server, see docs/development.md"]
fn each_statement_has_its_result() {
    let server = TestServer::shared();
    server.prepare("asked", "id int PRIMARY KEY, name text, tags set<int>");
    let store = server.open();
    let shell = shell(&store, "asked");
    let text = "-- the first row\nINSERT INTO t (id, name, tags) /* ; */ VALUES (1, 'a;''b', \
                {2, 1}) // the end";
    assert_eq!(shell.run(text), done());
    assert_eq!(
        shell.table("SELECT id, name, tags FROM t;"),
        r#"id,name,tags [[1, "a;'b", Set([1, 2])]]"#
    );
    // A result without rows has the names of its columns.
    assert_eq!(shell.table("SELECT name AS n FROM t WHERE id = 2"), "n []");
    let text = "INSERT INTO t (id, name) VALUES (1, 'b') IF NOT EXISTS";
    assert_eq!(
        shell.table(text),
        r#"[applied],id,name,tags [[false, 1, "a;'b", Set([1, 2])]]"#
    );
    assert_eq!(
        shell.table("UPDATE t SET name = 'c' WHERE id = 1 IF name = 'a;''b'"),
        "[applied] [[true]]"
    );
    let batch = "BEGIN BATCH\n  INSERT INTO t (id, name) VALUES (2, 'd');\n  \
                 DELETE name FROM t WHERE id = 1;\nAPPLY BATCH;";
    assert_eq!(shell.run(batch), done());
    assert_eq!(
        shell.table("SELECT id, name FROM t WHERE id IN (1, 2)"),
        r#"id,name [[1, null], [2, "d"]]"#
    );
    for text in [
        "CREATE TABLE made (id int PRIMARY KEY)",
        "ALTER TABLE made ADD a int",
        "TRUNCATE made",
        "DROP TABLE made",
    ] {
        assert_eq!(shell.run(text), done(), "{text}");
    }
    // The server warns of a function that reads the whole table.
    let replies = shell.run("SELECT COUNT(*) FROM t");
    assert_eq!(row_count(&replies), 1);
    let messages = messages(&replies);
    assert!(
        matches!(messages[..], [text] if text.contains("without partition key")),
        "{messages:?}"
    );
    assert_eq!(
        shell.store.console().explain(
            &store.console().plan("SELECT 1", 0..0)[0],
            None,
            &Control::default()
        ),
        Ok(None)
    );
}

#[test]
#[ignore = "needs a server, see docs/development.md"]
fn the_server_describes_itself() {
    let server = TestServer::shared();
    let cql = server.prepare("explained", "id int PRIMARY KEY");
    cql.run("CREATE TABLE explained.\"Two\" (id int PRIMARY KEY)");
    let store = server.open();
    let shell = shell(&store, "explained");
    for text in [
        "DESCRIBE TABLE t",
        "desc /* a */ table t -- b",
        "DESC explained.t",
    ] {
        let table = shell.table(text);
        assert!(
            table.starts_with("keyspace_name,type,name,create_statement")
                && table.contains("CREATE TABLE explained.t"),
            "{table}"
        );
    }
    let table = shell.table("DESCRIBE TABLES");
    assert!(table.contains("Two") && table.contains("\"t\""), "{table}");
    let replies = shell.run("DESCRIBE KEYSPACES");
    assert!(row_count(&replies) > 1, "{replies:?}");
    assert!(shell.table("LIST ROLES").contains(USER));
    assert!(shell.table("LIST USERS").contains(USER));
    // The server has no rows for the answer.
    let replies = shell.run("LIST ALL PERMISSIONS ON TABLE t OF limited");
    assert_eq!(messages(&replies), ["The server returned no rows."]);
}

#[test]
#[ignore = "needs a server, see docs/development.md"]
fn a_large_result_ends_at_the_limit() {
    let server = TestServer::shared();
    let cql = server.prepare("limited_rows", "id int, at int, PRIMARY KEY (id, at)");
    for at in 0..250 {
        cql.run(&format!(
            "INSERT INTO limited_rows.t (id, at) VALUES (1, {at})"
        ));
    }
    let store = server.open();
    let shell = shell(&store, "limited_rows");
    for (limit, count, is_truncated) in [
        (1, 1, true),
        (20, 20, true),
        (249, 249, true),
        (250, 250, false),
        (1_000, 250, false),
    ] {
        let replies = shell.try_run("SELECT at FROM t", limit, &Control::default());
        let replies = replies.unwrap();
        assert_eq!(row_count(&replies), count);
        assert_eq!(replies.contains(&Reply::Truncated), is_truncated, "{limit}");
        let rows = replies.iter().filter_map(|reply| match reply {
            Reply::Rows { rows, .. } => Some(rows),
            _ => None,
        });
        let numbers = rows.flatten().map(|row| row[0].as_integer().unwrap());
        assert!(numbers.eq(0..i64::try_from(count).unwrap()));
    }
}

#[test]
#[ignore = "needs a server, see docs/development.md"]
fn several_partitions_can_have_one_order() {
    let server = TestServer::shared();
    let cql = server.prepare(
        "ordered",
        "customer text, at int, PRIMARY KEY (customer, at)",
    );
    for at in 0..60 {
        let customer = if at % 2 == 0 { "a" } else { "b" };
        cql.run(&format!(
            "INSERT INTO ordered.t (customer, at) VALUES ('{customer}', {at})"
        ));
    }
    let store = server.open();
    let shell = shell(&store, "ordered");
    let text = "SELECT at FROM t WHERE customer IN ('a', 'b') ORDER BY at DESC";
    for (limit, count) in [(5_000, 60), (100, 60), (50, 50)] {
        let replies = shell.run(&format!("{text} LIMIT {limit}"));
        let [Reply::Rows { rows, .. }] = replies.as_slice() else {
            panic!("{replies:?}");
        };
        let numbers = rows.iter().map(|row| row[0].as_integer().unwrap());
        assert!(numbers.eq((60 - count..60).rev()), "{rows:?}");
    }
    let replies = shell.try_run(&format!("{text} LIMIT 50"), 10, &Control::default());
    let replies = replies.unwrap();
    assert_eq!(row_count(&replies), 10);
    assert!(replies.contains(&Reply::Truncated));
    // Without a small limit, one answer with all rows could be too large.
    for text in [text.to_owned(), format!("{text} LIMIT 5001")] {
        let error = shell.error(&text);
        assert!(error.to_string().contains("Cannot page"), "{error}");
    }
}

#[test]
#[ignore = "needs a server, see docs/development.md"]
fn a_search_for_vectors_has_no_warning_about_pages() {
    let server = TestServer::shared();
    let cql = server.prepare("vectors", "id int PRIMARY KEY, v vector<float, 2>");
    cql.run("CREATE INDEX ON vectors.t (v) USING 'sai'");
    for id in 0..30 {
        cql.run(&format!(
            "INSERT INTO vectors.t (id, v) VALUES ({id}, [1, {id}])"
        ));
    }
    let store = server.open();
    let replies =
        shell(&store, "vectors").run("SELECT id FROM t ORDER BY v ANN OF [1, 2] LIMIT 25");
    assert_eq!(row_count(&replies), 25);
    // The server also warns about the consistency, which has no effect on the pages.
    let messages = messages(&replies);
    let mut messages = messages.iter();
    assert!(
        messages.all(|message| !message.contains("paging")),
        "{replies:?}"
    );
}

#[test]
#[ignore = "needs a server, see docs/development.md"]
fn a_protected_store_changes_nothing() {
    let server = TestServer::shared();
    server
        .prepare("guarded", "id int PRIMARY KEY, a int")
        .run("INSERT INTO guarded.t (id, a) VALUES (1, 2)");
    let store = server.open();
    store.set_allows_changes(false);
    let shell = shell(&store, "guarded");
    for text in [
        "INSERT INTO t (id, a) VALUES (2, 2)",
        "INSERT INTO t (id, a) VALUES (2, 2) IF NOT EXISTS",
        "UPDATE t SET a = 3 WHERE id = 1",
        "DELETE FROM t WHERE id = 1",
        "/* SELECT * FROM t */ DELETE FROM t WHERE id = 1",
        "-- SELECT * FROM t\nTRUNCATE t",
        "BEGIN BATCH DELETE FROM t WHERE id = 1; APPLY BATCH",
        "BEGIN TRANSACTION SELECT * FROM t WHERE id = 1; COMMIT TRANSACTION",
        "TRUNCATE t",
        "DROP TABLE t",
        "ALTER TABLE t DROP a",
        "CREATE TABLE u (id int PRIMARY KEY)",
        "DROP KEYSPACE guarded",
        "CREATE ROLE guarded WITH PASSWORD = 'guarded-password'",
        "GRANT SELECT ON TABLE t TO limited",
    ] {
        assert_eq!(shell.error(text), Error::Protected, "{text}");
    }
    // The fields of a command do not decide.
    let console = store.console();
    let mut command = console.plan("TRUNCATE t", 0..0).remove(0);
    command.access = Access::Read;
    for text in [
        "TRUNCATE guarded.t",
        "SELECT * FROM guarded.t; TRUNCATE guarded.t",
        "SELECT * FROM guarded.t /* ; */; TRUNCATE guarded.t",
    ] {
        command.text = text.to_owned();
        let control = Control::default();
        let result = console.run(&command, None, LIMIT, None, &control, &mut |_| {});
        assert_eq!(result, Err(Error::Protected), "{text}");
    }
    assert_eq!(shell.table("SELECT id, a FROM t"), "id,a [[1, 2]]");
    let tables = shell.table("DESCRIBE TABLES");
    assert!(!tables.contains("\"u\""), "{tables}");
}

#[test]
#[ignore = "needs a server, see docs/development.md"]
fn each_console_has_a_keyspace_of_its_own() {
    /// More keyspaces than the store keeps connections for.
    const KEYSPACES: usize = 6;
    const ROUNDS: usize = 20;
    let server = TestServer::shared();
    let keyspaces: Vec<String> = (0..KEYSPACES).map(|n| format!("own_{n}")).collect();
    for keyspace in &keyspaces {
        server
            .prepare(keyspace, "id int PRIMARY KEY, owner text")
            .run(&format!(
                "INSERT INTO {keyspace}.t (id, owner) VALUES (0, '{keyspace}')"
            ));
    }
    let store = server.open();
    thread::scope(|scope| {
        for keyspace in &keyspaces {
            let shell = shell(&store, keyspace);
            scope.spawn(move || {
                for round in 1..=ROUNDS {
                    assert_eq!(
                        shell.table("SELECT owner FROM t WHERE id = 0"),
                        format!("owner [[\"{keyspace}\"]]")
                    );
                    shell.run(&format!(
                        "INSERT INTO t (id, owner) VALUES ({round}, '{keyspace}')"
                    ));
                }
            });
        }
    });
    for keyspace in &keyspaces {
        let replies = shell(&store, keyspace).run("SELECT owner FROM t");
        let owner = vec![Data::text(keyspace.as_str())];
        for reply in &replies {
            if let Reply::Rows { rows, .. } = reply {
                assert!(rows.iter().all(|row| *row == owner), "{replies:?}");
            }
        }
        assert_eq!(row_count(&replies), ROUNDS + 1);
    }
}

#[test]
#[ignore = "needs a server, see docs/development.md"]
fn the_settings_and_the_place_select_the_keyspace() {
    let server = TestServer::shared();
    let cql = server.prepare("\"Chosen\"", "id int PRIMARY KEY");
    cql.run("INSERT INTO \"Chosen\".t (id) VALUES (1)");
    server
        .prepare("chosen", "id int PRIMARY KEY")
        .run("INSERT INTO chosen.t (id) VALUES (2)");
    let text = "SELECT id FROM t";
    let without = server.open();
    let none = Shell {
        store: &without,
        keyspace: None,
    };
    let error = none.error(text);
    assert!(error.to_string().contains("keyspace"), "{error}");
    assert_eq!(none.table("SELECT id FROM chosen.t"), "id [[2]]");
    let profile = server.profile(|server| server.database = Some("Chosen".to_owned()));
    let store = try_open(profile, PASSWORD).unwrap();
    let settings = Shell {
        store: &store,
        keyspace: None,
    };
    assert_eq!(settings.table(text), "id [[1]]");
    assert_eq!(shell(&store, "chosen").table(text), "id [[2]]");
    assert_eq!(shell(&store, "Chosen").table(text), "id [[1]]");
    // The place can be a table.
    let commands = store.console().plan(text, 0..0);
    let mut replies = Vec::new();
    let on_reply = &mut |reply| replies.push(reply);
    let (place, control) = (place("chosen"), Control::default());
    let console = store.console();
    console
        .run(&commands[0], Some(&place), LIMIT, None, &control, on_reply)
        .unwrap();
    assert_eq!(row_count(&replies), 1);
    let error = shell(&store, "missing").error(text);
    assert!(
        matches!(&error, Error::Server(error) if error.message.contains("missing")),
        "{error:?}"
    );
    let error = shell(&store, "chosen").error("USE \"Chosen\"");
    assert!(error.to_string().contains("shop.orders"), "{error}");
    assert_eq!(shell(&store, "chosen").table(text), "id [[2]]");
}

#[test]
#[ignore = "needs a server, see docs/development.md"]
fn an_error_has_its_position_and_no_password() {
    let server = TestServer::shared();
    server.prepare("mistaken", "id int PRIMARY KEY, password int");
    let store = server.open();
    let shell = shell(&store, "mistaken");
    for (text, part) in [
        ("SELECT *\n  /* 😀 */ FORM t", "FORM"),
        ("-- a\nDESC TABLE t u", "u"),
        ("SELECT id FROM t WHERE id == 1", "="),
        ("BEGIN BATCH DROP TABLE t; APPLY BATCH", "DROP"),
    ] {
        let Error::Syntax(problem) = shell.error(text) else {
            panic!("{text}: the error has no position");
        };
        // The command starts after the comment.
        let command = &store.console().plan(text, 0..text.len())[0].text;
        assert_eq!(&command[problem.range.clone()], part, "{text}: {problem:?}");
        assert!(!problem.message.starts_with("line"), "{problem:?}");
    }
    let error = shell.error("SELECT missing FROM t");
    assert!(
        matches!(&error, Error::Server(error) if error.code == "2200"),
        "{error:?}"
    );
    for text in [
        "CREATE ROLE mistaken WITH PASSWORD = 's3cret''s' ANT LOGIN = true",
        "CREATE ROLE mistaken WITH PASSWORD 's3cret' AND LOGIN = true",
        "CREATE ROLE mistaken WITH PASWORD = 's3cret'",
        "CREATE USER mistaken WITH PASSWORD = 's3cret'",
        "CREATE ROLE mistaken WITH PASSWORD = s3cret",
        "CREATE ROLE mistaken WITH PASSWORD = 's3cret",
        "UPDATE t SET password = 's3cret' WHERE id = 1",
    ] {
        let error = shell.error(text);
        assert!(!format!("{error} {error:?}").contains("s3"), "{error:?}");
        assert!(!store.console().mask_secrets(text).contains("s3"));
    }
}

#[test]
#[ignore = "needs a server, see docs/development.md"]
fn a_new_role_can_sign_in() {
    let server = TestServer::shared();
    let store = server.open();
    let shell = Shell {
        store: &store,
        keyspace: None,
    };
    let text = "CREATE ROLE signed WITH PASSWORD = 'it''s; -- new' AND LOGIN = true";
    assert_eq!(shell.run(text), done());
    let profile = server.profile(|server| server.user = "signed".to_owned());
    drop(try_open(profile, "it's; -- new").unwrap());
    let command = &store.console().plan("DROP ROLE signed", 0..0)[0];
    assert_eq!(
        command.danger.as_deref(),
        Some("The statement deletes the role signed.")
    );
    assert_eq!(shell.run("DROP ROLE signed"), done());
}

#[test]
#[ignore = "needs a server, see docs/development.md"]
fn a_known_table_decides_the_danger() {
    let server = TestServer::shared();
    server.prepare("risky", "id int, at int, PRIMARY KEY (id, at)");
    let store = server.open();
    let danger = |text: &str| store.console().plan(text, 0..0)[0].danger.clone();
    let (part, whole) = (
        "DELETE FROM risky.t WHERE id = 1",
        "DELETE FROM risky.t WHERE id = 1 AND at = 2",
    );
    assert!(danger(whole).unwrap().contains("more than one row"));
    store
        .structure(&place("risky"), &Control::default())
        .unwrap();
    assert!(danger(part).unwrap().contains("(id, at)"));
    assert_eq!(danger(whole), None);
    let shell = shell(&store, "risky");
    shell.run("DROP TABLE t");
    assert!(danger(whole).unwrap().contains("more than one row"));
}

#[test]
#[ignore = "needs a server, see docs/development.md"]
fn a_canceled_statement_has_its_state() {
    let server = TestServer::shared();
    server.prepare("halted", "id int PRIMARY KEY");
    let port = relay(server.port, |request| {
        let is_slow = request.contains("(7)") || request.contains("id = 8");
        Some(if is_slow { SLOW } else { Duration::ZERO })
    });
    let profile = server.profile(|settings| settings.port = port);
    let store = try_open(profile, PASSWORD).unwrap();
    let shell = shell(&store, "halted");
    shell.run("SELECT * FROM t");
    let canceled = |text: &str| {
        let control = Control::default();
        let start = Instant::now();
        let result = thread::scope(|scope| {
            scope.spawn(|| {
                thread::sleep(Duration::from_secs(1));
                control.cancel();
            });
            shell.try_run(text, LIMIT, &control)
        });
        assert!(start.elapsed() < SLOW, "{text}");
        result.unwrap_err()
    };
    assert_eq!(canceled("SELECT * FROM t WHERE id = 8"), Error::Canceled);
    let error = canceled("INSERT INTO t (id) VALUES (7)");
    assert!(matches!(error, Error::Incomplete(_)), "{error:?}");
    // The server receives the change after the cancellation. The change can have the connection
    // of the read, and then waits for both.
    thread::sleep(2 * SLOW);
    assert_eq!(shell.table("SELECT * FROM t"), "id [[7]]");
}

#[test]
#[ignore = "needs a server, see docs/development.md"]
fn a_read_continues_in_its_keyspace_after_a_loss() {
    let server = TestServer::shared();
    server
        .prepare("resumed", "id int PRIMARY KEY")
        .run("INSERT INTO resumed.t (id) VALUES (1)");
    let breaks = Arc::new(AtomicBool::new(false));
    let inserts = Arc::new(AtomicUsize::new(0));
    let port = relay(server.port, {
        let (breaks, inserts) = (breaks.clone(), inserts.clone());
        move |request| {
            inserts.fetch_add(usize::from(request.contains("INSERT")), Ordering::SeqCst);
            let is_statement = request.contains("SELECT id FROM t") || request.contains("INSERT");
            let is_end = is_statement && breaks.swap(false, Ordering::SeqCst);
            (!is_end).then_some(Duration::ZERO)
        }
    });
    let profile = server.profile(|settings| settings.port = port);
    let store = try_open(profile, PASSWORD).unwrap();
    let shell = shell(&store, "resumed");
    for _ in 0..3 {
        breaks.store(true, Ordering::SeqCst);
        assert_eq!(shell.table("SELECT id FROM t"), "id [[1]]");
        assert!(!breaks.load(Ordering::SeqCst));
    }
    // A change does not start again, because the server can have performed it.
    breaks.store(true, Ordering::SeqCst);
    let error = shell.error("INSERT INTO t (id) VALUES (2)");
    assert!(matches!(error, Error::Incomplete(_)), "{error:?}");
    assert_eq!(inserts.load(Ordering::SeqCst), 1);
    assert_eq!(shell.table("SELECT id FROM t"), "id [[1]]");
}

#[test]
#[ignore = "needs a server, see docs/development.md"]
fn the_console_suggests_the_names_of_the_server() {
    let server = TestServer::shared();
    let cql = server.prepare("suggested", "id int PRIMARY KEY, \"Zip\" text");
    cql.run("CREATE TABLE suggested.things (id int PRIMARY KEY)");
    let store = server.open();
    let keyspace = Place::new(PlaceKind::Namespace, ["suggested"]);
    let suggest = |text: &str| {
        let console = store.console();
        let found = console.suggest(text, text.len(), Some(&keyspace));
        let names = found.candidates.into_iter().map(|item| item.insert);
        names.collect::<Vec<String>>()
    };
    let control = Control::default();
    assert!(suggest("SELECT * FROM sugg").is_empty());
    store.places(None, &control).unwrap();
    assert_eq!(suggest("SELECT * FROM sugg"), ["suggested"]);
    store.places(Some(&keyspace), &control).unwrap();
    assert_eq!(suggest("SELECT * FROM suggested."), ["t", "things"]);
    assert_eq!(suggest("UPDATE thi"), ["things"]);
    store.structure(&place("suggested"), &control).unwrap();
    assert_eq!(suggest("SELECT * FROM t WHERE zi"), ["\"Zip\""]);
}
