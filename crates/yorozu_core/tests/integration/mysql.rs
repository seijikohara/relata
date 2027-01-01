//! Tests with MySQL and MariaDB.

use std::thread;

use yorozu_core::{
    Access, ChangeSet, Control, Error, Event, Kind, Object, RelationKind, RoutineKind, Session,
    Statement, TableName, TableStructure, Tls, Value,
};

use crate::{
    changes::{check_types, read},
    servers::{
        DATABASE, TestServer, events, forward, mysql, open, rows, rows_of, start_mysql, try_run,
        value, wait_until, write,
    },
    shared::{check_lost_schema, shared_tests},
};

shared_tests!(mysql);

fn text(text: &str) -> Value {
    Value::Text(text.to_owned())
}

fn is_mariadb(session: &Session) -> bool {
    session.info().product == "MariaDB"
}

fn structure(session: &Session, name: &str) -> TableStructure {
    let table = TableName {
        schema: DATABASE.to_owned(),
        name: name.to_owned(),
    };
    session.table(&table, &Control::default()).unwrap()
}

/// Reads one row with the binary protocol, and with the text protocol.
fn both(session: &Session, query: &str) -> [Vec<Value>; 2] {
    [Access::Read, Access::Write].map(|access| {
        let mut rows = try_run(session, access, query).unwrap();
        assert_eq!(rows.len(), 1);
        rows.remove(0)
    })
}

#[test]
#[ignore = "needs a server, see docs/development.md"]
fn a_number_returns_as_it_was_written() {
    let server = mysql();
    let connection = server.connect();
    let session = connection.main();
    write(
        session,
        "CREATE TABLE numeric_values (id int PRIMARY KEY, a decimal(65,30), b bigint unsigned, \
         c bigint, d float, e double, f bit(64), g tinyint(1), h year, \
         i decimal(10,2) unsigned zerofill, j int(6) unsigned zerofill)",
    );
    write(
        session,
        "INSERT INTO numeric_values VALUES (1, \
         -12345678901234567890123456789012345.123456789012345678901234567890, \
         18446744073709551615, -9223372036854775808, 16777216.5, 0.1, \
         b'1000000000000000000000000000000000000000000000000000000000000001', 1, 2026, 1.5, 42)",
    );
    let decimal = |text: &str| Value::Decimal(text.to_owned());
    for (index, row) in both(session, "SELECT * FROM numeric_values")
        .into_iter()
        .enumerate()
    {
        assert_eq!(
            row[1],
            decimal("-12345678901234567890123456789012345.123456789012345678901234567890")
        );
        assert_eq!(row[2], Value::Integer(u64::MAX.into()));
        assert_eq!(row[3], Value::Integer(i64::MIN.into()));
        // The text protocol of MySQL has only six digits for this type.
        if index == 0 {
            assert_eq!(row[4], Value::Float(16_777_216.0));
        }
        assert_eq!(row[5], Value::Double(0.1));
        assert_eq!(row[6], Value::Integer((1 << 63) + 1));
        assert_eq!(row[7], Value::Integer(1));
        assert_eq!(row[8], Value::Integer(2026));
        assert_eq!(row[9].to_string().trim_start_matches('0'), "1.50");
        assert_eq!(row[10], Value::Integer(42));
    }
    // The literals find the same row.
    let row = &rows(session, "SELECT * FROM numeric_values")[0];
    for (name, value) in ["id", "a", "b", "c", "d", "e", "f", "g", "h"]
        .iter()
        .zip(row)
    {
        let literal = connection.engine().literal(value);
        let query = format!("SELECT COUNT(*) FROM numeric_values WHERE {name} = {literal}");
        assert_eq!(self::value(session, &query), Value::Integer(1), "{query}");
    }
    let (events, _) = events(
        session,
        &Statement::read("SELECT a, b, d, g FROM numeric_values"),
        10,
    )
    .unwrap();
    let Event::Columns(columns) = &events[0] else {
        panic!("{events:?}");
    };
    let types: Vec<_> = columns
        .iter()
        .map(|column| column.type_name.as_str())
        .collect();
    assert_eq!(types, ["decimal", "bigint unsigned", "float", "tinyint"]);
}

