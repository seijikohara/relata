//! Compares a table of a server with a table of SQLite.

use std::fs;

use yorozu_core::{
    Column, Connection, Control, Difference, Engine, Event, Password, Profile, Property, ResultSet,
    Row, Statement, Target, compare_rows, compare_tables,
};

use crate::{
    servers::{events, rows_of, write},
    shared::structure,
};

fn read(connection: &Connection) -> (Vec<Column>, Vec<Row>) {
    let statement = Statement::read("SELECT * FROM compared");
    let (events, _) = events(connection.main(), &statement, usize::MAX).unwrap();
    let columns = events.iter().find_map(|event| match event {
        Event::Columns(columns) => Some(columns.to_vec()),
        _ => None,
    });
    (columns.unwrap(), rows_of(events))
}

/// The same table exists in both databases with the types of each database.
pub fn check_compare(connection: &Connection) {
    let folder = tempfile::tempdir().unwrap();
    let file = folder.path().join("other.db");
    fs::write(&file, "").unwrap();
    let profile = Profile::new(Target::Sqlite(file));
    let other = Connection::open(profile, Password::none(), &Control::default()).unwrap();

    let [flag, moment, real] = match connection.engine() {
        Engine::MySql => ["tinyint(1)", "datetime(6)", "double"],
        Engine::PostgreSql => ["boolean", "timestamp", "double precision"],
        Engine::Sqlite => ["boolean", "datetime", "double"],
        Engine::SqlServer => ["bit", "datetime2", "float"],
    };
    let create = |types: [&str; 3]| {
        let [flag, moment, real] = types;
        format!(
            "CREATE TABLE compared (id int NOT NULL PRIMARY KEY, flag {flag}, moment {moment}, \
             price decimal(20,4), ratio {real}, name varchar(20))"
        )
    };
    let [yes, no] = match connection.engine() {
        Engine::PostgreSql => ["true", "false"],
        _ => ["1", "0"],
    };
    let insert = |yes: &str, no: &str| {
        format!(
            "INSERT INTO compared VALUES \
             (1, {yes}, '2026-12-31 08:15:00', 1.5, 0.1, 'a'), \
             (2, {no}, '2026-12-31 08:15:00.120', 100, 1e20, ''), \
             (3, NULL, NULL, NULL, NULL, NULL)"
        )
    };
    write(connection.main(), &create([flag, moment, real]));
    write(connection.main(), &insert(yes, no));
    write(other.main(), &create(["boolean", "datetime", "real"]));
    write(other.main(), &insert("1", "0"));

    let key = ["id".to_owned()];
    let compare = || {
        let (left_columns, left_rows) = read(connection);
        let (right_columns, right_rows) = read(&other);
        let left = ResultSet {
            columns: &left_columns,
            rows: &left_rows,
            is_complete: true,
        };
        let right = ResultSet {
            columns: &right_columns,
            rows: &right_rows,
            is_complete: true,
        };
        compare_rows(left, right, &key).unwrap()
    };
    let comparison = compare();
    assert_eq!(comparison.changed, []);
    assert_eq!(comparison.equal, 3);

    write(other.main(), "UPDATE compared SET name = 'A' WHERE id = 1");
    write(other.main(), "UPDATE compared SET id = 4 WHERE id = 3");
    let comparison = compare();
    assert_eq!(comparison.changed.len(), 1);
    assert_eq!(comparison.changed[0].columns, [5]);
    assert_eq!(comparison.only_left.len(), 1);
    assert_eq!(comparison.only_right.len(), 1);

    write(other.main(), "ALTER TABLE compared ADD COLUMN extra int");
    let table = structure(connection, "compared");
    assert!(compare_tables(&table, &table).is_empty());
    let comparison = compare_tables(&table, &structure(&other, "compared"));
    assert_eq!(comparison.primary_key, None);
    for difference in &comparison.columns {
        if let Difference::Changed { properties, .. } = difference {
            assert_eq!(*properties, [Property::Type], "{difference:?}");
        }
    }
    let last = comparison.columns.last();
    assert!(matches!(
        last,
        Some(Difference::OnlyRight(column)) if column.name == "extra"
    ));
}
