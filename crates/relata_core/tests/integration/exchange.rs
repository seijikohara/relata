//! Writes tables into files, and reads them again.

use std::{fs, path::Path};

use relata_core::{
    ChangeSet, Connection, Control, Engine, Error, Format, Import, ImportOptions, InsertTarget,
    Statement, TableQuery, Value, plan_script,
};

use crate::{
    changes::read,
    servers::{ROW_COUNT, change, rows, value, write},
    shared::structure,
};

fn names(folder: &Path) -> Vec<String> {
    let entries = fs::read_dir(folder).unwrap();
    entries
        .map(|entry| entry.unwrap().file_name().into_string().unwrap())
        .collect()
}

/// Copies a table with each format that a program can read again.
pub fn check_copy(connection: &Connection) {
    let session = connection.main();
    let control = Control::default();
    let [number, flag, moment, bytes, long] = match connection.engine() {
        Engine::MySql => [
            "int AUTO_INCREMENT",
            "tinyint(1)",
            "datetime(6)",
            "blob",
            "text",
        ],
        Engine::PostgreSql => [
            "int GENERATED ALWAYS AS IDENTITY",
            "boolean",
            "timestamp",
            "bytea",
            "text",
        ],
        Engine::Sqlite => ["integer", "boolean", "datetime", "blob", "text"],
        Engine::SqlServer => [
            "int IDENTITY",
            "bit",
            "datetime2",
            "varbinary(max)",
            "nvarchar(max)",
        ],
    };
    for name in ["original", "copied"] {
        write(
            session,
            &format!(
                "CREATE TABLE {name} (id {number} NOT NULL PRIMARY KEY, flag {flag}, \
                 moment {moment}, price decimal(20,4), data {bytes}, name {long})"
            ),
        );
    }
    let table = structure(connection, "original");
    let copy = structure(connection, "copied");
    let mut changes = ChangeSet::new(connection.engine(), &table).unwrap();
    let text = |text: &str| Value::Text(text.to_owned());
    for (id, name) in [
        text("it's \"q\", \\ | <b>"),
        text(""),
        text("a\r\nb\n\tc"),
        text(" 日本 "),
        text("NULL"),
        Value::Null,
    ]
    .into_iter()
    .enumerate()
    {
        let moment = Value::DateTime(format!("2026-12-31 08:15:00.12000{id}"));
        let is_null = name.is_null();
        let or_null = |value: Value| if is_null { Value::Null } else { value };
        changes.insert([
            (0, Value::Integer(id as i128 + 5)),
            (1, or_null(Value::Bool(id % 2 == 0))),
            (2, or_null(moment)),
            (3, or_null(Value::Decimal(format!("{id}.5")))),
            (4, or_null(Value::Bytes(vec![0, 255, id as u8]))),
            (5, name),
        ]);
    }
    session.apply_changes(&changes, &control).unwrap();
    let expected = read(connection, &table);
    assert_eq!(expected.len(), 6);

    let folder = tempfile::tempdir().unwrap();
    let path = folder.path().join("rows");
    let export = |format: &Format| {
        fs::write(&path, "old").unwrap();
        let count = session.export_table(
            &table,
            &TableQuery::default(),
            format,
            &path,
            &control,
            &mut |_| {},
        );
        assert_eq!(count, Ok(6));
        assert_eq!(names(folder.path()), ["rows"]);
    };
    for format in [Format::Csv, Format::Tsv] {
        export(&format);
        let options = ImportOptions::guess(&path, &copy).unwrap();
        let import = Import::new(connection.engine(), &copy, &path, options).unwrap();
        let check = import.check(&control, &mut |_| {}).unwrap();
        assert_eq!(check.problems, []);
        assert_eq!(session.import(&import, &control, &mut |_| {}), Ok(6));
        assert_eq!(read(connection, &copy), expected, "{format:?}");
        write(session, "DELETE FROM copied");

        let mut changes = ChangeSet::new(connection.engine(), &copy).unwrap();
        let rows = import.read_rows(&control).unwrap();
        assert_eq!(rows.add_to(&mut changes), Ok(6));
        session.apply_changes(&changes, &control).unwrap();
        assert_eq!(read(connection, &copy), expected, "{format:?}");
        write(session, "DELETE FROM copied");
    }
    export(&Format::Insert(InsertTarget::of_table(
        connection.engine(),
        &copy,
    )));
    let script = fs::read_to_string(&path).unwrap();
    for item in plan_script(connection.engine(), &script, 0..script.len(), true) {
        session
            .run(&item.statement, 1, &control, &mut |_| {})
            .unwrap();
    }
    assert_eq!(read(connection, &copy), expected);
}