#[test]
#[ignore = "needs a server, see docs/development.md"]
fn a_time_returns_as_it_was_written() {
    let server = mysql();
    let mut profile = server.profile.clone();
    profile.startup = vec!["SET time_zone = '+09:00', sql_mode = ''".to_owned()];
    let connection = open(profile);
    let session = connection.main();
    write(
        session,
        "CREATE TABLE time_values (id int PRIMARY KEY, a date, b datetime, c datetime(6), \
         d timestamp(3) NULL, e time, f time(6))",
    );
    write(
        session,
        "INSERT INTO time_values VALUES \
         (1, '2026-12-31', '9999-12-31 23:59:59', '2026-12-31 08:15:00.000001', \
         '2026-12-31 08:15:00.120', '-838:59:59', '00:00:00.000100'), \
         (2, '0000-00-00', '0000-00-00 00:00:00', NULL, NULL, '100:00:00', NULL)",
    );
    let expected = [
        vec![
            "1",
            "2026-12-31",
            "9999-12-31 23:59:59",
            "2026-12-31 08:15:00.000001",
            "2026-12-31 08:15:00.120",
            "-838:59:59",
            "00:00:00.000100",
        ],
        vec![
            "2",
            "0000-00-00",
            "0000-00-00 00:00:00",
            "NULL",
            "NULL",
            "100:00:00",
            "NULL",
        ],
    ];
    for access in [Access::Read, Access::Write] {
        let rows = try_run(session, access, "SELECT * FROM time_values ORDER BY id").unwrap();
        let texts: Vec<Vec<String>> = rows
            .iter()
            .map(|row| row.iter().map(Value::to_string).collect())
            .collect();
        assert_eq!(texts, expected);
        assert!(matches!(rows[0][3], Value::DateTime(_)));
    }
    write(session, "SET time_zone = '+00:00'");
    assert_eq!(
        value(session, "SELECT d FROM time_values WHERE id = 1").to_string(),
        "2026-12-30 23:15:00.120"
    );
}

#[test]
#[ignore = "needs a server, see docs/development.md"]
fn a_text_returns_as_it_was_written() {
    let server = mysql();
    let connection = server.connect();
    let session = connection.main();
    write(
        session,
        "CREATE TABLE text_values (id int PRIMARY KEY, a varchar(100) CHARACTER SET utf8mb4, \
         b varchar(100) CHARACTER SET latin1, c varbinary(300), d blob, e json, \
         f enum('small', 'large'), g set('x', 'y'), h longtext, i binary(4), \
         j varchar(100) CHARACTER SET sjis)",
    );
    let unicode = "日本語 😀 it's \\ \"quoted\" \n\t\0 end";
    let latin = "café ñ £";
    let bytes = Value::Bytes((0..=255).collect());
    let engine = connection.engine();
    let row = [
        Value::Integer(1),
        text(unicode),
        text(latin),
        bytes.clone(),
        bytes,
        Value::Null,
        text("large"),
        text("x,y"),
        text(&"長い".repeat(100_000)),
        Value::Bytes(vec![0, 0xff, 0, 0]),
        text("日本語"),
    ];
    let literals: Vec<String> = row.iter().map(|value| engine.literal(value)).collect();
    write(
        session,
        &format!("INSERT INTO text_values VALUES ({})", literals.join(", ")),
    );
    let read = both(session, "SELECT * FROM text_values");
    assert!(read[0] == row, "{:?}", &read[0][..8]);
    assert!(read[1] == row, "{:?}", &read[1][..8]);
    for mode in ["", "NO_BACKSLASH_ESCAPES", "ANSI_QUOTES"] {
        write(session, &format!("SET sql_mode = '{mode}'"));
        let query = format!("SELECT COUNT(*) FROM text_values WHERE a = {}", literals[1]);
        assert_eq!(value(session, &query), Value::Integer(1), "{mode}");
    }

    write(
        session,
        "UPDATE text_values SET e = '{\"b\": 1.10, \"a\": [true, null, \"日本\"]}'",
    );
    let json = value(session, "SELECT e FROM text_values");
    if is_mariadb(session) {
        // MariaDB stores the document as a text.
        assert_eq!(json, text("{\"b\": 1.10, \"a\": [true, null, \"日本\"]}"));
    } else {
        let expected = "{\"a\": [true, null, \"日本\"], \"b\": 1.1}";
        assert_eq!(json, Value::Json(expected.to_owned()));
        let literal = engine.literal(&json);
        let query = format!("SELECT COUNT(*) FROM text_values WHERE e = {literal}");
        assert_eq!(value(session, &query), Value::Integer(1));
    }
}

