use std::path::PathBuf;

use tempfile::TempDir;

use super::*;
use crate::{
    ChangeSet, Column, ColumnDefinition, Control, Engine, Kind, RelationKind, Row, TableName,
    TableStructure, Value,
};

fn text(text: &str) -> Value {
    Value::Text(text.to_owned())
}

fn export(format: &Format, columns: &[(&str, Kind)], rows: &[Row]) -> String {
    let columns: Vec<Column> = columns
        .iter()
        .map(|(name, kind)| Column {
            name: (*name).to_owned(),
            type_name: String::new(),
            kind: *kind,
        })
        .collect();
    let mut exporter = Exporter::new(format, &columns, Vec::new()).unwrap();
    // The parts of a result have no effect on the file.
    for part in rows.chunks(2) {
        exporter.write(part).unwrap();
    }
    assert_eq!(exporter.count(), rows.len() as u64);
    String::from_utf8(exporter.finish().unwrap()).unwrap()
}

const COLUMNS: [(&str, Kind); 3] = [
    ("id", Kind::Integer),
    ("a,b", Kind::Text),
    ("id", Kind::Other),
];

fn rows() -> Vec<Row> {
    vec![
        [Value::Integer(1), text("it's\n\"x\", y|z"), Value::Null].into(),
        [Value::Null, text(""), Value::Bytes(vec![0, 255])].into(),
        [
            Value::Decimal("1.50".to_owned()),
            text("a\tb<c\\"),
            Value::Json("{\"k\": [1]}".to_owned()),
        ]
        .into(),
    ]
}

#[test]
fn csv_and_tsv_separate_null_from_an_empty_text() {
    assert_eq!(
        export(&Format::Csv, &COLUMNS, &rows()),
        "id,\"a,b\",id\n\
         1,\"it's\n\"\"x\"\", y|z\",\n\
         ,\"\",0x00ff\n\
         1.50,a\tb<c\\,\"{\"\"k\"\": [1]}\"\n"
    );
    assert_eq!(
        export(&Format::Tsv, &COLUMNS, &rows()),
        "id\ta,b\tid\n\
         1\t\"it's\n\"\"x\"\", y|z\"\t\n\
         \t\"\"\t0x00ff\n\
         1.50\t\"a\tb<c\\\"\t\"{\"\"k\"\": [1]}\"\n"
    );
}

#[test]
fn json_keeps_the_types() {
    let json = export(&Format::Json, &COLUMNS, &rows());
    assert_eq!(
        json,
        "[\n\
         \x20 {\"id\": 1, \"a,b\": \"it's\\n\\\"x\\\", y|z\", \"id_2\": null},\n\
         \x20 {\"id\": null, \"a,b\": \"\", \"id_2\": \"0x00ff\"},\n\
         \x20 {\"id\": 1.50, \"a,b\": \"a\\tb<c\\\\\", \"id_2\": {\"k\": [1]}}\n]\n"
    );
    serde_json::from_str::<serde_json::Value>(&json).unwrap();
    assert_eq!(export(&Format::Json, &COLUMNS, &[]), "[]\n");
    let special = vec![
        [Value::Double(f64::NAN)].into(),
        [Value::Decimal("Infinity".to_owned())].into(),
        [Value::Array(vec![
            Value::Bool(true),
            Value::Null,
            text("a"),
        ])]
        .into(),
    ];
    assert_eq!(
        export(&Format::Json, &[("v", Kind::Other)], &special),
        "[\n  {\"v\": \"NaN\"},\n  {\"v\": \"Infinity\"},\n  {\"v\": [true, null, \"a\"]}\n]\n"
    );
}

#[test]
fn markdown_keeps_each_row_in_one_line() {
    assert_eq!(
        export(&Format::Markdown, &COLUMNS, &rows()),
        "| id | a,b | id |\n\
         | ---: | --- | --- |\n\
         | 1 | it's<br>\"x\", y\\|z | NULL |\n\
         | NULL |  | 0x00ff |\n\
         | 1.50 | a\tb\\<c\\\\ | {\"k\": [1]} |\n"
    );
}

fn definition(name: &str, kind: Kind, type_name: &str) -> ColumnDefinition {
    ColumnDefinition {
        name: name.to_owned(),
        type_name: type_name.to_owned(),
        kind,
        is_nullable: true,
        default: None,
        generated: None,
        is_auto_increment: false,
        comment: None,
    }
}

/// Returns the table `s.t`. The database calculates the column `total`.
fn table() -> TableStructure {
    let mut id = definition("id", Kind::Integer, "int");
    id.is_nullable = false;
    id.is_auto_increment = true;
    let mut name = definition("first_name", Kind::Text, "varchar(20)");
    name.is_nullable = false;
    let mut born = definition("born", Kind::DateTime, "date");
    born.is_nullable = false;
    let mut total = definition("total", Kind::Integer, "int");
    total.generated = Some("id * 2".to_owned());
    let price = definition("price", Kind::Decimal, "decimal(9,2)");
    TableStructure {
        name: TableName {
            schema: "s".to_owned(),
            name: "t".to_owned(),
        },
        kind: RelationKind::Table,
        comment: None,
        columns: vec![id, name, total, born, price],
        primary_key: vec!["id".to_owned()],
        indexes: Vec::new(),
        foreign_keys: Vec::new(),
        referenced_by: Vec::new(),
        distant_references: Vec::new(),
        triggers: Vec::new(),
        has_conflict_rules: false,
    }
}

