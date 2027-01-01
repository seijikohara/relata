//! Tests of the edits of a table. They apply to all databases.

use yorozu_core::{
    ChangeSet, Connection, Control, Engine, Error, NewRow, Row, TableQuery, TableStructure, Value,
};

use crate::{
    servers::{rows, value, write},
    shared::structure,
};

/// The number of rows before the random edits.
const START_ROWS: i128 = 12;
/// The number of random edits of a round.
const EDITS: usize = 60;
const ROUNDS: u64 = 12;

/// Reads the complete table in the order of its key.
pub fn read(connection: &Connection, table: &TableStructure) -> Vec<Row> {
    let query = TableQuery::default();
    let page = connection
        .main()
        .table_page(table, &query, None, &Control::default())
        .unwrap();
    assert_eq!(page.next, None);
    page.rows
}

fn text(text: &str) -> Value {
    Value::Text(text.to_owned())
}

/// A generator that repeats the same numbers in every run.
struct Random(u64);

impl Random {
    /// Returns a number below `end`.
    fn below(&mut self, end: usize) -> usize {
        // The constants belong to the generator SplitMix64.
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut number = self.0;
        number = (number ^ (number >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        number = (number ^ (number >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        usize::try_from((number ^ (number >> 31)) % end as u64).unwrap()
    }

    fn value(&mut self, column: usize) -> Value {
        let texts = [
            "",
            "a",
            "A",
            "a ",
            "it's",
            "日本 😀",
            "\\' OR 1=1 --",
            "x\ny",
        ];
        match column {
            1 => text(texts[self.below(texts.len())]),
            _ if self.below(4) == 0 => Value::Null,
            _ => Value::Integer(self.below(3) as i128),
        }
    }
}

/// The expected content of the table after the edits. A new row has no number
/// yet.
#[derive(Clone, Default)]
struct Model {
    stored: Vec<(Row, Option<Row>)>,
    new: Vec<(NewRow, Row)>,
}

impl Model {
    /// Returns the rows without the numbers of the new rows.
    fn rows(&self) -> Vec<Row> {
        let stored = self.stored.iter().filter_map(|(_, row)| row.clone());
        let new = self.new.iter().map(|(_, row)| row.clone());
        stored.chain(new).collect()
    }
}

pub fn check_random_edits(connection: &Connection) {
    let session = connection.main();
    let (number, long_text) = match connection.engine() {
        Engine::MySql => ("int PRIMARY KEY AUTO_INCREMENT", "varchar(40)"),
        Engine::PostgreSql => (
            "int GENERATED ALWAYS AS IDENTITY PRIMARY KEY",
            "varchar(40)",
        ),
        Engine::Sqlite => (
            "INTEGER PRIMARY KEY AUTOINCREMENT",
            "varchar(40) COLLATE NOCASE",
        ),
        Engine::SqlServer => ("int IDENTITY PRIMARY KEY", "nvarchar(40)"),
    };
    write(
        session,
        &format!("CREATE TABLE edited (id {number}, name {long_text} NOT NULL, a int)"),
    );
    for n in 0..START_ROWS {
        write(
            session,
            &format!("INSERT INTO edited (name, a) VALUES ('row {n}', {n})"),
        );
    }
    let table = structure(connection, "edited");
    for round in 0..ROUNDS {
        let mut random = Random(round);
        let start = read(connection, &table);
        let mut changes = ChangeSet::new(connection.engine(), &table).unwrap();
        let mut model = Model {
            stored: start
                .iter()
                .map(|row| (row.clone(), Some(row.clone())))
                .collect(),
            new: Vec::new(),
        };
        let (mut past, mut future) = (Vec::new(), Vec::new());
        for _ in 0..EDITS {
            edit(
                &mut random,
                &mut changes,
                &mut model,
                &mut past,
                &mut future,
            );
        }
        let result = session.apply_changes(&changes, &Control::default());
        let applied = result.unwrap_or_else(|error| panic!("{error}\n{:#?}", changes.statements()));
        assert_eq!(without_numbers(read(connection, &table), &start), {
            let mut rows = model.rows();
            rows.sort_by_key(|row| format!("{row:?}"));
            rows
        });
        if round % 2 == 0 {
            let undo = applied.undo.unwrap();
            session.apply(undo, &Control::default()).unwrap();
            assert_eq!(read(connection, &table), start);
        }
    }
}

/// Removes the numbers of the rows that did not exist at the start.
fn without_numbers(rows: Vec<Row>, start: &[Row]) -> Vec<Row> {
    let mut rows: Vec<Row> = rows
        .into_iter()
        .map(|mut row| {
            if !start.iter().any(|old| old[0] == row[0]) {
                row[0] = Value::Null;
            }
            row
        })
        .collect();
    rows.sort_by_key(|row| format!("{row:?}"));
    rows
}

/// Makes one random edit in the set and in the model.
fn edit(
    random: &mut Random,
    changes: &mut ChangeSet,
    model: &mut Model,
    past: &mut Vec<Model>,
    future: &mut Vec<Model>,
) {
    let before = model.clone();
    let steps = changes.row_changes();
    let stored = random.below(model.stored.len().max(1));
    let new = random.below(model.new.len().max(1));
    let column = 1 + random.below(2);
    match random.below(10) {
        0 => {
            assert_eq!(changes.undo(), !past.is_empty());
            if let Some(last) = past.pop() {
                future.push(std::mem::replace(model, last));
            }
            return;
        }
        1 => {
            assert_eq!(changes.redo(), !future.is_empty());
            if let Some(next) = future.pop() {
                past.push(std::mem::replace(model, next));
            }
            return;
        }
        2 | 3 => {
            let (name, a) = (random.value(1), random.value(2));
            let id = changes.insert([(1, name.clone()), (2, a.clone())]);
            model.new.push((id, vec![Value::Null, name, a]));
        }
        4 if !model.new.is_empty() => {
            let value = random.value(column);
            let (id, row) = &mut model.new[new];
            changes.set_new(*id, column, value.clone());
            row[column] = value;
        }
        5 if !model.new.is_empty() => {
            let (id, _) = model.new.remove(new);
            changes.remove_new(id);
        }
        6 if !model.stored.is_empty() => {
            let (old, current) = &mut model.stored[stored];
            changes.delete(old).unwrap();
            *current = None;
        }
        7 if !model.stored.is_empty() => {
            let (old, current) = &mut model.stored[stored];
            changes.restore(old);
            *current = Some(old.clone());
        }
        _ if !model.stored.is_empty() => {
            let value = random.value(column);
            let (old, current) = &mut model.stored[stored];
            changes.set(old, column, value.clone()).unwrap();
            if let Some(current) = current {
                current[column] = value;
            }
        }
        _ => {}
    }
    // An edit without an effect is no step.
    if changes.row_changes() != steps {
        past.push(before);
        future.clear();
    }
}

pub fn check_conflicts(connection: &Connection) {
    let session = connection.main();
    let name = match connection.engine() {
        Engine::Sqlite => "varchar(20) COLLATE NOCASE",
        _ => "varchar(20)",
    };
    write(
        session,
        &format!("CREATE TABLE contested (id int NOT NULL PRIMARY KEY, name {name}, a int)"),
    );
    for row in ["1, 'one', 1", "2, 'two', 2", "3, 'three', NULL"] {
        write(session, &format!("INSERT INTO contested VALUES ({row})"));
    }
    let table = structure(connection, "contested");
    let start = read(connection, &table);
    let mut changes = ChangeSet::new(connection.engine(), &table).unwrap();
    changes.set(&start[0], 1, text("ONE")).unwrap();
    changes.set(&start[1], 1, text("TWO")).unwrap();
    changes.delete(&start[2]).unwrap();
    let apply = || session.apply_changes(&changes, &Control::default());
    let conflict = |index| Error::UnexpectedRowCount {
        index,
        expected: 1,
        actual: 0,
    };
    // Another user changes only the case, or replaces NULL.
    for (change, revert, index) in [
        ("name = 'Two' WHERE id = 2", "name = 'two' WHERE id = 2", 2),
        ("a = 0 WHERE id = 3", "a = NULL WHERE id = 3", 0),
        ("name = NULL WHERE id = 1", "name = 'one' WHERE id = 1", 1),
    ] {
        write(session, &format!("UPDATE contested SET {change}"));
        let before = read(connection, &table);
        assert_eq!(apply(), Err(conflict(index)), "{change}");
        assert_eq!(read(connection, &table), before);
        assert!(!session.is_in_transaction());
        write(session, &format!("UPDATE contested SET {revert}"));
    }
    // A change of another cell is no conflict, and the undo keeps it.
    write(session, "UPDATE contested SET a = 20 WHERE id = 2");
    let undo = apply().unwrap().undo.unwrap();
    write(session, "UPDATE contested SET a = 21 WHERE id = 2");
    session.apply(undo, &Control::default()).unwrap();
    let mut expected = start.clone();
    expected[1][2] = Value::Integer(21);
    assert_eq!(read(connection, &table), expected);

    // The undo stops if another user changed the same cell later.
    changes.restore(&start[2]);
    let undo = session
        .apply_changes(&changes, &Control::default())
        .unwrap()
        .undo
        .unwrap();
    write(session, "UPDATE contested SET name = 'other' WHERE id = 1");
    let before = read(connection, &table);
    let result = session.apply(undo, &Control::default());
    assert_eq!(result, Err(conflict(1)));
    assert_eq!(read(connection, &table), before);
}

/// Edits and deletes values of many types. Each item is a type and two values
/// in SQL.
pub fn check_types(connection: &Connection, types: &[[&str; 3]]) {
    let session = connection.main();
    let columns: Vec<String> = types
        .iter()
        .enumerate()
        .map(|(index, [name, ..])| format!("c{index} {name}"))
        .collect();
    write(
        session,
        &format!(
            "CREATE TABLE typed (id int NOT NULL PRIMARY KEY, {})",
            columns.join(", ")
        ),
    );
    for number in [1, 2] {
        let values: Vec<&str> = types.iter().map(|item| item[number]).collect();
        let values = values.join(", ");
        write(
            session,
            &format!("INSERT INTO typed VALUES ({number}, {values})"),
        );
    }
    write(session, "INSERT INTO typed (id) VALUES (3)");
    let table = structure(connection, "typed");
    let start = read(connection, &table);
    for (index, [name, ..]) in types.iter().enumerate() {
        let mut changes = ChangeSet::new(connection.engine(), &table).unwrap();
        let column = index + 1;
        for (row, new) in [(0, 1), (1, 2), (2, 0)] {
            let value = start[new][column].clone();
            changes.set(&start[row], column, value).unwrap();
        }
        let result = session.apply_changes(&changes, &Control::default());
        let applied = result.unwrap_or_else(|error| panic!("{name}: {error}"));
        let current: Vec<Value> = read(connection, &table)
            .into_iter()
            .map(|mut row| row.remove(column))
            .collect();
        let expected = [1, 2, 0].map(|row: usize| start[row][column].clone());
        assert_eq!(current, expected, "{name}");
        let result = session.apply(applied.undo.unwrap(), &Control::default());
        result.unwrap_or_else(|error| panic!("{name}: {error}"));
        assert_eq!(read(connection, &table), start, "{name}");
    }
    let mut changes = ChangeSet::new(connection.engine(), &table).unwrap();
    for row in &start {
        changes.delete(row).unwrap();
        changes.duplicate(row);
    }
    let applied = session
        .apply_changes(&changes, &Control::default())
        .unwrap();
    assert_eq!(read(connection, &table), start);
    session
        .apply(applied.undo.unwrap(), &Control::default())
        .unwrap();
    assert_eq!(read(connection, &table), start);
}

pub fn check_missing_values(connection: &Connection) {
    let session = connection.main();
    let version = session.info().version.as_str();
    let key = match connection.engine() {
        // MySQL 5.7 has no default with an expression.
        Engine::MySql if version.starts_with("5.") => "varchar(40) DEFAULT 'it''s'",
        Engine::MySql => "varchar(40) DEFAULT (uuid())",
        Engine::PostgreSql => "varchar(40) DEFAULT md5(random()::text)",
        Engine::Sqlite => "varchar(40) DEFAULT (hex(randomblob(8)))",
        Engine::SqlServer => "uniqueidentifier DEFAULT NEWID()",
    };
    write(
        session,
        &format!(
            "CREATE TABLE chosen (id {key} NOT NULL PRIMARY KEY, price decimal(10,2) DEFAULT 1.5, \
             sold date)"
        ),
    );
    let table = structure(connection, "chosen");
    let mut changes = ChangeSet::new(connection.engine(), &table).unwrap();
    changes.insert([(2, Value::DateTime("2026-12-31".to_owned()))]);
    let result = session.apply_changes(&changes, &Control::default());
    let undo = result.unwrap().undo.unwrap();
    let new = read(connection, &table);
    assert_eq!(new.len(), 1);
    assert!(!new[0][0].is_null());
    assert_eq!(new[0][2], Value::DateTime("2026-12-31".to_owned()));

    // The database rounds the price, so the undo needs the stored value.
    changes.finish();
    if connection.engine() != Engine::Sqlite {
        let price = Value::Decimal("2.999".to_owned());
        changes.set(&new[0], 1, price).unwrap();
        let result = session.apply_changes(&changes, &Control::default());
        let revert = result.unwrap().undo.unwrap();
        let rounded = Value::Decimal("3.00".to_owned());
        assert_eq!(read(connection, &table)[0][1], rounded);
        session.apply(revert, &Control::default()).unwrap();
    }
    assert_eq!(read(connection, &table), new);
    session.apply(undo, &Control::default()).unwrap();
    assert_eq!(rows(session, "SELECT 1 FROM chosen"), [] as [Row; 0]);
}

/// A new key also changes the rows of other tables. Some of the tables have no reference to
/// the table with the key.
pub fn check_new_keys(connection: &Connection) {
    let session = connection.main();
    let reference = "person int, FOREIGN KEY (person) REFERENCES";
    for statement in [
        "CREATE TABLE people (id int NOT NULL PRIMARY KEY)".to_owned(),
        format!("CREATE TABLE orders ({reference} people (id) ON UPDATE SET NULL)"),
        "CREATE TABLE members (person int NOT NULL PRIMARY KEY, \
         FOREIGN KEY (person) REFERENCES people (id) ON UPDATE CASCADE)"
            .to_owned(),
        format!("CREATE TABLE badges ({reference} members (person) ON UPDATE SET NULL)"),
        format!("CREATE TABLE visits ({reference} members (person) ON UPDATE CASCADE)"),
    ] {
        write(session, &statement);
    }
    for table in ["people", "orders", "members", "badges", "visits"] {
        write(session, &format!("INSERT INTO {table} VALUES (1)"));
    }
    let table = structure(connection, "people");
    let mut changes = ChangeSet::new(connection.engine(), &table).unwrap();
    let first = vec![Value::Integer(1)];
    changes.set(&first, 0, Value::Integer(2)).unwrap();
    let effects = changes.side_effects();
    let names: Vec<&str> = effects.iter().map(|key| key.table.name.as_str()).collect();
    assert_eq!(names, ["orders", "badges"]);

    let people = || {
        ["orders", "badges", "members", "visits"]
            .map(|table| value(session, &format!("SELECT person FROM {table}")))
    };
    let all = |person: i128| {
        let person = Value::Integer(person);
        [Value::Null, Value::Null, person.clone(), person]
    };
    let result = session.apply_changes(&changes, &Control::default());
    let undo = result.unwrap().undo.unwrap();
    assert_eq!(people(), all(2));
    // The review names exactly the tables that stay different after the undo.
    session.apply(undo, &Control::default()).unwrap();
    assert_eq!(people(), all(1));
}
