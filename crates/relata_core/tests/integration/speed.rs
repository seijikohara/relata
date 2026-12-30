//! Prints how long the usual operations take. Run it with `--release`.

use std::{
    fs, thread,
    time::{Duration, Instant},
};

use relata_core::{
    Access, Catalog, Column, ColumnDefinition, Connection, Control, Direction, Engine, Error,
    Event, Filter, ForeignKey, Format, Import, ImportOptions, InsertTarget, Kind, Password,
    Profile, ResultSet, Row, Session, Statement, TableName, TableQuery, TableStructure, Target,
    Value, compare_rows,
};

use crate::servers::{Files, mysql, postgres, write};

/// A table with the ten digits. The databases have no common function for a
/// series of numbers.
const TENS: &str = "(SELECT 0 AS d UNION ALL SELECT 1 UNION ALL SELECT 2 UNION ALL SELECT 3 \
                    UNION ALL SELECT 4 UNION ALL SELECT 5 UNION ALL SELECT 6 UNION ALL SELECT 7 \
                    UNION ALL SELECT 8 UNION ALL SELECT 9)";
const ROWS: u64 = 500_000;
const TABLES: usize = 200;

fn milliseconds(time: Duration) -> f64 {
    time.as_secs_f64() * 1_000.0
}

fn report(name: &str, operation: &str, time: Duration) {
    println!("{name:<12} {operation:<44} {:>9.1} ms", milliseconds(time));
}

/// Runs a statement, and returns the number of rows, the time until the first
/// rows, and the total time.
fn read(session: &Session, text: &str, limit: usize) -> (usize, Duration, Duration) {
    let start = Instant::now();
    let mut first = None;
    let mut count = 0;
    session
        .run(
            &Statement::read(text),
            limit,
            &Control::default(),
            &mut |event| {
                if let Event::Rows(rows) = event {
                    first.get_or_insert_with(|| start.elapsed());
                    count += rows.len();
                }
            },
        )
        .unwrap();
    (count, first.unwrap(), start.elapsed())
}

/// Writes a table into a file, and reads the file into another table.
fn exchange(name: &str, session: &Session, table: &TableStructure) {
    let control = Control::default();
    let folder = tempfile::tempdir().unwrap();
    let path = folder.path().join("sales");
    let query = TableQuery::default();
    let engine = session.engine();
    for (operation, format) in [
        (
            "write 500,000 rows as INSERT",
            Format::Insert(InsertTarget::of_table(engine, table)),
        ),
        ("write 500,000 rows as JSON", Format::Json),
        ("write 500,000 rows as CSV", Format::Csv),
    ] {
        let start = Instant::now();
        let count = session.export_table(table, &query, &format, &path, &control, &mut |_| {});
        assert_eq!(count, Ok(ROWS));
        report(name, operation, start.elapsed());
    }
    write(session, "DELETE FROM sales");
    let start = Instant::now();
    let options = ImportOptions::guess(&path, table).unwrap();
    report(name, "guess the options of the CSV", start.elapsed());
    let import = Import::new(engine, table, &path, options).unwrap();
    let start = Instant::now();
    let check = import.check(&control, &mut |_| {}).unwrap();
    assert_eq!((check.rows, check.problem_count), (ROWS, 0));
    report(name, "check 500,000 rows", start.elapsed());
    let start = Instant::now();
    let count = session.import(&import, &control, &mut |_| {});
    assert_eq!(count, Ok(ROWS));
    report(name, "import 500,000 rows", start.elapsed());
}

