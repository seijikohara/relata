//! Tests with SQLite. They need no server.

use std::{
    fs,
    path::Path,
    thread,
    time::{Duration, Instant},
};

use tempfile::TempDir;
use yorozu_core::{
    Access, ChangeSet, Connection, Control, Error, Event, Import, ImportOptions, Kind, Object,
    Password, Profile, RelationKind, Row, Session, Statement, TableName, TableStructure, Target,
    Value,
};

use crate::{
    changes::{check_conflicts, check_missing_values, check_new_keys, check_random_edits, read},
    compare::check_compare,
    exchange::{check_copy, check_large_files},
    servers::{change, create_numbers, events, rows, rows_of, try_run, value, write},
    shared::{check_filter, check_mistakes, check_pages},
    suggest::check_suggestions,
};

const SLOW: &str = "WITH RECURSIVE n (i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM n) \
                    SELECT count(*) FROM n";

fn profile(file: &Path) -> Profile {
    Profile::new(Target::Sqlite(file.to_owned()))
}

fn open(profile: Profile) -> Result<Connection, Error> {
    Connection::open(profile, Password::none(), &Control::default())
}

/// Creates an empty file, and connects to it.
fn database() -> (TempDir, Connection) {
    let folder = tempfile::tempdir().unwrap();
    let file = folder.path().join("test.db");
    fs::write(&file, "").unwrap();
    let connection = open(profile(&file)).unwrap();
    (folder, connection)
}

fn text(text: &str) -> Value {
    Value::Text(text.to_owned())
}

fn structure(session: &Session, name: &str) -> TableStructure {
    let table = TableName {
        schema: "main".to_owned(),
        name: name.to_owned(),
    };
    session.table(&table, &Control::default()).unwrap()
}

#[test]
fn only_an_existing_database_opens() {
    let folder = tempfile::tempdir().unwrap();
    let missing = folder.path().join("missing.db");
    let result = open(profile(&missing));
    assert!(matches!(result, Err(Error::Connect { .. })), "{result:?}");
    assert!(!missing.exists());
    let other = folder.path().join("other.db");
    fs::write(
        &other,
        "This file is not a database, but it is long enough.",
    )
    .unwrap();
    let Err(Error::Connect { address, reason }) = open(profile(&other)) else {
        panic!("the file is no database");
    };
    assert_eq!(address, other.display().to_string());
    assert_eq!(reason, "file is not a database");
}

#[test]
fn a_value_returns_as_it_was_written() {
    let (_folder, connection) = database();
    let session = connection.main();
    write(
        session,
        "CREATE TABLE stored (id INTEGER PRIMARY KEY, v, flag BOOLEAN, day DATETIME, doc JSON)",
    );
    let engine = connection.engine();
    let values = [
        Value::Null,
        Value::Integer(i64::MIN.into()),
        Value::Integer(i64::MAX.into()),
        Value::Double(0.1 + 0.2),
        Value::Double(f64::INFINITY),
        Value::Double(5e-324),
        text("日本語 😀 it's \\ \"quoted\" \n\t\0 end"),
        text("123"),
        Value::Bytes((0..=255).collect()),
    ];
    for value in &values {
        let literal = engine.literal(value);
        let text = format!(
            "INSERT INTO stored (v, flag, day, doc) \
             VALUES ({literal}, TRUE, '2026-12-31 08:15:00.123456', '{{\"a\": 1.10}}')"
        );
        assert_eq!(write(session, &text), 1);
    }
    let read = rows(session, "SELECT v FROM stored ORDER BY id");
    let expected: Vec<Row> = values.iter().map(|value| vec![value.clone()]).collect();
    assert_eq!(read, expected);
    for value in &values[1..] {
        let literal = engine.literal(value);
        let query = format!("SELECT count(*) FROM stored WHERE v = {literal}");
        assert_eq!(self::value(session, &query), Value::Integer(1), "{query}");
    }
    assert_eq!(
        rows(session, "SELECT flag, day, doc FROM stored WHERE id = 1"),
        [[
            Value::Bool(true),
            Value::DateTime("2026-12-31 08:15:00.123456".to_owned()),
            Value::Json("{\"a\": 1.10}".to_owned()),
        ]]
    );
}

