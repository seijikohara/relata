use super::*;
use crate::{DistantReference, Index, Kind};

fn column(name: &str, kind: Kind, type_name: &str) -> ColumnDefinition {
    ColumnDefinition {
        name: name.to_owned(),
        type_name: type_name.to_owned(),
        kind,
        is_nullable: name != "id",
        default: None,
        generated: None,
        is_auto_increment: name == "id",
        comment: None,
    }
}

/// Returns the table `s.t` with the columns `id`, `name`, and `total`. The
/// database calculates the last one.
fn table() -> TableStructure {
    let mut total = column("total", Kind::Integer, "int");
    total.generated = Some("id * 2".to_owned());
    TableStructure {
        name: TableName {
            schema: "s".to_owned(),
            name: "t".to_owned(),
        },
        kind: RelationKind::Table,
        comment: None,
        columns: vec![
            column("id", Kind::Integer, "int"),
            column("name", Kind::Text, "varchar(20)"),
            total,
        ],
        primary_key: vec!["id".to_owned()],
        indexes: Vec::new(),
        foreign_keys: Vec::new(),
        referenced_by: Vec::new(),
        distant_references: Vec::new(),
        triggers: Vec::new(),
        has_conflict_rules: false,
    }
}

fn text(text: &str) -> Value {
    Value::Text(text.to_owned())
}

fn row(id: i128, name: &str) -> Row {
    vec![Value::Integer(id), text(name), Value::Integer(id * 2)]
}

fn changes(engine: Engine) -> ChangeSet {
    ChangeSet::new(engine, &table()).unwrap()
}

#[test]
fn the_key_identifies_a_row() {
    let changes = changes(Engine::Sqlite);
    assert!(changes.is_same_row(&row(1, "a"), &row(1, "b")));
    assert!(!changes.is_same_row(&row(1, "a"), &row(2, "a")));
    let mut unknown = row(1, "a");
    unknown[0] = Value::Null;
    assert!(!changes.is_same_row(&unknown, &unknown));
}

fn texts(changes: &ChangeSet) -> Vec<String> {
    let statements = changes.statements().into_iter();
    statements
        .map(|change| change.text.replace(['"', '`', '[', ']'], ""))
        .collect()
}

#[test]
fn a_cell_with_its_old_value_is_not_a_change() {
    let mut changes = changes(Engine::PostgreSql);
    let ann = row(1, "Ann");
    changes.set(&ann, 1, text("Bob")).unwrap();
    assert_eq!(changes.state(&ann), RowState::Updated);
    assert_eq!(changes.value(&ann, 1), Some(&text("Bob")));
    assert_eq!(changes.value(&ann, 0), None);
    changes.set(&ann, 1, text("Ann")).unwrap();
    assert!(changes.is_empty());
    assert_eq!(changes.state(&ann), RowState::Unchanged);
    // The user can still undo the last edit.
    assert!(changes.undo());
    assert_eq!(changes.value(&ann, 1), Some(&text("Bob")));
}

#[test]
fn undo_and_redo_follow_the_steps() {
    let mut changes = changes(Engine::PostgreSql);
    let (ann, bob) = (row(1, "Ann"), row(2, "Bob"));
    changes.set(&ann, 1, text("A")).unwrap();
    changes.delete(&ann).unwrap();
    // A new value has no effect on a deleted row.
    changes.set(&ann, 1, text("B")).unwrap();
    assert_eq!(changes.state(&ann), RowState::Deleted);
    let new = changes.insert([(1, text("Cid"))]);
    changes.set_new(new, 1, text("Dan"));
    let complete = changes.clone();
    changes.together(|changes| {
        changes.set(&bob, 1, text("B")).unwrap();
        changes.remove_new(new);
        changes.restore(&ann);
    });
    assert_eq!(changes.summary().updated, 1);
    assert!(changes.undo());
    assert_eq!(changes.entries, complete.entries);
    for _ in 0..4 {
        assert!(changes.undo());
    }
    assert!(changes.is_empty() && !changes.can_undo() && !changes.undo());
    for _ in 0..4 {
        assert!(changes.redo());
    }
    assert_eq!(changes.entries, complete.entries);
    // A new edit ends the redo.
    changes.delete(&bob).unwrap();
    assert!(!changes.can_redo() && !changes.redo());

    let before = changes.entries.clone();
    changes.clear();
    assert!(changes.is_empty());
    assert!(changes.undo());
    assert_eq!(changes.entries, before);
    changes.finish();
    assert!(changes.is_empty() && !changes.can_undo() && !changes.can_redo());
}

