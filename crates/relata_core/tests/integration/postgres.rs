//! Tests with PostgreSQL.

use std::{
    io::{Read as _, Write as _},
    net::TcpStream,
    thread,
    time::Duration,
};

use relata_core::{
    Access, Control, Error, Event, Kind, Notice, Object, RelationKind, RoutineKind, Session,
    Statement, TableName, TableStructure, Tls, Value,
};

use crate::{
    changes::check_types,
    servers::{
        DATABASE, ROW_COUNT, events, open, postgres, rows, rows_of, try_run, value, wait_until,
        write,
    },
    shared::{check_lost_schema, shared_tests},
};

shared_tests!(postgres);

fn text(text: &str) -> Value {
    Value::Text(text.to_owned())
}

fn time(text: &str) -> Value {
    Value::DateTime(text.to_owned())
}

fn table(name: &str) -> TableName {
    TableName {
        schema: "public".to_owned(),
        name: name.to_owned(),
    }
}

fn structure(session: &Session, name: &str) -> TableStructure {
    session.table(&table(name), &Control::default()).unwrap()
}

#[test]
#[ignore = "needs a server, see docs/development.md"]
fn a_value_returns_as_it_was_written() {
    let server = postgres();
    let connection = server.connect();
    let session = connection.main();
    write(session, "CREATE TYPE mood AS ENUM ('sad', 'happy')");
    write(
        session,
        "CREATE DOMAIN amount AS numeric(12,2) CHECK (VALUE > 0)",
    );
    write(session, "SET TIME ZONE 'Asia/Tokyo'");
    let digits = "-12345678901234567890123456789.12345678901234567890";
    let bytes: Vec<u8> = (0..=255).collect();
    let decimal = |text: &str| Value::Decimal(text.to_owned());
    let cases = [
        ("numeric", decimal(digits)),
        ("numeric", decimal("NaN")),
        ("numeric(10,3)", decimal("1.500")),
        ("bigint", Value::Integer(i64::MIN.into())),
        ("smallint", Value::Integer(-1)),
        ("oid", Value::Integer(u32::MAX.into())),
        ("real", Value::Float(16_777_216.0)),
        ("real", Value::Float(0.1)),
        ("double precision", Value::Double(0.1 + 0.2)),
        ("double precision", Value::Double(f64::NEG_INFINITY)),
        ("double precision", Value::Double(f64::NAN)),
        ("boolean", Value::Bool(true)),
        ("text", text("日本語 😀 it's \\ \"quoted\" \n\t end")),
        ("character varying(20)", text("")),
        ("character(4)", text("ab  ")),
        ("bytea", Value::Bytes(bytes)),
        ("date", time("2026-12-31")),
        ("date", time("infinity")),
        ("time without time zone", time("08:15:00.000001")),
        ("time with time zone", time("08:15:00.12+09")),
        (
            "timestamp without time zone",
            time("0044-03-15 08:15:00.000001 BC"),
        ),
        (
            "timestamp with time zone",
            time("2026-12-31 08:15:00.000001+09"),
        ),
        (
            "json",
            Value::Json("{\"b\": 1.10,  \"a\": null}".to_owned()),
        ),
        (
            "jsonb",
            Value::Json("{\"a\": null, \"b\": 1.10}".to_owned()),
        ),
        (
            "uuid",
            Value::Uuid("0d6c5b3a-1111-4222-8333-444455556666".to_owned()),
        ),
        (
            "integer[]",
            Value::Array(vec![Value::Integer(1), Value::Null, Value::Integer(-3)]),
        ),
        (
            "text[]",
            Value::Array(vec![
                Value::Array(vec![text("a,b"), text("NULL")]),
                Value::Array(vec![text("\"q\" \\"), text("")]),
            ]),
        ),
        ("mood", text("happy")),
        ("mood[]", Value::Array(vec![text("sad"), text("happy")])),
        ("amount", decimal("12.50")),
        ("interval", text("1 year 2 mons 3 days 04:05:06.000007")),
        ("inet", text("192.0.2.1/24")),
        ("int4range", text("[1,5)")),
    ];
    let engine = connection.engine();
    for conforming in ["on", "off"] {
        let setting = format!("SET standard_conforming_strings = {conforming}");
        if try_run(session, Access::Write, &setting).is_err() {
            // PostgreSQL 19 supports only the standard.
            continue;
        }
        for (type_name, expected) in &cases {
            let literal = engine.literal(expected);
            let query = format!("SELECT CAST({literal} AS {type_name}) AS v, NULL::{type_name}");
            let (events, _) = events(session, &Statement::read(&*query), 10).unwrap();
            let Event::Columns(columns) = &events[0] else {
                panic!("{events:?}");
            };
            // The server reports the type of a domain without its name.
            if *type_name != "amount" {
                assert_eq!(columns[0].type_name, *type_name);
            }
            assert_eq!(
                rows_of(events),
                [[expected.clone(), Value::Null]],
                "{query}"
            );
        }
    }
    write(session, "SET TIME ZONE 'UTC'");
    let query = "SELECT '2026-12-31 08:15:00.000001+09'::timestamptz";
    assert_eq!(value(session, query), time("2026-12-30 23:15:00.000001+00"));
}