#[test]
fn a_result_pauses_at_the_limit() {
    let (_folder, connection) = database();
    let session = connection.main();
    let statement = Statement::read(
        "WITH RECURSIVE n (i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM n) SELECT i FROM n",
    );
    let (events, outcome) = events(session, &statement, 10).unwrap();
    assert_eq!(rows_of(events).len(), 10);
    let mut more = Vec::new();
    let outcome = outcome
        .rest
        .unwrap()
        .more(1_000, &Control::default(), &mut |event| more.push(event))
        .unwrap();
    let more = rows_of(more);
    assert_eq!(
        (more.len(), &more[999]),
        (1_000, &vec![Value::Integer(1_010)])
    );
    // Another statement ends the paused one.
    assert_eq!(value(session, "SELECT 1"), Value::Integer(1));
    let result = outcome
        .rest
        .unwrap()
        .more(1, &Control::default(), &mut |_| {});
    assert_eq!(result.map(drop), Err(Error::ResultClosed));
}

#[test]
fn a_canceled_statement_ends() {
    let (_folder, connection) = database();
    let session = connection.main();
    let control = Control::default();
    let start = Instant::now();
    let result = thread::scope(|scope| {
        scope.spawn(|| {
            thread::sleep(Duration::from_millis(100));
            control.cancel();
        });
        session.run(&Statement::read(SLOW), 10, &control, &mut |_| {})
    });
    assert_eq!(result.map(drop), Err(Error::Canceled));
    assert!(start.elapsed() < Duration::from_secs(2));
    assert_eq!(value(session, "SELECT 1"), Value::Integer(1));
}

#[test]
fn a_closed_connection_ends_its_statements() {
    let (_folder, connection) = database();
    let session = connection.open_session(&Control::default()).unwrap();
    thread::scope(|scope| {
        let runner = scope.spawn(|| try_run(&session, Access::Read, SLOW));
        thread::sleep(Duration::from_millis(100));
        assert!(connection.close());
        assert_eq!(runner.join().unwrap(), Err(Error::Canceled));
    });
}

#[test]
fn a_statement_waits_for_the_lock_of_another_session() {
    let (_folder, connection) = database();
    let session = connection.main();
    write(session, "CREATE TABLE locked (a)");
    let other = connection.open_session(&Control::default()).unwrap();
    write(&other, "BEGIN IMMEDIATE");
    write(&other, "INSERT INTO locked VALUES (1)");
    let insert = "INSERT INTO locked VALUES (2)";
    thread::scope(|scope| {
        let runner = scope.spawn(|| try_run(session, Access::Write, insert));
        thread::sleep(Duration::from_millis(100));
        other.commit().unwrap();
        assert_eq!(runner.join().unwrap(), Ok(Vec::new()));
    });
    write(&other, "BEGIN IMMEDIATE");
    let control = Control::default();
    let start = Instant::now();
    let result = thread::scope(|scope| {
        scope.spawn(|| {
            thread::sleep(Duration::from_millis(100));
            control.cancel();
        });
        session.run(&Statement::write(insert), 10, &control, &mut |_| {})
    });
    assert_eq!(result.map(drop), Err(Error::Canceled));
    assert!(start.elapsed() < Duration::from_secs(2));
}

