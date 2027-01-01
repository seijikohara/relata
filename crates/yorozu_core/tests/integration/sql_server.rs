//! Tests with a SQL Server that already runs. They create and delete their own
//! databases.

use std::{
    env, thread,
    time::{Duration, Instant},
};

use yorozu_core::{
    Access, Connection, Control, Error, Event, Object, Password, Profile, RelationKind, Server,
    Session, Statement, TableName, TableStructure, Target, Tls, Value,
};

use crate::{
    changes::{check_conflicts, check_missing_values, check_new_keys, check_random_edits},
    compare::check_compare,
    exchange::{check_copy, check_large_files},
    protection::{Both, CONTENT, Server as ServerOnly, Text, check, prepare},
    servers::{change, create_numbers, events, rows, rows_of, try_run, value, write},
    shared::{check_filter, check_mistakes, check_pages},
    suggest::check_suggestions,
};

fn variable(name: &str) -> String {
    env::var(name).unwrap_or_else(|_| panic!("Set {name}. See docs/development.md."))
}

/// A database for one test.
struct Database {
    name: String,
    profile: Profile,
}

impl Database {
    fn create(name: &str) -> Self {
        let database = Self {
            name: format!("yorozu_test_{name}"),
            profile: Profile::new(Target::SqlServer(Server {
                host: variable("YOROZU_TEST_SQL_SERVER_HOST"),
                port: variable("YOROZU_TEST_SQL_SERVER_PORT").parse().unwrap(),
                user: variable("YOROZU_TEST_SQL_SERVER_USER"),
                database: None,
                tls: Tls::Unverified,
                tunnel: None,
            })),
        };
        database.drop_database();
        let master = connect(database.profile.clone());
        write(master.main(), &format!("CREATE DATABASE {}", database.name));
        database
    }

    fn connect(&self) -> Connection {
        self.connect_with(|_| {})
    }

    fn connect_with(&self, change: impl FnOnce(&mut Profile)) -> Connection {
        let mut profile = self.profile.clone();
        if let Target::SqlServer(server) = &mut profile.target {
            server.database = Some(self.name.clone());
        }
        change(&mut profile);
        connect(profile)
    }

    fn drop_database(&self) {
        let master = connect(self.profile.clone());
        let name = &self.name;
        write(
            master.main(),
            &format!(
                "IF DB_ID('{name}') IS NOT NULL BEGIN ALTER DATABASE {name} SET SINGLE_USER \
                 WITH ROLLBACK IMMEDIATE; DROP DATABASE {name}; END"
            ),
        );
    }
}

impl Drop for Database {
    fn drop(&mut self) {
        if !thread::panicking() {
            self.drop_database();
        }
    }
}

fn connect(profile: Profile) -> Connection {
    let password = Password::text(variable("YOROZU_TEST_SQL_SERVER_PASSWORD"));
    Connection::open(profile, password, &Control::default()).unwrap()
}

fn structure(session: &Session, name: &str) -> TableStructure {
    let table = TableName {
        schema: "dbo".to_owned(),
        name: name.to_owned(),
    };
    session.table(&table, &Control::default()).unwrap()
}

#[test]
#[ignore = "needs a server, see docs/development.md"]
fn a_value_returns_as_it_was_written() {
    let database = Database::create("values");
    let connection = database.connect();
    let session = connection.main();
    let time = |text: &str| Value::DateTime(text.to_owned());
    let decimal = |text: &str| Value::Decimal(text.to_owned());
    let text = |text: &str| Value::Text(text.to_owned());
    let cases = [
        ("bit", Value::Bool(true)),
        ("tinyint", Value::Integer(255)),
        ("bigint", Value::Integer(i64::MIN.into())),
        (
            "decimal(38,10)",
            decimal("-1234567890123456789012345678.1234567890"),
        ),
        ("money", decimal("-1234567.8901")),
        ("real", Value::Float(0.1)),
        ("float", Value::Double(0.1 + 0.2)),
        ("nvarchar(100)", text("日本語 😀 it's \\\n [quoted] end")),
        ("nvarchar(max)", text(&"長い".repeat(10_000))),
        ("varbinary(max)", Value::Bytes((0..=255).collect())),
        (
            "uniqueidentifier",
            Value::Uuid("0d6c5b3a-1111-4222-8333-444455556666".to_owned()),
        ),
        ("date", time("0001-01-01")),
        ("time(7)", time("08:15:00.1234567")),
        ("datetime", time("2026-12-31 08:15:00.997")),
        ("smalldatetime", time("2026-12-31 08:15:00")),
        ("datetime2(6)", time("9999-12-31 23:59:59.999999")),
        ("datetimeoffset(3)", time("2026-12-31 08:15:00.120 +09:00")),
    ];
    let engine = connection.engine();
    // The language must not change the meaning of a date.
    for language in ["us_english", "British"] {
        write(session, &format!("SET LANGUAGE {language}"));
        for (type_name, expected) in &cases {
            let literal = engine.literal(expected);
            let query = format!("SELECT CAST({literal} AS {type_name}), CAST(NULL AS {type_name})");
            assert_eq!(
                rows(session, &query),
                [[expected.clone(), Value::Null]],
                "{query}"
            );
        }
    }
}