fn measure(name: &str, open: impl Fn() -> Connection, schema: &str, sleep: Option<&str>) {
    let start = Instant::now();
    let connection = open();
    report(name, "connect", start.elapsed());
    let session = connection.main();
    write(
        session,
        "CREATE TABLE sales (id int NOT NULL PRIMARY KEY, name varchar(60) NOT NULL, \
         amount decimal(12,2) NOT NULL, sold date NOT NULL, note varchar(60))",
    );
    write(
        session,
        &format!(
            "INSERT INTO sales SELECT id, 'a name of a customer', id * 1.25, '2026-12-31', NULL \
             FROM (SELECT f.d * 100000 + e.d * 10000 + a.d * 1000 + b.d * 100 + c.d * 10 + g.d \
             AS id FROM {TENS} AS f, {TENS} AS e, {TENS} AS a, {TENS} AS b, {TENS} AS c, \
             {TENS} AS g WHERE f.d < 5) AS numbers"
        ),
    );
    for number in 0..TABLES {
        write(
            session,
            &format!("CREATE TABLE t{number} (id int NOT NULL PRIMARY KEY, a int, b varchar(9))"),
        );
    }

    let start = Instant::now();
    assert_eq!(read(session, "SELECT 1", 1).0, 1);
    report(name, "run SELECT 1", start.elapsed());
    let (count, first, total) = read(session, "SELECT * FROM sales", 1_000);
    assert_eq!(count, 1_000);
    report(name, "first 1,000 of 500,000 rows", total);
    let start = Instant::now();
    read(session, "SELECT 1", 1);
    report(name, "SELECT 1 after a paused result", start.elapsed());
    let (count, _, total) = read(session, "SELECT * FROM sales", usize::MAX);
    assert_eq!(count as u64, ROWS);
    report(name, "first rows of a result", first);
    report(name, "500,000 rows with 5 columns", total);

    let control = Control::default();
    let start = Instant::now();
    session.relations(schema, &control).unwrap();
    report(name, "names of 201 tables", start.elapsed());
    let start = Instant::now();
    session.columns(schema, &control).unwrap();
    report(name, "columns of 201 tables", start.elapsed());
    let table = TableName {
        schema: schema.to_owned(),
        name: "sales".to_owned(),
    };
    let start = Instant::now();
    let table = session.table(&table, &control).unwrap();
    report(name, "structure of a table", start.elapsed());

    let query = TableQuery {
        order: vec![("id".to_owned(), Direction::Ascending)],
        ..TableQuery::default()
    };
    let start = Instant::now();
    let mut page = session.table_page(&table, &query, None, &control).unwrap();
    report(name, "first page", start.elapsed());
    for _ in 0..100 {
        page = session
            .table_page(&table, &query, page.next.as_ref(), &control)
            .unwrap();
    }
    let start = Instant::now();
    session
        .table_page(&table, &query, page.next.as_ref(), &control)
        .unwrap();
    report(name, "page 102", start.elapsed());
    let start = Instant::now();
    let count = session.count_rows(&table, &Filter::default(), &control);
    assert_eq!(count, Ok(ROWS));
    report(name, "count 500,000 rows", start.elapsed());

    exchange(name, session, &table);

    if let Some(sleep) = sleep {
        let canceled = thread::scope(|scope| {
            let canceled = scope.spawn(|| {
                thread::sleep(Duration::from_millis(300));
                control.cancel();
                Instant::now()
            });
            let statement = Statement {
                text: sleep.to_owned(),
                access: Access::Read,
            };
            let result = session.run(&statement, 1, &control, &mut |_| {});
            assert_eq!(result.map(drop), Err(Error::Canceled));
            canceled.join().unwrap()
        });
        report(name, "cancel a statement", canceled.elapsed());
    }
    let start = Instant::now();
    assert!(connection.close());
    report(name, "close", start.elapsed());
}

#[test]
#[ignore = "measures the speed, see docs/development.md"]
fn of_sqlite() {
    let folder = Files::new();
    let file = folder.path("speed.db");
    fs::write(&file, "").unwrap();
    let profile = Profile::new(Target::Sqlite(file));
    let open = || Connection::open(profile.clone(), Password::none(), &Control::default()).unwrap();
    measure("SQLite", open, "main", None);
}