#[test]
#[ignore = "needs a server, see docs/development.md"]
fn values_of_all_types_are_editable() {
    let server = postgres();
    let connection = server.connect();
    write(
        connection.main(),
        "CREATE TYPE feeling AS ENUM ('sad', 'not ok')",
    );
    check_types(
        &connection,
        &[
            ["bigint", "9223372036854775807", "0"],
            ["boolean", "true", "false"],
            ["numeric", "'NaN'", "1.500"],
            ["real", "16777216", "0.1"],
            ["double precision", "'-Infinity'", "0.1"],
            ["char(5)", "'ab'", "'AB'"],
            ["text", "E'日本 \\\\ ''\\n'", "''"],
            ["bytea", "'\\x00ff27'", "''"],
            ["date", "'2026-12-31'", "'infinity'"],
            ["time with time zone", "'08:15:00.5+09'", "'00:00:00+00'"],
            [
                "timestamptz",
                "'2026-12-31 08:15:00.000001+09'",
                "'0044-03-15 BC'",
            ],
            ["interval", "'1 year 2 days 03:04:05.6'", "'-1 day'"],
            ["json", "'{\"b\":  [1.50, \"x''y\"]}'", "'null'"],
            ["jsonb", "'{\"b\": [1.50]}'", "'{}'"],
            ["xml", "'<a>1</a>'", "'<b/>'"],
            [
                "uuid",
                "'6f9619ff-8b86-d011-b42d-00c04fc964ff'",
                "md5('a')::uuid",
            ],
            ["boolean[]", "'{t,NULL,f}'", "'{}'"],
            ["double precision[]", "'{0.1,1e300,NaN}'", "'{{1,2},{3,4}}'"],
            [
                "text[]",
                "ARRAY['a,b', 'NULL', '', '\"', NULL]",
                "'[0:1]={a,b}'",
            ],
            ["json[]", "ARRAY['{\"a\": 1}'::json]", "'{}'"],
            ["timestamptz[]", "'{2026-12-31 08:15:00+09}'", "'{}'"],
            ["point", "'(1,2)'", "'(1.5,-2)'"],
            ["inet", "'10.0.0.1/8'", "'::1'"],
            ["int4range", "'[1,5)'", "'empty'"],
            ["money", "'12.50'", "'-1'"],
            ["bit varying(8)", "B'101'", "B''"],
            ["feeling", "'not ok'", "'sad'"],
            ["feeling[]", "'{\"not ok\",sad}'", "'{}'"],
            ["tsvector", "'a b'", "'c'"],
        ],
    );
}

#[test]
#[ignore = "needs a server, see docs/development.md"]
fn a_message_of_the_server_reaches_the_user() {
    let server = postgres();
    let connection = server.connect();
    let session = connection.main();
    let statement =
        Statement::write("DO $$ BEGIN RAISE NOTICE 'first'; RAISE WARNING 'second %', 2; END $$");
    let (events, _) = events(session, &statement, 10).unwrap();
    let notice = |is_warning, text: &str| {
        Event::Notice(Notice {
            is_warning,
            text: text.to_owned(),
        })
    };
    assert_eq!(
        events,
        [
            notice(false, "first (00000)"),
            notice(true, "second 2 (01000)")
        ]
    );
}

#[test]
#[ignore = "needs a server, see docs/development.md"]
fn an_error_shows_the_position() {
    let server = postgres();
    let connection = server.connect();
    let session = connection.main();
    let run = |text| match try_run(session, Access::Read, text) {
        Err(Error::Server(error)) => error,
        result => panic!("{result:?}"),
    };
    let error = run("SELECT '日本', nothing FROM numbers");
    assert_eq!((error.code.as_str(), error.position), ("42703", Some(13)));
    let error = run("SELECT 1; SELECT 2");
    assert_eq!(error.code, "42601");
    let error = run("SELECT upper(1)");
    assert!(error.detail.is_some());
    let result = try_run(session, Access::Read, "SELECT '\0'");
    assert!(matches!(result, Err(Error::NotPossible(_))), "{result:?}");
    // The rows before an error are part of the result.
    let mut count = 0;
    let statement = Statement::read("SELECT 1 / (5 - n) FROM generate_series(1, 9) AS n");
    let result = session.run(&statement, 100, &Control::default(), &mut |event| {
        count += rows_of(vec![event]).len();
    });
    assert!(matches!(result, Err(Error::Server(_))));
    assert_eq!(count, 4);
    assert_eq!(value(session, "SELECT 1"), Value::Integer(1));
}