#[test]
fn the_condition_contains_the_old_values() {
    let mut changes = changes(Engine::PostgreSql);
    changes.insert([(1, text("New"))]);
    changes.insert([]);
    changes.set(&row(2, "Bob"), 1, Value::Null).unwrap();
    changes.set(&row(3, "Cid"), 0, Value::Integer(9)).unwrap();
    changes.delete(&row(1, "Ann")).unwrap();
    assert_eq!(
        texts(&changes),
        [
            "DELETE FROM s.t WHERE id = 1 AND name = 'Ann'",
            "UPDATE s.t SET name = NULL WHERE id = 2 AND name = 'Bob'",
            "UPDATE s.t SET id = 9 WHERE id = 3",
            "INSERT INTO s.t (name) VALUES ('New')",
            "INSERT INTO s.t DEFAULT VALUES",
        ]
    );
    let statements = changes.statements();
    assert!(statements.iter().all(|item| item.expected_rows == Some(1)));
    let preview = changes.undo_preview();
    let preview: Vec<String> = preview.iter().map(|text| text.replace('"', "")).collect();
    assert_eq!(
        preview,
        [
            "DELETE FROM s.t WHERE id = …",
            "DELETE FROM s.t WHERE id = …",
            "UPDATE s.t SET id = 3 WHERE id = 9",
            "UPDATE s.t SET name = 'Bob' WHERE id = 2 AND name IS NULL",
            "INSERT INTO s.t (id, name) OVERRIDING SYSTEM VALUE VALUES (1, 'Ann')",
        ]
    );
}

#[test]
fn a_comparison_of_texts_is_exact() {
    let update = |engine| {
        let mut changes = changes(engine);
        changes.set(&row(1, "a"), 1, text("b")).unwrap();
        texts(&changes).remove(0)
    };
    assert_eq!(
        update(Engine::MySql),
        "UPDATE s.t SET name = 'b' WHERE id = 1 AND \
         CAST(CONVERT(name USING utf8mb4) AS BINARY) = CAST('a' AS BINARY)"
    );
    assert_eq!(
        update(Engine::Sqlite),
        "UPDATE s.t SET name = 'b' WHERE id = 1 AND name = 'a' COLLATE BINARY"
    );
    assert_eq!(
        update(Engine::SqlServer),
        "UPDATE s.t SET name = N'b' WHERE id = 1 AND \
         CAST(CAST(name AS nvarchar(max)) AS varbinary(max)) = CAST(N'a' AS varbinary(max))"
    );
}

#[test]
fn sql_server_needs_a_setting_for_its_numbers() {
    let mut changes = changes(Engine::SqlServer);
    let ann = row(1, "Ann");
    assert_eq!(
        changes.set(&ann, 0, Value::Integer(2)),
        Err(NotEditable::Identity("id".to_owned()))
    );
    changes.delete(&ann).unwrap();
    assert_eq!(
        changes.undo_preview(),
        [
            "SET IDENTITY_INSERT [s].[t] ON; INSERT INTO [s].[t] ([id], [name]) \
             VALUES (1, N'Ann'); DECLARE @rows bigint = ROWCOUNT_BIG(); \
             SET IDENTITY_INSERT [s].[t] OFF; SELECT TOP (@rows) 1 AS added FROM [s].[t]"
        ]
    );
    let writer = changes.writer();
    let name = text("Ann");
    assert_eq!(
        writer.insert_returning(&vec![(1, &name)], &[0]).unwrap(),
        "DECLARE @added TABLE ([id] int); INSERT INTO [s].[t] ([name]) \
         OUTPUT INSERTED.[id] INTO @added VALUES (N'Ann'); SELECT [id] FROM @added"
    );
    assert_eq!(
        writer.insert_returning(&Vec::new(), &[0]).unwrap(),
        "DECLARE @added TABLE ([id] int); INSERT INTO [s].[t] \
         OUTPUT INSERTED.[id] INTO @added DEFAULT VALUES; SELECT [id] FROM @added"
    );
}