#[test]
fn insert_statements_have_several_rows() {
    let rows: Vec<Row> = (0..101)
        .map(|id| [Value::Integer(id), Value::Integer(id * 2)].into())
        .collect();
    let columns = [("id", Kind::Integer), ("total", Kind::Integer)];
    let name = table().name;
    let format = Format::Insert(InsertTarget::new(Engine::MySql, name));
    let script = export(&format, &columns, &rows);
    assert!(script.starts_with("INSERT INTO `s`.`t` (`id`, `total`) VALUES\n(0, 0),\n(1, 2),\n"));
    assert!(
        script.ends_with("(99, 198);\nINSERT INTO `s`.`t` (`id`, `total`) VALUES\n(100, 200);\n")
    );

    let format = |engine| Format::Insert(InsertTarget::of_table(engine, &table()));
    assert_eq!(
        export(&format(Engine::PostgreSql), &columns, &rows[..2]),
        "INSERT INTO \"s\".\"t\" (\"id\") OVERRIDING SYSTEM VALUE VALUES\n(0),\n(1);\n"
    );
    assert_eq!(
        export(&format(Engine::SqlServer), &columns, &rows[..1]),
        "SET IDENTITY_INSERT [s].[t] ON;\n\
         INSERT INTO [s].[t] ([id]) VALUES\n(0);\n\
         SET IDENTITY_INSERT [s].[t] OFF;\n"
    );
}

struct TestFile {
    _folder: TempDir,
    path: PathBuf,
}

fn file(content: &str) -> TestFile {
    let folder = tempfile::tempdir().unwrap();
    let path = folder.path().join("rows.csv");
    std::fs::write(&path, content).unwrap();
    TestFile {
        _folder: folder,
        path,
    }
}

fn import(file: &TestFile) -> Import {
    let options = ImportOptions::guess(&file.path, &table()).unwrap();
    Import::new(Engine::PostgreSql, &table(), &file.path, options).unwrap()
}

#[test]
fn the_options_of_a_file_are_found() {
    for (content, delimiter, has_header) in [
        ("id,price\n1,2\n", Delimiter::Comma, true),
        ("1;2,5\n2;3,5\n", Delimiter::Semicolon, false),
        ("a\tb, c\nd\te\n", Delimiter::Tab, true),
        ("x|y\n1|\"a,b\"\n", Delimiter::Pipe, true),
        ("a,b\n2026-12-31,c\n", Delimiter::Comma, true),
        ("a,2026-12-31\nb,2026-12-30\n", Delimiter::Comma, false),
        ("a,a\nb,c\n", Delimiter::Comma, false),
        ("a,\nb,c\n", Delimiter::Comma, false),
        // The name of a column decides.
        ("PRICE,1\n2,3\n", Delimiter::Comma, true),
        ("price\n1\n", Delimiter::Comma, true),
        ("1\n2\n", Delimiter::Comma, false),
        // The quotation mark is open with another delimiter.
        ("x\t\"a,b\"\ny\t\"c\"\n", Delimiter::Tab, true),
    ] {
        let options = ImportOptions::guess(&file(content).path, &table()).unwrap();
        let expected = ImportOptions {
            encoding: TextEncoding::Utf8,
            delimiter,
            has_header,
        };
        assert_eq!(options, expected, "{content}");
    }
}

#[test]
fn columns_match_by_name_or_by_order() {
    let named = file("First Name,TOTAL,other,ID\na,1,2,3\n\nb,4,5,\"\"\n");
    let mut import = import(&named);
    assert_eq!(import.columns(), ["First Name", "TOTAL", "other", "ID"]);
    // The database calculates the column "total".
    assert_eq!(import.targets(), [Some(1), None, None, Some(0)]);
    import.assign(1, Some(2));
    import.assign(9, Some(1));
    assert_eq!(import.targets(), [Some(1), None, None, Some(0)]);
    import.assign(2, Some(0));
    assert_eq!(import.targets(), [Some(1), None, Some(0), None]);
    import.assign(0, None);
    assert_eq!(import.targets(), [None, None, Some(0), None]);

    let preview = import.preview(1).unwrap();
    let row = ["a", "1", "2", "3"].map(|text| Some(text.to_owned()));
    assert_eq!(preview.rows, [row]);
    assert!(preview.has_more);
    assert!(!import.preview(2).unwrap().has_more);

    let unnamed = file("1,a,2026-12-31,2.5,x\n");
    let import = self::import(&unnamed);
    assert_eq!(import.columns()[4], "Column 5");
    assert_eq!(import.targets(), [Some(0), Some(1), Some(3), Some(4), None]);
}