#[test]
#[ignore = "needs a server, see docs/development.md"]
fn a_failed_transaction_stays_open() {
    let server = postgres();
    let connection = server.connect();
    let session = connection.main();
    write(session, "BEGIN");
    let _ = try_run(session, Access::Read, "SELECT nothing");
    assert!(session.is_in_transaction());
    let result = try_run(session, Access::Read, "SELECT 1");
    assert!(matches!(result, Err(Error::Server(_))), "{result:?}");
    session.roll_back().unwrap();
    assert_eq!(value(session, "SELECT 1"), Value::Integer(1));
}

#[test]
#[ignore = "needs a server, see docs/development.md"]
fn a_change_can_return_rows() {
    let server = postgres();
    let connection = server.connect();
    let session = connection.main();
    write(session, "CREATE TABLE returning_rows (a int)");
    let text = "INSERT INTO returning_rows SELECT generate_series(1, 500) RETURNING a";
    let (events, outcome) = events(session, &Statement::write(text), 10).unwrap();
    assert!(outcome.rest.is_none());
    assert!(events.contains(&Event::Truncated));
    assert!(events.contains(&Event::Affected(500)));
    assert_eq!(rows_of(events).len(), 10);
    let count = value(session, "SELECT count(*) FROM returning_rows");
    assert_eq!(count, Value::Integer(500));
}

#[test]
#[ignore = "needs a server, see docs/development.md"]
fn a_copy_does_not_block_the_session() {
    let server = postgres();
    let connection = server.connect();
    let session = connection.main();
    let result = try_run(session, Access::Write, "COPY numbers FROM STDIN");
    assert!(matches!(result, Err(Error::Server(_))), "{result:?}");
    assert_eq!(value(session, "SELECT 1"), Value::Integer(1));
    let result = try_run(session, Access::Write, "COPY numbers TO STDOUT");
    assert_eq!(result, Ok(Vec::new()));
    assert_eq!(value(session, "SELECT 1"), Value::Integer(1));
}

#[test]
#[ignore = "needs a server, see docs/development.md"]
fn a_plan_does_not_run_the_statement() {
    let server = postgres();
    let connection = server.connect();
    let session = connection.main();
    let plan = session
        .explain("DELETE FROM numbers", &Control::default())
        .unwrap();
    assert!(plan.starts_with("Delete on numbers"), "{plan}");
    let count = value(session, "SELECT count(*) FROM numbers");
    assert_eq!(count, Value::Integer(ROW_COUNT));

    connection.set_allows_changes(false);
    let plan = session.explain("DELETE FROM numbers", &Control::default());
    assert!(plan.unwrap().starts_with("Delete on numbers"));
    // The connection cannot protect a transaction that started before.
    connection.set_allows_changes(true);
    write(session, "BEGIN");
    connection.set_allows_changes(false);
    let result = session.explain("SELECT 1", &Control::default());
    assert!(matches!(result, Err(Error::NotPossible(_))), "{result:?}");
    assert!(session.is_in_transaction());
}

#[test]
#[ignore = "needs a server, see docs/development.md"]
fn the_connection_is_encrypted_only_if_the_user_wants_it() {
    let server = postgres();
    let is_encrypted = |tls: Tls| {
        let connection = open(server.with(|server| server.tls = tls));
        let query = "SELECT ssl FROM pg_stat_ssl WHERE pid = pg_backend_pid()";
        value(connection.main(), query)
    };
    assert_eq!(is_encrypted(Tls::Off), Value::Bool(false));
    assert_eq!(is_encrypted(Tls::Unverified), Value::Bool(true));
}