#[test]
fn a_type_without_a_comparison_has_another_condition() {
    let mut table = table();
    let mut same = |engine, column: ColumnDefinition, value: Value| {
        table.columns[1] = column;
        let writer = Writer {
            engine,
            table: &table,
        };
        writer.condition(&Vec::new(), &vec![(1, &value)])
    };
    let bytes = || Value::Bytes(vec![0, 255]);
    assert_eq!(
        same(
            Engine::PostgreSql,
            column("a", Kind::Array, "boolean[]"),
            Value::Array(vec![Value::Bool(true)])
        ),
        "\"a\"::text = '{true}'::boolean[]::text"
    );
    assert_eq!(
        same(Engine::MySql, column("a", Kind::Bytes, "point"), bytes()),
        "HEX(`a`) = '00FF'"
    );
    assert_eq!(
        same(
            Engine::MySql,
            column("a", Kind::Bytes, "binary(2)"),
            bytes()
        ),
        "`a` = x'00ff'"
    );
    assert_eq!(
        same(
            Engine::SqlServer,
            column("a", Kind::Bytes, "image"),
            bytes()
        ),
        "CAST([a] AS varbinary(max)) = 0x00ff"
    );
}

#[test]
fn a_row_needs_a_key() {
    let mut other = table();
    other.primary_key.clear();
    let new = |table: &TableStructure| ChangeSet::new(Engine::MySql, table);
    assert_eq!(new(&other), Err(NotEditable::NoKey(other.name.clone())));
    let index = |column: &str, condition: Option<&str>| Index {
        name: "i".to_owned(),
        columns: vec![column.to_owned()],
        is_unique: true,
        is_primary: false,
        method: "btree".to_owned(),
        condition: condition.map(str::to_owned),
    };
    // The column `name` accepts NULL. The other indexes do not contain every
    // row or the complete value.
    other.indexes = vec![
        index("name", None),
        index("id", Some("id > 5")),
        index("id(3)", None),
        index("(id + 1)", None),
    ];
    assert_eq!(new(&other), Err(NotEditable::NoKey(other.name.clone())));
    other.indexes.push(index("id DESC", None));
    assert_eq!(new(&other).unwrap().key, [0]);

    other.kind = RelationKind::View;
    let reason = new(&other).unwrap_err().to_string();
    assert_eq!(
        reason,
        "s.t is a view, so it has no rows of its own. Edit the rows of its tables."
    );
    let mut changes = changes(Engine::Sqlite);
    let missing = vec![Value::Null, text("a"), Value::Null];
    assert_eq!(changes.delete(&missing), Err(NotEditable::MissingKey));
    assert_eq!(
        changes.set(&row(1, "a"), 2, Value::Integer(1)),
        Err(NotEditable::Generated("total".to_owned()))
    );
    assert_eq!(
        changes.set(&row(1, "a"), 3, Value::Null),
        Err(NotEditable::OtherColumns)
    );
    assert_eq!(
        changes.delete(&vec![Value::Integer(1)]),
        Err(NotEditable::OtherColumns)
    );
}