#[test]
fn a_protected_connection_rejects_changes() {
    let (folder, connection) = database();
    write(connection.main(), "CREATE TABLE protected (a)");
    let mut profile = connection.profile().clone();
    profile.is_protected = true;
    let connection = open(profile).unwrap();
    let session = connection.main();
    let copy = folder.path().join("copy.db");
    let (copy_file, attach) = (
        format!("VACUUM INTO '{}'", copy.display()),
        format!("ATTACH '{}' AS other", copy.display()),
    );
    for text in [
        "INSERT INTO protected VALUES (1)",
        "DROP TABLE protected",
        "PRAGMA user_version = 5",
        &copy_file,
        &attach,
    ] {
        let result = try_run(session, Access::Write, text);
        assert_eq!(result, Err(Error::Protected));
        let result = try_run(session, Access::Read, text);
        assert!(
            matches!(result, Err(Error::Protected | Error::Server(_))),
            "{text}: {result:?}"
        );
    }
    // A statement cannot remove the protection for the next one.
    let _ = try_run(session, Access::Read, "PRAGMA query_only = OFF");
    let result = try_run(session, Access::Read, "INSERT INTO protected VALUES (1)");
    assert!(result.is_err());
    let count = value(session, "SELECT count(*) FROM protected");
    assert_eq!(count, Value::Integer(0));
    assert!(!copy.exists());
    connection.set_allows_changes(true);
    assert_eq!(write(session, "INSERT INTO protected VALUES (1)"), 1);
}

#[test]
fn changes_apply_together_or_not_at_all() {
    let (_folder, connection) = database();
    let session = connection.main();
    write(session, "CREATE TABLE applied (id INTEGER PRIMARY KEY, a)");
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
    let result = apply(vec![
        change("DELETE FROM applied WHERE id = 1", Some(1)),
        change("INSERT INTO applied VALUES (2, 0)", Some(1)),
    ]);
    assert!(matches!(result, Err(Error::Server(_))), "{result:?}");
    let count = value(session, "SELECT count(*) FROM applied");
    assert_eq!(count, Value::Integer(2));
    assert!(!session.is_in_transaction());
}

#[test]
fn a_change_reports_its_rows() {
    let (_folder, connection) = database();
    let session = connection.main();
    write(session, "CREATE TABLE changed (a)");
    let run = |text: &str| {
        let (mut events, _) = events(session, &Statement::write(text), 1).unwrap();
        events.pop()
    };
    let insert = "INSERT INTO changed VALUES (1), (2), (3) RETURNING a";
    assert_eq!(run(insert), Some(Event::Affected(3)));
    let count = value(session, "SELECT count(*) FROM changed");
    assert_eq!(count, Value::Integer(3));
    assert_eq!(run("CREATE TABLE other (a)"), None);
    assert_eq!(
        run("DELETE FROM changed WHERE a > 5"),
        Some(Event::Affected(0))
    );
    assert_eq!(run("-- a comment"), None);
}

#[test]
fn an_error_shows_the_position() {
    let (_folder, connection) = database();
    let session = connection.main();
    let Err(Error::Server(error)) = try_run(session, Access::Read, "SELECT '日本', missing")
    else {
        panic!("the column does not exist");
    };
    assert_eq!(error.position, Some(13));
    assert_eq!(error.message, "no such column: missing");
    for text in ["SELECT 1; SELECT 2", "SELECT ?", "SELECT :name"] {
        let result = try_run(session, Access::Read, text);
        assert!(matches!(result, Err(Error::NotPossible(_))), "{result:?}");
    }
}

#[test]
fn a_plan_has_the_steps() {
    let (_folder, connection) = database();
    let session = connection.main();
    write(session, "CREATE TABLE a (id INTEGER PRIMARY KEY, b)");
    let plan = session
        .explain(
            "SELECT * FROM a WHERE id IN (SELECT b FROM a)",
            &Control::default(),
        )
        .unwrap();
    assert_eq!(
        plan,
        "SEARCH a USING INTEGER PRIMARY KEY (rowid=?)\nLIST SUBQUERY 1\n  SCAN a"
    );
}

#[test]
fn pages_contain_all_rows_in_order() {
    let (_folder, connection) = database();
    check_pages(&connection);
}

#[test]
fn a_filter_finds_the_rows() {
    let (_folder, connection) = database();
    check_filter(&connection);
}