#[test]
fn a_check_explains_each_problem() {
    let file =
        file("id,first_name,born,price\n1,a,2026-02-30,x\n2,\"b\nc\",,\n3\n4,,2026-12-31,1.5\n");
    let import = import(&file);
    let mut progress = Vec::new();
    let check = import
        .check(&Control::default(), &mut |count| progress.push(count))
        .unwrap();
    assert_eq!((check.rows, check.problem_count), (4, 4));
    let problems: Vec<String> = check.problems.iter().map(ToString::to_string).collect();
    assert_eq!(
        problems,
        [
            "Line 2, column born: 2026-02-30 is not a date. Use the form YYYY-MM-DD.",
            "Line 2, column price: x is not a number.",
            "Line 3, column born: The value is missing, and the column does not accept NULL.",
            "Line 5: The line has 1 values instead of 4.",
        ]
    );
    assert_eq!(progress, [4]);
    let error = import.read_rows(&Control::default()).unwrap_err();
    assert_eq!(error, Error::InvalidRow(check.problems[0].clone()));
    let control = Control::default();
    control.cancel();
    assert_eq!(import.check(&control, &mut |_| {}), Err(Error::Canceled));
}

#[test]
fn a_small_file_becomes_new_rows() {
    let small = file("id,first_name,born,price\n,,2026-12-31,\n7,b,2026-12-30,1.50\n");
    let mut changes = ChangeSet::new(Engine::PostgreSql, &table()).unwrap();
    let imported = import(&small).read_rows(&Control::default()).unwrap();
    assert_eq!(imported.clone().add_to(&mut changes), Ok(2));
    let rows: Vec<Vec<Option<Value>>> = changes.new_rows().map(|(_, row)| row.to_vec()).collect();
    let time = |text: &str| Some(Value::DateTime(text.to_owned()));
    assert_eq!(
        rows,
        [
            vec![
                None,
                Some(text("")),
                None,
                time("2026-12-31"),
                Some(Value::Null)
            ],
            vec![
                Some(Value::Integer(7)),
                Some(text("b")),
                None,
                time("2026-12-30"),
                Some(Value::Decimal("1.50".to_owned())),
            ],
        ]
    );
    assert!(changes.undo());
    assert!(changes.is_empty());

    // The structure of the table changed after the start of the import.
    let mut other = table();
    other.columns.pop();
    let mut changes = ChangeSet::new(Engine::PostgreSql, &other).unwrap();
    let result = imported.add_to(&mut changes);
    assert!(matches!(result, Err(Error::NotPossible(_))));
    assert!(changes.is_empty());

    let large = file(&format!("price\n{}", "1\n".repeat(CHANGE_SET_ROWS + 1)));
    let result = import(&large).read_rows(&Control::default());
    assert!(matches!(result, Err(Error::NotPossible(_))));
    let exact = file(&format!("price\n{}", "1\n".repeat(CHANGE_SET_ROWS)));
    let rows = import(&exact).read_rows(&Control::default()).unwrap();
    let mut changes = ChangeSet::new(Engine::PostgreSql, &table()).unwrap();
    assert_eq!(rows.add_to(&mut changes), Ok(CHANGE_SET_ROWS));
}

#[test]
fn a_broken_file_is_an_error() {
    let options = |file: &TestFile| ImportOptions::guess(&file.path, &table()).unwrap();
    let empty = file("");
    let result = Import::new(Engine::Sqlite, &table(), &empty.path, options(&empty));
    assert!(matches!(result, Err(Error::File { .. })));
    let open = file("id,price\n1,2\n2,\"3\n");
    let error = import(&open).check(&Control::default(), &mut |_| {});
    let Err(Error::File { reason, .. }) = error else {
        panic!("{error:?}");
    };
    assert_eq!(
        reason,
        "Line 3 has an opening quotation mark without a closing one."
    );
    let unknown = file("x,y\n1,2\n");
    let error = import(&unknown).check(&Control::default(), &mut |_| {});
    assert!(matches!(error, Err(Error::NotPossible(_))));
}

#[test]
fn rows_of_the_caller_replace_a_file() {
    let folder = TempDir::new().unwrap();
    let path = folder.path().join("rows.csv");
    std::fs::write(&path, "old").unwrap();
    let columns = [Column {
        name: "id".to_owned(),
        type_name: String::new(),
        kind: Kind::Integer,
    }];
    let rows: [Row; 2] = [[Value::Integer(1)].into(), [Value::Null].into()];
    assert_eq!(
        export_rows(&columns, &rows, &Format::Csv, &path).unwrap(),
        2
    );
    assert_eq!(std::fs::read_to_string(&path).unwrap(), "id\n1\n\n");
    let missing = folder.path().join("missing/rows.csv");
    assert!(export_rows(&columns, &rows, &Format::Csv, &missing).is_err());
}