#[test]
fn a_copy_has_the_new_values_and_no_number() {
    let mut changes = changes(Engine::MySql);
    let ann = row(1, "Ann");
    changes.set(&ann, 1, text("Bob")).unwrap();
    let copy = changes.duplicate(&ann);
    let rows: Vec<_> = changes.new_rows().collect();
    assert_eq!(rows, [(copy, [None, Some(text("Bob")), None].as_slice())]);
    changes.use_default(copy, 1);
    // The database calculates this column.
    changes.set_new(copy, 2, Value::Integer(5));
    let rows: Vec<_> = changes.new_rows().collect();
    assert_eq!(rows, [(copy, [None, None, None].as_slice())]);
}

#[test]
fn the_confirmation_shows_the_values() {
    let mut changes = changes(Engine::MySql);
    changes.set(&row(1, "Ann"), 1, text("Bob")).unwrap();
    changes.insert([(1, text("Cid"))]);
    let rows = changes.row_changes();
    assert_eq!(
        rows[0],
        RowChange {
            kind: ChangeKind::Update,
            key: vec![("id".to_owned(), Value::Integer(1))],
            cells: vec![CellChange {
                column: "name".to_owned(),
                before: Some(text("Ann")),
                after: Some(text("Bob")),
            }],
        }
    );
    assert_eq!((rows[1].kind, rows[1].cells.len()), (ChangeKind::Insert, 3));
    assert_eq!(rows[1].cells[0].after, None);
}

#[test]
fn a_child_is_deleted_before_its_parent() {
    let mut folders = table();
    folders.columns[1] = column("parent", Kind::Integer, "int");
    folders.foreign_keys = vec![ForeignKey {
        name: "f".to_owned(),
        table: folders.name.clone(),
        columns: vec!["parent".to_owned()],
        target: folders.name.clone(),
        target_columns: vec!["id".to_owned()],
        on_update: "NO ACTION".to_owned(),
        on_delete: "CASCADE".to_owned(),
    }];
    folders.referenced_by = folders.foreign_keys.clone();
    let mut changes = ChangeSet::new(Engine::MySql, &folders).unwrap();
    assert_eq!(changes.side_effects(), [] as [&ForeignKey; 0]);
    let folder = |id, parent: Option<i128>| -> Row {
        let parent = parent.map_or(Value::Null, Value::Integer);
        vec![Value::Integer(id), parent, Value::Null]
    };
    // The folders 5 and 6 refer to each other, and 7 refers to itself.
    for row in [
        folder(1, None),
        folder(2, Some(1)),
        folder(3, Some(2)),
        folder(4, Some(1)),
        folder(5, Some(6)),
        folder(6, Some(5)),
        folder(7, Some(7)),
    ] {
        changes.delete(&row).unwrap();
    }
    let keys: Vec<String> = changes
        .row_changes()
        .iter()
        .map(|change| change.key[0].1.to_string())
        .collect();
    assert_eq!(keys, ["3", "4", "7", "2", "1", "5", "6"]);
    assert_eq!(changes.side_effects().len(), 1);
}

#[test]
fn a_new_key_can_empty_the_references_of_other_tables() {
    for (action, is_lost) in [
        ("SET NULL", true),
        ("SET DEFAULT", true),
        // The undo starts the same action again, so the other rows also go back.
        ("CASCADE", false),
        ("NO ACTION", false),
        ("RESTRICT", false),
    ] {
        let mut people = table();
        people.referenced_by = vec![ForeignKey {
            name: "f".to_owned(),
            table: TableName {
                schema: "s".to_owned(),
                name: "orders".to_owned(),
            },
            columns: vec!["person".to_owned()],
            target: people.name.clone(),
            // SQLite returns the name as the reference writes it.
            target_columns: vec!["ID".to_owned()],
            on_update: action.to_owned(),
            on_delete: "NO ACTION".to_owned(),
        }];
        let mut changes = ChangeSet::new(Engine::Sqlite, &people).unwrap();
        changes.set(&row(1, "Ann"), 1, text("Bob")).unwrap();
        assert_eq!(changes.side_effects(), [] as [&ForeignKey; 0], "{action}");
        changes.set(&row(2, "Cid"), 0, Value::Integer(9)).unwrap();
        assert_eq!(
            changes.side_effects().len(),
            usize::from(is_lost),
            "{action}"
        );
        changes.restore(&row(2, "Cid"));
        changes.delete(&row(2, "Cid")).unwrap();
        assert_eq!(changes.side_effects(), [] as [&ForeignKey; 0], "{action}");
    }
}