#[test]
fn a_mistake_does_not_show_a_password() {
    let (_folder, connection) = database();
    check_mistakes(&connection);
    let session = connection.main();
    let error = try_run(session, Access::Write, "UPDATE t SET pasword 'hunter2'").unwrap_err();
    // The user still sees the place of the mistake.
    let text = error.to_string();
    assert!(
        text.starts_with("near \"<hidden>\": syntax error"),
        "{text}"
    );
}

#[test]
fn random_edits_apply_and_revert() {
    let (_folder, connection) = database();
    check_random_edits(&connection);
}

#[test]
fn a_change_of_another_user_stops_the_edits() {
    let (_folder, connection) = database();
    check_conflicts(&connection);
}

#[test]
fn the_database_chooses_the_missing_values() {
    let (_folder, connection) = database();
    check_missing_values(&connection);
}

#[test]
fn a_new_key_names_the_changed_tables() {
    let (_folder, connection) = database();
    check_new_keys(&connection);
}

#[test]
fn the_names_in_a_reference_have_any_case() {
    let (_folder, connection) = database();
    let session = connection.main();
    for statement in [
        "CREATE TABLE people (id INTEGER PRIMARY KEY, name TEXT)",
        "CREATE TABLE orders (person INTEGER REFERENCES People (ID) ON UPDATE SET NULL)",
        // A reference without a column points to the primary key.
        "CREATE TABLE members (person INTEGER PRIMARY KEY REFERENCES PEOPLE ON UPDATE CASCADE)",
        "CREATE TABLE badges (person INTEGER REFERENCES Members (Person) ON UPDATE SET DEFAULT)",
    ] {
        write(session, statement);
    }
    let table = structure(session, "people");
    let mut changes = ChangeSet::new(connection.engine(), &table).unwrap();
    let ann = vec![Value::Integer(1), text("Ann")];
    changes.set(&ann, 1, text("Bob")).unwrap();
    assert_eq!(changes.side_effects().len(), 0);
    changes.set(&ann, 0, Value::Integer(2)).unwrap();
    let effects = changes.side_effects();
    let names: Vec<&str> = effects.iter().map(|key| key.table.name.as_str()).collect();
    assert_eq!(names, ["orders", "badges"]);
}

#[test]
fn a_rule_of_the_table_deletes_no_other_row() {
    let (folder, connection) = database();
    let session = connection.main();
    for statement in [
        "CREATE TABLE seats (id INTEGER PRIMARY KEY, place TEXT, guest TEXT, \
         UNIQUE (place) ON CONFLICT REPLACE)",
        "INSERT INTO seats VALUES (1, 'A1', 'Ann'), (2, 'A2', 'Bob')",
    ] {
        write(session, statement);
    }
    let table = structure(session, "seats");
    assert!(table.has_conflict_rules);
    let start = read(&connection, &table);
    let control = Control::default();
    let refused = |result: Result<(), Error>| {
        let Err(Error::Server(error)) = result else {
            panic!("the change deletes a row: {result:?}");
        };
        assert_eq!(error.message, "UNIQUE constraint failed: seats.place");
        assert_eq!(read(&connection, &table), start);
        assert!(!session.is_in_transaction());
    };

    let mut changes = ChangeSet::new(connection.engine(), &table).unwrap();
    changes.set(&start[0], 1, text("A2")).unwrap();
    refused(session.apply_changes(&changes, &control).map(drop));
    changes.clear();
    changes.insert([(1, text("A1")), (2, text("Cid"))]);
    refused(session.apply_changes(&changes, &control).map(drop));

    // A file also adds only new rows.
    let file = folder.path().join("seats.csv");
    fs::write(&file, "place,guest\nA3,Cid\nA1,Dan\n").unwrap();
    let options = ImportOptions::guess(&file, &table).unwrap();
    let import = Import::new(connection.engine(), &table, &file, options).unwrap();
    refused(session.import(&import, &control, &mut |_| {}).map(drop));

    // A change without a conflict still works, and goes back.
    changes.clear();
    changes.set(&start[0], 1, text("A3")).unwrap();
    changes.insert([(1, text("A1")), (2, text("Cid"))]);
    let undo = session.apply_changes(&changes, &control).unwrap().undo;
    assert_eq!(read(&connection, &table).len(), 3);
    session.apply(undo.unwrap(), &control).unwrap();
    assert_eq!(read(&connection, &table), start);

    // The undo also deletes no row that another user added in the meantime.
    changes.clear();
    changes.set(&start[0], 1, text("A3")).unwrap();
    let undo = session.apply_changes(&changes, &control).unwrap().undo;
    write(session, "INSERT INTO seats VALUES (3, 'A1', 'Dan')");
    let before = read(&connection, &table);
    let result = session.apply(undo.unwrap(), &control);
    assert!(matches!(result, Err(Error::Server(_))), "{result:?}");
    assert_eq!(read(&connection, &table), before);
}