#[test]
#[ignore = "needs a server, see docs/development.md"]
fn the_structure_contains_everything() {
    let server = postgres();
    let connection = server.connect();
    let session = connection.main();
    let control = Control::default();
    for statement in [
        "CREATE TABLE owners (id serial PRIMARY KEY, \"Name\" text)",
        "COMMENT ON TABLE owners IS 'The owner''s table'",
        "CREATE TABLE pets (id bigint GENERATED ALWAYS AS IDENTITY, owner_id int, \
         name varchar(20) NOT NULL DEFAULT 'it''s', weight numeric(10,2) DEFAULT 1.50, \
         tags text[], created timestamptz(3) DEFAULT now(), \
         upper_name text GENERATED ALWAYS AS (upper(name)) STORED, \
         label text COLLATE \"C\", \
         CONSTRAINT pets_pkey PRIMARY KEY (id), CONSTRAINT heavy CHECK (weight > 0), \
         CONSTRAINT owner FOREIGN KEY (owner_id) REFERENCES owners (id) \
         ON UPDATE CASCADE ON DELETE SET NULL)",
        "COMMENT ON COLUMN pets.name IS 'The name'",
        "CREATE UNIQUE INDEX by_name ON pets (lower(name), owner_id DESC) WHERE weight > 1",
        "CREATE VIEW small_pets AS SELECT id, name FROM pets WHERE weight < 5",
        "CREATE MATERIALIZED VIEW pet_names AS SELECT name FROM pets",
        "CREATE UNIQUE INDEX pet_name ON pet_names (name)",
        "CREATE FUNCTION add_one(a int, b text DEFAULT 'x') RETURNS int LANGUAGE sql \
         AS $$ SELECT a + 1 $$",
        "CREATE FUNCTION add_one(a bigint) RETURNS bigint LANGUAGE sql AS $$ SELECT a + 1 $$",
        "CREATE FUNCTION check_pet() RETURNS trigger LANGUAGE plpgsql \
         AS $$ BEGIN RETURN NEW; END $$",
        "CREATE TRIGGER check_pet BEFORE INSERT OR UPDATE ON pets \
         FOR EACH ROW EXECUTE FUNCTION check_pet()",
        "CREATE TABLE events (day date NOT NULL, n int) PARTITION BY RANGE (day)",
        "CREATE TABLE events_2026 PARTITION OF events \
         FOR VALUES FROM ('2026-01-01') TO ('2027-01-01')",
    ] {
        write(session, statement);
    }

    let databases = session.databases(&control).unwrap();
    assert_eq!(databases, ["postgres", DATABASE]);
    let schemas = session.schemas(&control).unwrap();
    let names: Vec<_> = schemas
        .iter()
        .map(|schema| (schema.name.as_str(), schema.is_system))
        .collect();
    assert_eq!(
        names,
        [
            ("information_schema", true),
            ("pg_catalog", true),
            ("public", false)
        ]
    );

    let relations = session.relations("public", &control).unwrap();
    let relation = |name: &str| {
        let relation = relations.iter().find(|relation| relation.name.name == name);
        relation.unwrap()
    };
    assert_eq!(relation("owners").kind, RelationKind::Table);
    assert_eq!(
        relation("owners").comment.as_deref(),
        Some("The owner's table")
    );
    assert_eq!(relation("owners").estimated_rows, None);
    assert!(relation("owners").size_bytes > Some(0));
    assert_eq!(relation("small_pets").kind, RelationKind::View);
    assert_eq!(relation("small_pets").size_bytes, None);
    assert_eq!(relation("pet_names").kind, RelationKind::MaterializedView);

    let pets = structure(session, "pets");
    let column = |name: &str| pets.column(name).unwrap();
    assert_eq!(column("id").kind, Kind::Integer);
    assert!(column("id").is_auto_increment && !column("id").is_nullable);
    assert_eq!(column("name").type_name, "character varying(20)");
    assert_eq!(
        column("name").default.as_deref(),
        Some("'it''s'::character varying")
    );
    assert_eq!(column("name").comment.as_deref(), Some("The name"));
    assert_eq!(column("tags").kind, Kind::Array);
    assert_eq!(column("upper_name").default, None);
    assert_eq!(
        column("upper_name").generated.as_deref(),
        Some("upper((name)::text)")
    );
    assert_eq!(pets.primary_key, ["id"]);
    let index = &pets.indexes[1];
    assert_eq!(index.columns, ["lower(name::text)", "owner_id DESC"]);
    assert_eq!(
        (index.is_unique, index.is_primary, index.method.as_str()),
        (true, false, "btree")
    );
    assert_eq!(index.condition.as_deref(), Some("(weight > (1)::numeric)"));
    let key = &pets.foreign_keys[0];
    assert_eq!(
        (key.name.as_str(), &key.target),
        ("owner", &table("owners"))
    );
    assert_eq!(
        (key.columns[0].as_str(), key.target_columns[0].as_str()),
        ("owner_id", "id")
    );
    assert_eq!(
        (key.on_update.as_str(), key.on_delete.as_str()),
        ("CASCADE", "SET NULL")
    );
    assert_eq!(pets.triggers[0].event, "BEFORE INSERT OR UPDATE");
    let owners = structure(session, "owners");
    assert_eq!(owners.foreign_keys, []);
    assert_eq!(owners.referenced_by, pets.foreign_keys);
    assert!(owners.column("id").unwrap().is_auto_increment);
    let names = structure(session, "pet_names");
    assert_eq!(names.indexes[0].name, "pet_name");

    let all = session.columns("public", &control).unwrap();
    let (_, columns) = all.iter().find(|(name, _)| *name == pets.name).unwrap();
    assert_eq!(*columns, pets.columns);

    let routines = session.routines("public", &control).unwrap();
    let described: Vec<_> = routines
        .iter()
        .map(|routine| (routine.name.as_str(), routine.arguments.as_str()))
        .collect();
    assert_eq!(
        described,
        [
            ("add_one", "a bigint"),
            ("add_one", "a integer, b text"),
            ("check_pet", "")
        ]
    );
    assert_eq!(routines[0].kind, RoutineKind::Function);
    assert_eq!(routines[0].returns.as_deref(), Some("bigint"));

    // The statements create the same objects again.
    let trigger = session.triggers("public", &control).unwrap().remove(0);
    let create = |object: Object<'_>| session.create_statement(&object, &control).unwrap();
    let relation = |name: &str, kind| {
        let name = table(name);
        create(Object::Relation(&name, kind))
    };
    let all = || {
        [
            relation("owners", RelationKind::Table),
            relation("pets", RelationKind::Table),
            relation("small_pets", RelationKind::View),
            relation("pet_names", RelationKind::MaterializedView),
            create(Object::Routine(&routines[1])),
            create(Object::Trigger(&trigger)),
            relation("events", RelationKind::Table),
            relation("events_2026", RelationKind::Table),
        ]
    };
    let statements = all();
    write(session, "DROP TABLE owners, pets, events CASCADE");
    write(session, "DROP FUNCTION add_one(int, text)");
    for statement in &statements {
        // The text contains more than one statement.
        let body = format!("DO $relata$ BEGIN\n{statement}\nEND $relata$");
        write(
            session,
            if statement.contains("FUNCTION public.add_one") {
                statement
            } else {
                &body
            },
        );
    }
    assert_eq!(all(), statements);
    assert_eq!(structure(session, "pets"), pets);
    assert_eq!(structure(session, "owners"), owners);
    let result = session.table(&table("nothing_here"), &control);
    assert!(matches!(result, Err(Error::NotPossible(_))), "{result:?}");
    assert_eq!(rows(session, "SELECT * FROM events"), [] as [Vec<Value>; 0]);
}