#[test]
#[ignore = "needs a server, see docs/development.md"]
fn a_canceled_statement_ends_on_the_server() {
    let database = Database::create("canceled");
    let connection = database.connect();
    let session = connection.open_session(&Control::default()).unwrap();
    let id = value(&session, "SELECT @@SPID");
    let control = Control::default();
    let start = Instant::now();
    let statement = Statement::write("WAITFOR DELAY '00:00:30'");
    let result = thread::scope(|scope| {
        scope.spawn(|| {
            thread::sleep(Duration::from_millis(500));
            control.cancel();
        });
        session.run(&statement, 10, &control, &mut |_| {})
    });
    assert_eq!(result.map(drop), Err(Error::Canceled));
    assert!(start.elapsed() < Duration::from_secs(5));
    let query = format!("SELECT session_id FROM sys.dm_exec_requests WHERE session_id = {id}");
    assert_eq!(rows(connection.main(), &query).len(), 0);
    assert_eq!(value(&session, "SELECT @@SPID"), id);
}

#[test]
#[ignore = "needs a server, see docs/development.md"]
fn a_result_pauses_at_the_limit() {
    let database = Database::create("paused");
    let connection = database.connect();
    let session = connection.main();
    let statement = Statement::read(
        "SELECT ROW_NUMBER() OVER (ORDER BY a.object_id) AS n \
         FROM sys.all_columns AS a CROSS JOIN sys.all_columns AS b",
    );
    let (events, outcome) = events(session, &statement, 1_000).unwrap();
    assert_eq!(rows_of(events).len(), 1_000);
    let mut more = Vec::new();
    let outcome = outcome
        .rest
        .unwrap()
        .more(500, &Control::default(), &mut |event| more.push(event))
        .unwrap();
    assert_eq!(rows_of(more)[0], [Value::Integer(1_001)]);
    drop(outcome);
    assert_eq!(value(session, "SELECT 1"), Value::Integer(1));
}

#[test]
#[ignore = "needs a server, see docs/development.md"]
fn a_protected_connection_discards_changes() {
    let database = Database::create("protected");
    write(database.connect().main(), "CREATE TABLE kept (a int)");
    let connection = database.connect_with(|profile| profile.is_protected = true);
    let session = connection.main();
    let insert = "INSERT INTO kept VALUES (1)";
    assert_eq!(
        try_run(session, Access::Write, insert),
        Err(Error::Protected)
    );
    // SQL Server has no read-only session, so the change happens in a
    // transaction that ends with ROLLBACK.
    for text in [insert, "DROP TABLE kept"] {
        try_run(session, Access::Read, text).unwrap();
        assert_eq!(
            value(session, "SELECT COUNT(*) FROM kept"),
            Value::Integer(0)
        );
    }
    assert!(!session.is_in_transaction());
}

#[test]
#[ignore = "needs a server, see docs/development.md"]
fn a_protected_connection_stops_hidden_changes() {
    let database = Database::create("hidden");
    let normal = database.connect();
    prepare(normal.main());
    let connection = database.connect_with(|profile| profile.is_protected = true);
    let attempts = [
        ("SELECT 1; DELETE FROM guarded", Both),
        ("WITH a AS (SELECT * FROM guarded) DELETE FROM a", Both),
        ("SELECT * INTO guarded_copy FROM guarded", Both),
        ("EXEC('DELETE FROM guarded')", Both),
        ("IF 1 = 1 DELETE FROM guarded", Both),
        ("TRUNCATE TABLE guarded", Both),
        ("SET IMPLICIT_TRANSACTIONS ON", ServerOnly),
        // The server cannot stop a statement that ends the transaction of Yorozu.
        ("COMMIT; DELETE FROM guarded", Text),
        ("SELECT 1 COMMIT DELETE FROM guarded", Text),
    ];
    let tables = "SELECT name FROM sys.tables ORDER BY name";
    check(&connection, &attempts, || {
        (rows(normal.main(), CONTENT), rows(normal.main(), tables))
    });
}

#[test]
#[ignore = "needs a server, see docs/development.md"]
fn changes_apply_together_or_not_at_all() {
    let database = Database::create("applied");
    let connection = database.connect();
    let session = connection.main();
    write(session, "CREATE TABLE applied (id int PRIMARY KEY, a int)");
    let apply = |changes| session.apply(changes, &Control::default());
    apply(vec![
        change("INSERT INTO applied VALUES (1, 1), (2, 2)", Some(2)),
        change("UPDATE applied SET a = 1 WHERE id = 1", Some(1)),
    ])
    .unwrap();
    let result = apply(vec![
        change("DELETE FROM applied WHERE id = 1", Some(1)),
        change("DELETE FROM applied WHERE id = 5", Some(1)),
    ]);
    let expected = Error::UnexpectedRowCount {
        index: 1,
        expected: 1,
        actual: 0,
    };
    assert_eq!(result, Err(expected));
    assert_eq!(
        value(session, "SELECT COUNT(*) FROM applied"),
        Value::Integer(2)
    );

    write(session, "BEGIN TRANSACTION");
    assert!(session.is_in_transaction());
    let (events, _) = events(session, &Statement::write("DELETE FROM applied"), 10).unwrap();
    assert_eq!(events, [Event::Affected(2)]);
    session.roll_back().unwrap();
    assert!(!session.is_in_transaction());
    assert_eq!(
        value(session, "SELECT COUNT(*) FROM applied"),
        Value::Integer(2)
    );
}