#[test]
#[ignore = "needs a server, see docs/development.md"]
fn values_of_all_types_are_editable() {
    let server = mysql();
    let connection = server.connect();
    let mut types = vec![
        ["bigint unsigned", "18446744073709551615", "0"],
        ["tinyint(1)", "1", "0"],
        ["decimal(65,30)", "-1.000000000000000000000000000001", "2"],
        ["float", "16777216", "0.1"],
        ["double", "0.1", "-1e300"],
        ["bit(10)", "b'1000000001'", "b'1'"],
        ["year", "2026", "1999"],
        ["char(5)", "'ab'", "'AB'"],
        [
            "varchar(9) CHARACTER SET latin1",
            "'caf\u{e9} '",
            "'caf\u{e9}'",
        ],
        ["text", "'日本 😀'", "'\\\\ '"],
        ["enum('a','B')", "'a'", "'B'"],
        ["set('a','b')", "'a,b'", "''"],
        ["binary(3)", "x'00ff'", "x'01'"],
        ["blob", "x'00ff27'", "''"],
        ["date", "'2026-12-31'", "'1000-01-01'"],
        ["time(3)", "'-838:59:58.123'", "'00:00:01'"],
        [
            "datetime(6)",
            "'2026-12-31 08:15:00.000001'",
            "'2026-12-31 08:15'",
        ],
        ["timestamp NULL", "'2026-12-31 08:15:01'", "'2001-01-01'"],
        ["json", "'{\"b\": [1.50, \"x\\\\\"y\"]}'", "'null'"],
        [
            "point",
            "ST_GeomFromText('POINT(1 2)')",
            "ST_GeomFromText('POINT(1 3)')",
        ],
    ];
    // MySQL 9 and later have vectors.
    let version = &connection.info().version;
    let major = version.split('.').next().and_then(|part| part.parse().ok());
    if major.is_some_and(|major: u32| major >= 9) && !is_mariadb(connection.main()) {
        types.push([
            "vector(2)",
            "STRING_TO_VECTOR('[1,2]')",
            "STRING_TO_VECTOR('[1,3]')",
        ]);
    }
    check_types(&connection, &types);
}

#[test]
#[ignore = "needs a server, see docs/development.md"]
fn a_row_with_the_number_0_has_no_wrong_undo() {
    let server = mysql();
    let connection = server.connect();
    let session = connection.main();
    for statement in [
        "CREATE TABLE zeros (id int NOT NULL AUTO_INCREMENT PRIMARY KEY, name varchar(20))",
        "INSERT INTO zeros (name) VALUES ('first')",
        // Only an insertion replaces 0 with a new number.
        "UPDATE zeros SET id = 0",
    ] {
        write(session, statement);
    }
    let table = structure(session, "zeros");
    let first = vec![Value::Integer(0), text("first")];
    assert_eq!(read(&connection, &table), std::slice::from_ref(&first));
    let apply = |changes: &ChangeSet| session.apply_changes(changes, &Control::default());

    // The new row gets another number, so an undo with the number 0 deletes the
    // first row.
    let mut changes = ChangeSet::new(connection.engine(), &table).unwrap();
    changes.insert([(0, Value::Integer(0)), (1, text("second"))]);
    assert_eq!(apply(&changes).unwrap().undo, None);
    let current = read(&connection, &table);
    assert_eq!(current.len(), 2);
    assert_eq!(current[0], first);
    assert_ne!(current[1][0], Value::Integer(0));

    // An undo of the deletion gives the row another number.
    changes.finish();
    changes.delete(&first).unwrap();
    assert_eq!(apply(&changes).unwrap().undo, None);
    assert_eq!(read(&connection, &table), current[1..]);

    // Other changes of such a row go back.
    write(session, "UPDATE zeros SET id = 0, name = 'first'");
    changes.finish();
    changes.set(&first, 0, Value::Integer(7)).unwrap();
    let undo = apply(&changes).unwrap().undo.unwrap();
    session.apply(undo, &Control::default()).unwrap();
    assert_eq!(read(&connection, &table), [first]);
}