#[test]
#[ignore = "needs a server, see docs/development.md"]
fn a_change_never_reaches_the_default_schema_after_a_reconnection() {
    let server = postgres();
    // Another test lists the schemas of the usual database.
    let connection = open(server.with(|server| server.database = Some("postgres".to_owned())));
    let enter = "SET search_path = other_schema";
    check_lost_schema(&server, &connection, "CREATE SCHEMA other_schema", enter);
}

/// A cancellation can reach another server behind the same address. The secret of
/// the connection then protects the statement with the same number.
#[test]
#[ignore = "needs a server, see docs/development.md"]
fn a_cancellation_needs_the_secret_of_the_connection() {
    /// The code of the request in the protocol.
    const CANCEL_REQUEST: i32 = 80_877_102;
    let server = postgres();
    let connection = server.connect();
    let session = connection.open_session(&Control::default()).unwrap();
    let id = server.session_id(&session);
    let Value::Integer(process) = id else {
        panic!("{id:?}");
    };
    let control = Control::default();
    thread::scope(|scope| {
        let running = scope.spawn(|| {
            let sleep = Statement::read(server.sql.sleep);
            let result = session.run(&sleep, 10, &control, &mut |_| {});
            result.map(drop)
        });
        wait_until(|| server.is_active(connection.main(), &id));
        let mut stream = TcpStream::connect(("127.0.0.1", server.port())).unwrap();
        for part in [16, CANCEL_REQUEST, i32::try_from(process).unwrap(), 0] {
            stream.write_all(&part.to_be_bytes()).unwrap();
        }
        // The server closes the connection after it read the request.
        stream.read_to_end(&mut Vec::new()).unwrap();
        thread::sleep(Duration::from_millis(300));
        assert!(server.is_active(connection.main(), &id));
        control.cancel();
        assert_eq!(running.join().unwrap(), Err(Error::Canceled));
    });
}