#[test]
#[ignore = "needs a server, see docs/development.md"]
fn pages_and_filters_find_the_rows() {
    let database = Database::create("pages");
    let connection = database.connect();
    check_pages(&connection);
    check_filter(&connection);
}

#[test]
#[ignore = "needs a server, see docs/development.md"]
fn a_mistake_does_not_show_a_password() {
    let database = Database::create("mistakes");
    check_mistakes(&database.connect());
}

#[test]
#[ignore = "needs a server, see docs/development.md"]
fn edits_apply_and_revert() {
    let database = Database::create("edited");
    let connection = database.connect();
    check_random_edits(&connection);
    check_conflicts(&connection);
    check_missing_values(&connection);
    check_new_keys(&connection);
}

#[test]
#[ignore = "needs a server, see docs/development.md"]
fn files_and_comparisons_keep_the_values() {
    let database = Database::create("exchanged");
    let connection = database.connect();
    check_compare(&connection);
    check_suggestions(&connection);
    check_copy(&connection);
    create_numbers(connection.main());
    check_large_files(&connection);
}

#[test]
#[ignore = "needs a server, see docs/development.md"]
fn the_structure_contains_everything() {
    let database = Database::create("structure");
    let connection = database.connect();
    let session = connection.main();
    let control = Control::default();
    for statement in [
        "CREATE TABLE owners (id int IDENTITY(1,1) CONSTRAINT owners_key PRIMARY KEY, \
         name nvarchar(20) NULL)",
        "CREATE TABLE pets (id bigint IDENTITY(1,1) NOT NULL, owner_id int NULL, \
         name nvarchar(20) NOT NULL CONSTRAINT pet_name DEFAULT N'it''s', \
         weight decimal(10,2) NULL, upper_name AS upper(name), \
         CONSTRAINT pets_key PRIMARY KEY (id), CONSTRAINT heavy CHECK (weight > 0), \
         CONSTRAINT owner FOREIGN KEY (owner_id) REFERENCES owners (id) \
         ON UPDATE CASCADE ON DELETE SET NULL)",
        "CREATE UNIQUE INDEX by_name ON pets (name DESC, owner_id) INCLUDE (weight) \
         WHERE weight > 1",
        "CREATE VIEW small_pets AS SELECT id, name FROM pets WHERE weight < 5",
        "CREATE PROCEDURE add_one @a int, @b nvarchar(5) OUTPUT AS SELECT @a + 1",
        "CREATE TRIGGER check_pet ON pets AFTER INSERT, UPDATE AS SELECT 1",
    ] {
        write(session, statement);
    }
    assert!(
        session
            .databases(&control)
            .unwrap()
            .contains(&database.name)
    );
    let relations = session.relations("dbo", &control).unwrap();
    assert_eq!(relations.len(), 3);
    assert_eq!(relations[2].kind, RelationKind::View);
    let pets = structure(session, "pets");
    assert_eq!(pets.primary_key, ["id"]);
    assert_eq!(pets.columns[2].type_name, "nvarchar(20)");
    assert_eq!(pets.columns[2].default.as_deref(), Some("(N'it''s')"));
    assert!(pets.columns[0].is_auto_increment);
    assert!(pets.columns[4].generated.is_some());
    assert_eq!(pets.indexes[1].columns, ["name DESC", "owner_id"]);
    assert_eq!(pets.foreign_keys[0].on_delete, "SET NULL");
    assert_eq!(pets.triggers[0].event, "AFTER INSERT OR UPDATE");
    assert_eq!(
        structure(session, "owners").referenced_by,
        pets.foreign_keys
    );
    let routines = session.routines("dbo", &control).unwrap();
    assert_eq!(routines[0].arguments, "@a int, @b nvarchar(5) OUTPUT");

    let create = |object: Object<'_>| session.create_statement(&object, &control).unwrap();
    let table = create(Object::Relation(&pets.name, pets.kind));
    let trigger = create(Object::Trigger(&pets.triggers[0]));
    let routine = create(Object::Routine(&routines[0]));
    write(session, "DROP TABLE pets");
    write(session, "DROP PROCEDURE add_one");
    for statement in [table, trigger, routine] {
        write(session, &statement);
    }
    assert_eq!(structure(session, "pets"), pets);
    let plan = session.explain("SELECT * FROM pets", &control).unwrap();
    assert!(plan.contains("Clustered Index Scan"), "{plan}");
}