#[test]
#[ignore = "needs a server, see docs/development.md"]
fn a_procedure_returns_all_results() {
    let server = mysql();
    let connection = server.connect();
    let session = connection.main();
    write(
        session,
        "CREATE PROCEDURE two_results() BEGIN SELECT 1 AS a; SELECT 'x' AS b, 'y' AS c; END",
    );
    for access in [Access::Read, Access::Write] {
        let statement = Statement {
            text: "CALL two_results()".to_owned(),
            access,
        };
        let (events, _) = events(session, &statement, 10).unwrap();
        let names: Vec<Vec<&str>> = events
            .iter()
            .filter_map(|event| match event {
                Event::Columns(columns) => {
                    Some(columns.iter().map(|column| column.name.as_str()).collect())
                }
                _ => None,
            })
            .collect();
        assert_eq!(names, [vec!["a"], vec!["b", "c"]]);
        assert_eq!(
            rows_of(events),
            [vec![Value::Integer(1)], vec![text("x"), text("y")]]
        );
    }
}

#[test]
#[ignore = "needs a server, see docs/development.md"]
fn a_warning_reaches_the_user() {
    let server = mysql();
    let connection = server.connect();
    let session = connection.main();
    let statement = Statement::write("DROP TABLE IF EXISTS nothing_here");
    let (events, _) = events(session, &statement, 10).unwrap();
    let notices: Vec<_> = events
        .iter()
        .filter_map(|event| match event {
            Event::Notice(notice) => Some(notice),
            _ => None,
        })
        .collect();
    assert_eq!(notices.len(), 1);
    assert!(!notices[0].is_warning);
    assert!(notices[0].text.contains("nothing_here"), "{notices:?}");
}

#[test]
#[ignore = "needs a server, see docs/development.md"]
fn an_error_has_the_code_of_the_server() {
    let server = mysql();
    let connection = server.connect();
    let error = try_run(
        connection.main(),
        Access::Read,
        "SELECT * FROM nothing_here",
    );
    let Err(Error::Server(error)) = error else {
        panic!("{error:?}");
    };
    assert_eq!(error.code, "1146");
    let result = try_run(connection.main(), Access::Read, "SELECT ?");
    assert!(matches!(result, Err(Error::NotPossible(_))), "{result:?}");
    // The server cannot run two statements at once.
    let result = try_run(connection.main(), Access::Read, "SELECT 1; SELECT 2");
    assert!(matches!(result, Err(Error::Server(_))), "{result:?}");
}

#[test]
#[ignore = "needs a server, see docs/development.md"]
fn a_plan_does_not_run_the_statement() {
    let server = mysql();
    let connection = server.connect();
    let session = connection.main();
    let plan = session
        .explain("SELECT * FROM numbers WHERE n = 1", &Control::default())
        .unwrap();
    assert!(!plan.is_empty());
    let plan = session
        .explain("DELETE FROM numbers WHERE n < 5", &Control::default())
        .unwrap();
    assert!(plan.contains("numbers"), "{plan}");
    let count = value(session, "SELECT COUNT(*) FROM numbers");
    assert_eq!(count, Value::Integer(crate::servers::ROW_COUNT));

    connection.set_allows_changes(false);
    let explain = |text| session.explain(text, &Control::default());
    assert!(explain("SELECT n FROM numbers WHERE n = 1").is_ok());
    let result = explain("DELETE FROM numbers WHERE n < 5");
    assert_eq!(result, Err(Error::Protected));
}

#[test]
#[ignore = "needs a server, see docs/development.md"]
fn the_connection_is_encrypted_only_if_the_user_wants_it() {
    let server = mysql();
    let cipher = |tls: Tls| {
        let connection = open(server.with(|server| server.tls = tls));
        let row = &rows(connection.main(), "SHOW STATUS LIKE 'Ssl_cipher'")[0];
        row[1].to_string()
    };
    assert_eq!(cipher(Tls::Off), "");
    assert_ne!(cipher(Tls::Unverified), "");
}