#[test]
fn the_rule_of_a_trigger_keeps_its_effect() {
    let (_folder, connection) = database();
    let session = connection.main();
    let statements = |rule: &str| {
        [
            "DROP TABLE IF EXISTS prices".to_owned(),
            "DROP TABLE IF EXISTS latest".to_owned(),
            format!("CREATE TABLE prices (id INTEGER PRIMARY KEY, conflict INTEGER UNIQUE {rule})"),
            "CREATE TABLE latest (id INTEGER PRIMARY KEY, price INTEGER)".to_owned(),
            "CREATE TRIGGER keep_latest AFTER UPDATE ON prices BEGIN \
             INSERT OR REPLACE INTO latest VALUES (NEW.id, NEW.conflict); END"
                .to_owned(),
            "INSERT INTO prices VALUES (1, 10)".to_owned(),
            "INSERT INTO latest VALUES (1, 10)".to_owned(),
        ]
    };
    let change = |rule: &str| {
        for statement in statements(rule) {
            write(session, &statement);
        }
        let table = structure(session, "prices");
        let mut changes = ChangeSet::new(connection.engine(), &table).unwrap();
        let row = vec![Value::Integer(1), Value::Integer(10)];
        changes.set(&row, 1, Value::Integer(11)).unwrap();
        let result = session.apply_changes(&changes, &Control::default());
        let price = value(session, "SELECT price FROM latest");
        (result.map(drop), price)
    };
    for rule in ["", "ON CONFLICT ABORT", "/* ON CONFLICT REPLACE */"] {
        assert_eq!(change(rule), (Ok(()), Value::Integer(11)), "{rule}");
    }
    // SQLite also ignores the rule of the trigger if Yorozu ignores the one of the table.
    let (result, price) = change("ON CONFLICT REPLACE");
    assert!(matches!(result, Err(Error::Server(_))), "{result:?}");
    assert_eq!(price, Value::Integer(10));
}