#[test]
fn a_new_value_reaches_distant_references_and_generated_columns() {
    let name = |name: &str| TableName {
        schema: "s".to_owned(),
        name: name.to_owned(),
    };
    let key = |table: &str, target: &str, column: &str| ForeignKey {
        name: String::new(),
        table: name(table),
        columns: vec!["a".to_owned()],
        target: name(target),
        target_columns: vec![column.to_owned()],
        on_update: "SET NULL".to_owned(),
        on_delete: "SET NULL".to_owned(),
    };
    let mut people = table();
    // The database calculates `total` from another column.
    people.referenced_by = vec![key("totals", "t", "total")];
    let distant = |column: &str, table: &str| DistantReference {
        column: column.to_owned(),
        key: key(table, "members", "person"),
    };
    people.distant_references = vec![
        distant("id", "badges"),
        distant("name", "labels"),
        distant("name", "badges"),
    ];
    let mut changes = ChangeSet::new(Engine::Sqlite, &people).unwrap();
    let tables = |changes: &ChangeSet| -> Vec<String> {
        let keys = changes.side_effects().into_iter();
        keys.map(|key| key.table.name.clone()).collect()
    };
    changes.insert([(1, text("Dan"))]);
    assert_eq!(tables(&changes), [""; 0]);
    changes.set(&row(1, "Ann"), 1, text("Bob")).unwrap();
    assert_eq!(tables(&changes), ["totals", "labels", "badges"]);
    changes.set(&row(2, "Cid"), 0, Value::Integer(9)).unwrap();
    assert_eq!(tables(&changes), ["totals", "badges", "labels"]);
    // A deletion has no effect behind `ON UPDATE CASCADE`.
    changes.clear();
    changes.delete(&row(1, "Ann")).unwrap();
    assert_eq!(tables(&changes), ["totals"]);
}

#[test]
fn mysql_gives_a_new_row_another_number_for_0() {
    for (engine, can_restore) in [
        (Engine::MySql, false),
        (Engine::PostgreSql, true),
        (Engine::Sqlite, true),
        (Engine::SqlServer, true),
    ] {
        let mut changes = changes(engine);
        changes.set(&row(1, "Ann"), 1, text("Bob")).unwrap();
        changes.delete(&row(2, "Cid")).unwrap();
        assert_eq!(changes.undo_preview().len(), 2, "{engine:?}");
        changes.delete(&row(0, "Dan")).unwrap();
        let expected = if can_restore { 3 } else { 0 };
        assert_eq!(changes.undo_preview().len(), expected, "{engine:?}");

        changes.clear();
        changes.insert([(0, Value::Integer(0)), (1, text("Eve"))]);
        let condition = if can_restore { "id = 0" } else { "id = …" };
        let preview = changes.undo_preview()[0].replace(['"', '`', '[', ']'], "");
        assert_eq!(preview, format!("DELETE FROM s.t WHERE {condition}"));
    }
}

#[test]
fn a_rule_for_conflicts_has_no_effect_on_the_changes() {
    let mut names = table();
    names.has_conflict_rules = true;
    let mut changes = ChangeSet::new(Engine::Sqlite, &names).unwrap();
    changes.set(&row(1, "Ann"), 1, text("Bob")).unwrap();
    changes.insert([(1, text("Cid"))]);
    assert_eq!(
        texts(&changes),
        [
            "UPDATE OR ABORT s.t SET name = 'Bob' WHERE id = 1 AND name = 'Ann' COLLATE BINARY",
            "INSERT OR ABORT INTO s.t (name) VALUES ('Cid')",
        ]
    );
    changes.clear();
    changes.insert([]);
    assert_eq!(texts(&changes), ["INSERT OR ABORT INTO s.t DEFAULT VALUES"]);
}