#[test]
#[ignore = "needs a server, see docs/development.md"]
fn the_structure_contains_everything() {
    let server = mysql();
    let connection = server.connect();
    let session = connection.main();
    let control = Control::default();
    for statement in [
        "CREATE TABLE owners (id int NOT NULL AUTO_INCREMENT PRIMARY KEY, name varchar(20)) \
         COMMENT 'The owners'",
        "CREATE TABLE pets (id bigint unsigned NOT NULL AUTO_INCREMENT, owner_id int, \
         name varchar(20) NOT NULL DEFAULT 'it''s' COMMENT 'The name', \
         weight decimal(10,2) DEFAULT 1.50, size enum('small','large') DEFAULT 'small', \
         created datetime(6) DEFAULT CURRENT_TIMESTAMP(6) ON UPDATE CURRENT_TIMESTAMP(6), \
         upper_name varchar(20) GENERATED ALWAYS AS (upper(name)) STORED, note text, \
         PRIMARY KEY (id), UNIQUE KEY by_name (name, owner_id), KEY by_note (note(10)), \
         CONSTRAINT owner FOREIGN KEY (owner_id) REFERENCES owners (id) \
         ON DELETE SET NULL ON UPDATE CASCADE)",
        "CREATE VIEW small_pets AS SELECT id, name FROM pets WHERE size = 'small'",
        "CREATE TRIGGER check_pet BEFORE INSERT ON pets FOR EACH ROW SET NEW.note = 'new'",
        "CREATE FUNCTION add_one(a int, b decimal(5,2)) RETURNS int DETERMINISTIC RETURN a + 1",
    ] {
        write(session, statement);
    }

    let databases = session.databases(&control).unwrap();
    assert!(databases.contains(&DATABASE.to_owned()));
    let schemas = session.schemas(&control).unwrap();
    let is_system = |name: &str| {
        let schema = schemas.iter().find(|schema| schema.name == name);
        schema.unwrap().is_system
    };
    assert!(is_system("mysql") && !is_system(DATABASE));

    let relations = session.relations(DATABASE, &control).unwrap();
    let relation = |name: &str| {
        let relation = relations.iter().find(|relation| relation.name.name == name);
        relation.unwrap()
    };
    assert_eq!(relation("owners").kind, RelationKind::Table);
    assert_eq!(relation("owners").comment.as_deref(), Some("The owners"));
    assert!(relation("owners").size_bytes > Some(0));
    assert_eq!(relation("small_pets").kind, RelationKind::View);
    assert_eq!(relation("small_pets").comment, None);

    let pets = structure(session, "pets");
    let column = |name: &str| pets.column(name).unwrap();
    assert_eq!(column("id").kind, Kind::Integer);
    assert!(column("id").type_name.ends_with("unsigned"));
    assert!(column("id").is_auto_increment && !column("id").is_nullable);
    assert!(column("owner_id").is_nullable);
    assert_eq!(column("name").default.as_deref(), Some("'it''s'"));
    assert_eq!(column("name").comment.as_deref(), Some("The name"));
    assert_eq!(column("weight").default.as_deref(), Some("1.50"));
    assert_eq!(column("size").default.as_deref(), Some("'small'"));
    let created = column("created").default.as_ref().unwrap().to_uppercase();
    assert_eq!(
        created,
        "CURRENT_TIMESTAMP(6) ON UPDATE CURRENT_TIMESTAMP(6)"
    );
    assert!(
        column("upper_name")
            .generated
            .as_ref()
            .unwrap()
            .contains("name")
    );
    assert_eq!(column("note").default, None);
    assert_eq!(pets.primary_key, ["id"]);
    let names: Vec<_> = pets
        .indexes
        .iter()
        .map(|index| {
            (
                index.name.as_str(),
                index.columns.join(","),
                index.is_unique,
            )
        })
        .collect();
    assert_eq!(names[0], ("PRIMARY", "id".to_owned(), true));
    assert_eq!(names[1], ("by_name", "name,owner_id".to_owned(), true));
    assert_eq!(names[2], ("by_note", "note(10)".to_owned(), false));
    let key = &pets.foreign_keys[0];
    assert_eq!(
        (key.name.as_str(), key.target.name.as_str()),
        ("owner", "owners")
    );
    assert_eq!(
        (&key.columns, &key.target_columns),
        (&vec!["owner_id".to_owned()], &vec!["id".to_owned()])
    );
    assert_eq!(
        (key.on_update.as_str(), key.on_delete.as_str()),
        ("CASCADE", "SET NULL")
    );
    assert_eq!(pets.triggers[0].event, "BEFORE INSERT");
    let owners = structure(session, "owners");
    assert_eq!(owners.foreign_keys, []);
    assert_eq!(owners.referenced_by, pets.foreign_keys);

    let all = session.columns(DATABASE, &control).unwrap();
    let (_, columns) = all.iter().find(|(name, _)| *name == pets.name).unwrap();
    assert_eq!(*columns, pets.columns);

    let routines = session.routines(DATABASE, &control).unwrap();
    let routine = routines
        .iter()
        .find(|routine| routine.name == "add_one")
        .unwrap();
    assert_eq!(routine.kind, RoutineKind::Function);
    let arguments = routine.arguments.replace("(11)", "");
    assert_eq!(arguments, "a int, b decimal(5,2)");

    // The statements create the same objects again.
    let view = TableName {
        name: "small_pets".to_owned(),
        ..pets.name.clone()
    };
    let trigger = session.triggers(DATABASE, &control).unwrap().remove(0);
    let create = |object| session.create_statement(&object, &control).unwrap();
    let statements = [
        create(Object::Relation(&pets.name, pets.kind)),
        create(Object::Relation(&view, RelationKind::View)),
        create(Object::Trigger(&trigger)),
        create(Object::Routine(routine)),
    ];
    write(session, "DROP VIEW small_pets");
    write(session, "DROP TABLE pets");
    write(session, "DROP FUNCTION add_one");
    for statement in &statements {
        write(session, statement);
    }
    assert_eq!(structure(session, "pets"), pets);
    assert_eq!(create(Object::Routine(routine)), statements[3]);
    let missing = TableName {
        name: "nothing_here".to_owned(),
        ..view
    };
    let result = session.table(&missing, &control);
    assert!(matches!(result, Err(Error::NotPossible(_))), "{result:?}");
}