#[test]
fn the_structure_contains_everything() {
    let (folder, connection) = database();
    let session = connection.main();
    let control = Control::default();
    let statements = [
        "CREATE TABLE owners (id INTEGER PRIMARY KEY, name TEXT);",
        "CREATE TABLE pets (id INTEGER PRIMARY KEY AUTOINCREMENT, \
         owner_id INT REFERENCES Owners ON DELETE SET NULL, \
         name varchar(20) NOT NULL DEFAULT 'it''s', \
         upper_name TEXT GENERATED ALWAYS AS (upper(name)) STORED, UNIQUE (owner_id, name));\n\
         CREATE INDEX by_name ON pets (name DESC, lower(name)) WHERE name <> '';",
        "CREATE VIEW small_pets AS SELECT id, name FROM pets;",
        "CREATE TRIGGER check_pet AFTER UPDATE OF name ON pets BEGIN SELECT 1; END;",
    ];
    let create = |session: &Session| {
        for statement in statements {
            for part in statement.split(";\n") {
                write(session, part);
            }
        }
    };
    create(session);
    write(
        session,
        "CREATE TABLE pairs (a TEXT, b TEXT, PRIMARY KEY (b, a)) WITHOUT ROWID",
    );

    let schemas = session.schemas(&control).unwrap();
    assert_eq!(
        (schemas[0].name.as_str(), schemas[0].is_system),
        ("main", false)
    );
    let relations: Vec<_> = session
        .relations("main", &control)
        .unwrap()
        .into_iter()
        .map(|relation| (relation.name.name, relation.kind))
        .collect();
    assert_eq!(
        relations,
        [
            ("owners".to_owned(), RelationKind::Table),
            ("pairs".to_owned(), RelationKind::Table),
            ("pets".to_owned(), RelationKind::Table),
            ("small_pets".to_owned(), RelationKind::View),
        ]
    );
    assert_eq!(session.routines("main", &control).unwrap(), []);

    let pets = structure(session, "pets");
    let column = |name: &str| pets.column(name).unwrap();
    assert!(column("id").is_auto_increment);
    assert_eq!(column("id").kind, Kind::Integer);
    assert_eq!(column("name").default.as_deref(), Some("'it''s'"));
    assert!(!column("name").is_nullable && column("owner_id").is_nullable);
    assert_eq!(column("upper_name").generated.as_deref(), Some(""));
    assert_eq!(column("name").generated, None);
    assert_eq!(pets.primary_key, ["id"]);
    let index = pets
        .indexes
        .iter()
        .find(|index| index.name == "by_name")
        .unwrap();
    assert_eq!(index.columns, ["name DESC", "(expression)"]);
    assert_eq!(index.condition.as_deref(), Some("name <> ''"));
    assert!(
        pets.indexes
            .iter()
            .any(|index| index.is_unique && index.columns.len() == 2)
    );
    let key = &pets.foreign_keys[0];
    assert_eq!(
        (key.target.name.as_str(), key.target_columns[0].as_str()),
        ("owners", "id")
    );
    assert_eq!(key.on_delete, "SET NULL");
    assert_eq!(
        structure(session, "owners").referenced_by,
        pets.foreign_keys
    );
    assert_eq!(pets.triggers[0].event, "AFTER UPDATE");
    let pairs = structure(session, "pairs");
    assert_eq!(pairs.primary_key, ["b", "a"]);
    assert!(!pairs.columns[0].is_auto_increment);
    let all = session.columns("main", &control).unwrap();
    let (_, columns) = all.iter().find(|(name, _)| *name == pets.name).unwrap();
    assert_eq!(*columns, pets.columns);

    // The statements create the same objects again.
    let view = structure(session, "small_pets").name;
    let created = [
        session.create_statement(&Object::Relation(&pets.name, pets.kind), &control),
        session.create_statement(&Object::Relation(&view, RelationKind::View), &control),
        session.create_statement(&Object::Trigger(&pets.triggers[0]), &control),
    ];
    for (created, expected) in created.into_iter().zip(&statements[1..]) {
        assert_eq!(created.unwrap(), *expected);
    }
    let file = folder.path().join("second.db");
    fs::write(&file, "").unwrap();
    let second = open(profile(&file)).unwrap();
    create(second.main());
    assert_eq!(structure(second.main(), "pets"), pets);
}

#[test]
fn equal_rows_of_two_databases_have_no_difference() {
    let (_folder, connection) = database();
    check_compare(&connection);
}

#[test]
fn names_complete_from_the_structure() {
    let (_folder, connection) = database();
    check_suggestions(&connection);
}

#[test]
fn a_file_keeps_the_values_of_a_table() {
    let (_folder, connection) = database();
    check_copy(&connection);
}

#[test]
fn a_large_file_is_complete_or_has_no_effect() {
    let (_folder, connection) = database();
    create_numbers(connection.main());
    check_large_files(&connection);
}