/// Uses the table `numbers` with many rows.
pub fn check_large_files(connection: &Connection) {
    let session = connection.main();
    let folder = tempfile::tempdir().unwrap();
    let path = folder.path().join("numbers.csv");
    let statement = Statement::read("SELECT n, label FROM numbers ORDER BY n");
    let mut progress = Vec::new();
    let control = Control::default();
    let on_progress = &mut |count| progress.push(count);
    let count = session.export(&statement, &Format::Csv, &path, &control, on_progress);
    let total = u64::try_from(ROW_COUNT).unwrap();
    assert_eq!(count, Ok(total));
    assert!(progress.len() > 1 && progress.is_sorted(), "{progress:?}");
    let content = fs::read_to_string(&path).unwrap();
    assert_eq!(content.lines().count() as u64, total + 1);

    // A cancellation keeps the old file.
    let control = Control::default();
    let on_progress = &mut |_| control.cancel();
    let result = session.export(&statement, &Format::Json, &path, &control, on_progress);
    assert_eq!(result, Err(Error::Canceled));
    assert_eq!(names(folder.path()), ["numbers.csv"]);
    assert_eq!(fs::read_to_string(&path).unwrap(), content);

    write(
        session,
        "CREATE TABLE imported (n int NOT NULL PRIMARY KEY, label varchar(40) NOT NULL)",
    );
    let table = structure(connection, "imported");
    let import = |path: &Path| {
        let options = ImportOptions::guess(path, &table).unwrap();
        Import::new(connection.engine(), &table, path, options).unwrap()
    };
    let count = || value(session, "SELECT COUNT(*) FROM imported");
    let control = Control::default();
    let on_progress = &mut |_| control.cancel();
    let result = session.import(&import(&path), &control, on_progress);
    assert_eq!(result, Err(Error::Canceled));
    assert_eq!(count(), Value::Integer(0));

    let control = Control::default();
    let result = session.import(&import(&path), &control, &mut |_| {});
    assert_eq!(result, Ok(total));
    assert_eq!(
        rows(session, "SELECT n, label FROM imported ORDER BY n"),
        rows(session, "SELECT n, label FROM numbers ORDER BY n")
    );

    // One wrong row at the end discards all rows.
    write(session, "DELETE FROM imported");
    fs::write(&path, format!("{content}x,y\n")).unwrap();
    let result = session.import(&import(&path), &control, &mut |_| {});
    let Err(Error::InvalidRow(problem)) = result else {
        panic!("{result:?}");
    };
    assert_eq!(problem.line, total + 2);
    assert_eq!(count(), Value::Integer(0));
    fs::write(&path, "n,label\n1,a\n2,b\n1,c\n").unwrap();
    let error = session.import(&import(&path), &control, &mut |_| {});
    let Err(Error::Server(error)) = error else {
        panic!("{error:?}");
    };
    let detail = error.detail.unwrap();
    assert!(detail.contains("lines 2 to 4 of the file"), "{detail}");
    assert_eq!(count(), Value::Integer(0));
    // The session still works.
    let result = session.apply(
        vec![change("INSERT INTO imported VALUES (1, 'a')", Some(1))],
        &control,
    );
    assert_eq!(result, Ok(()));
}