#[test]
#[ignore = "needs a server, see docs/development.md"]
fn a_change_never_reaches_the_default_schema_after_a_reconnection() {
    let server = mysql();
    let (create, enter) = ("CREATE DATABASE other_schema", "USE other_schema");
    check_lost_schema(&server, &server.connect(), create, enter);
}

/// Connections of two servers behind one address can have the same number. The
/// request to end a statement must not hit the statement of another user.
#[test]
#[ignore = "needs a server, see docs/development.md"]
fn a_cancellation_never_ends_a_statement_of_another_server() {
    // Another test would change the numbers of the connections of a shared server.
    let (server, other) = (start_mysql(), start_mysql());
    let observer = other.connect();
    let direct = server.connect();
    let control = Control::default();
    // The numbers of both servers increase with each connection.
    let number = |server: &TestServer, session: &Session| match server.session_id(session) {
        Value::Integer(number) => number,
        id => panic!("{id:?}"),
    };
    let mut victim = observer.open_session(&control).unwrap();
    let connection = loop {
        let port = forward(vec![server.port(), other.port()]);
        let connection = open(server.with(|server| server.port = port));
        let own = number(&server, connection.main());
        while number(&other, &victim) < own {
            victim = observer.open_session(&control).unwrap();
        }
        if number(&other, &victim) == own {
            break connection;
        }
    };
    let session = connection.main();
    let id = server.session_id(session);
    let sleep = Statement::read(server.sql.sleep);
    let run = |session: &Session, control: &Control| {
        let result = session.run(&sleep, 10, control, &mut |_| {});
        result.map(drop)
    };
    let (own, foreign) = (Control::default(), Control::default());
    thread::scope(|scope| {
        let running = scope.spawn(|| run(session, &own));
        let other_running = scope.spawn(|| run(&victim, &foreign));
        wait_until(|| server.is_active(direct.main(), &id));
        wait_until(|| other.is_active(observer.main(), &id));
        own.cancel();
        let result = running.join().unwrap();
        assert!(matches!(result, Err(Error::CancelFailed(_))), "{result:?}");
        assert!(other.is_active(observer.main(), &id));
        assert!(!other_running.is_finished());
        foreign.cancel();
        assert_eq!(other_running.join().unwrap(), Err(Error::Canceled));
    });
    // Yorozu closed the connection to the first server.
    let result = try_run(session, Access::Read, "SELECT 1");
    assert_eq!(result, Err(Error::SettingsLost));

    // The end of the connection also ends a result with too many rows to read.
    let port = forward(vec![server.port(), other.port()]);
    let connection = open(server.with(|server| server.port = port));
    let session = connection.main();
    let id = server.session_id(session);
    let endless = Statement::read("SELECT a.n FROM numbers a CROSS JOIN numbers b");
    let control = Control::default();
    let result = session.run(&endless, usize::MAX, &control, &mut |_| control.cancel());
    assert!(matches!(result, Err(Error::CancelFailed(_))), "{result:?}");
    wait_until(|| !server.has_session(direct.main(), &id));
}