#[test]
#[ignore = "measures the speed, see docs/development.md"]
fn of_my_server() {
    let server = mysql();
    let schema = crate::servers::DATABASE;
    measure("MySQL", || server.connect(), schema, Some(server.sql.sleep));
}

#[test]
#[ignore = "measures the speed, see docs/development.md"]
fn of_postgre_server() {
    let server = postgres();
    let sleep = Some(server.sql.sleep);
    measure("PostgreSQL", || server.connect(), "public", sleep);
}

/// Completes names in a database with 1,000 tables and 20,000 columns.
#[test]
#[ignore = "measures the speed, see docs/development.md"]
fn of_suggestions() {
    const CATALOG_TABLES: usize = 1_000;
    const COLUMNS: usize = 20;
    let name = |index: usize| TableName {
        schema: "shop".to_owned(),
        name: format!("table_{index}"),
    };
    let column = |index: usize| ColumnDefinition {
        name: format!("column_{index}"),
        type_name: "varchar(20)".to_owned(),
        kind: Kind::Text,
        is_nullable: true,
        default: None,
        generated: None,
        is_auto_increment: false,
        comment: None,
    };
    let tables = (0..CATALOG_TABLES).map(|table| {
        let columns = (0..COLUMNS).map(|index| column(table * COLUMNS + index));
        (name(table), columns.collect())
    });
    // Each table refers to the table before it.
    let keys = (1..CATALOG_TABLES).map(|table| ForeignKey {
        name: String::new(),
        table: name(table),
        columns: vec![format!("column_{}", table * COLUMNS)],
        target: name(table - 1),
        target_columns: vec![format!("column_{}", (table - 1) * COLUMNS)],
        on_update: String::new(),
        on_delete: String::new(),
    });
    let mut catalog = Catalog::new(Engine::PostgreSql, vec!["shop".to_owned()]);
    catalog.set_schema("shop", tables.collect(), keys.collect());
    for (text, first) in [
        ("SELECT col", "column_0"),
        ("SELECT * FROM ", "table_0"),
        ("SELECT * FROM table_500 JOIN ", "table_499"),
        (
            "SELECT * FROM table_500 JOIN table_501 ON ",
            "table_501.column_10020 = table_500.column_10000",
        ),
    ] {
        const ROUNDS: u32 = 20;
        let start = Instant::now();
        for _ in 0..ROUNDS {
            let suggestions = catalog.suggest(text, text.len());
            assert_eq!(suggestions.candidates[0].insert, first);
        }
        report("suggest", text, start.elapsed() / ROUNDS);
    }
}

/// Compares two results with 100,000 rows. Each value has another form on the
/// other side.
#[test]
#[ignore = "measures the speed, see docs/development.md"]
fn of_comparisons() {
    const RESULT_ROWS: i128 = 100_000;
    let column = |name: &str, kind: Kind| Column {
        name: name.to_owned(),
        type_name: String::new(),
        kind,
    };
    let columns = [
        column("id", Kind::Integer),
        column("price", Kind::Decimal),
        column("time", Kind::DateTime),
        column("name", Kind::Text),
    ];
    let rows = |zeros: &str| -> Vec<Row> {
        let row = |id: i128| -> Row {
            [
                Value::Integer(id),
                Value::Decimal(format!("{id}.5{zeros}")),
                Value::DateTime(format!("2026-12-31 08:15:00.5{zeros}")),
                Value::Text(format!("name {id}")),
            ]
            .into()
        };
        (0..RESULT_ROWS).map(row).collect()
    };
    let (left, right) = (rows(""), rows("00"));
    let result = |rows| ResultSet {
        columns: &columns,
        rows,
        is_complete: true,
    };
    let start = Instant::now();
    let comparison = compare_rows(result(&left), result(&right), &["id".to_owned()]).unwrap();
    report("compare", "100,000 rows with 4 columns", start.elapsed());
    assert_eq!(comparison.equal, left.len());
}
