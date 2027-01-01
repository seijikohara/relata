use super::*;
use crate::{
    ColumnDefinition, ForeignKey, Index, Kind, Relation, RelationKind, TableName, TableStructure,
    Value,
};

fn columns(names: &[(&str, Kind)]) -> Vec<Column> {
    let columns = names.iter().map(|(name, kind)| Column {
        name: (*name).to_owned(),
        type_name: String::new(),
        kind: *kind,
    });
    columns.collect()
}

fn complete<'a>(columns: &'a [Column], rows: &'a [Row]) -> ResultSet<'a> {
    ResultSet {
        columns,
        rows,
        is_complete: true,
    }
}

fn text(text: &str) -> Value {
    Value::Text(text.to_owned())
}

fn key(names: &[&str]) -> Vec<String> {
    names.iter().map(|name| (*name).to_owned()).collect()
}

#[test]
fn rows_match_by_their_key() {
    let left_columns = columns(&[
        ("id", Kind::Integer),
        ("old", Kind::Text),
        ("name", Kind::Text),
        ("price", Kind::Decimal),
    ]);
    let right_columns = columns(&[
        ("PRICE", Kind::Double),
        ("id", Kind::Decimal),
        ("name", Kind::Text),
        ("new", Kind::Text),
    ]);
    let left = |id: i128, name: &str, price: &str| -> Row {
        let price = Value::Decimal(price.to_owned());
        [Value::Integer(id), Value::Null, text(name), price].into()
    };
    let right = |price: f64, id: &str, name: Value| -> Row {
        let id = Value::Decimal(id.to_owned());
        [Value::Double(price), id, name, Value::Null].into()
    };
    let left_rows = [
        left(4, "d", "4"),
        left(1, "a", "1.50"),
        left(2, "b", "2"),
        left(3, "", "3"),
    ];
    let right_rows = [
        right(9.0, "9", text("i")),
        right(2.5, "2.0", text("B")),
        right(3.0, "3", Value::Null),
        right(1.5, "1", text("a")),
        right(8.0, "8", text("h")),
    ];
    let comparison = compare_rows(
        complete(&left_columns, &left_rows),
        complete(&right_columns, &right_rows),
        &key(&["ID"]),
    )
    .unwrap();
    let pairs = comparison.columns.iter();
    let pairs: Vec<_> = pairs
        .map(|pair| (pair.name.as_str(), pair.left, pair.right, pair.is_key))
        .collect();
    assert_eq!(
        pairs,
        [
            ("id", 0, 1, true),
            ("name", 2, 2, false),
            ("price", 3, 0, false)
        ]
    );
    assert_eq!(comparison.left_columns, [1]);
    assert_eq!(comparison.right_columns, [3]);
    assert_eq!(comparison.only_left, [0]);
    assert_eq!(comparison.only_right, [0, 4]);
    assert_eq!(comparison.equal, 1);
    let changed = |left, right, columns: &[usize]| ChangedRow {
        left,
        right,
        columns: columns.to_vec(),
    };
    assert_eq!(
        comparison.changed,
        [changed(2, 1, &[1, 2]), changed(3, 2, &[1])]
    );
    assert_eq!(comparison.coverage, Coverage::Complete);
}

#[test]
fn a_key_must_identify_the_rows() {
    let columns = columns(&[("a", Kind::Text), ("b", Kind::Integer)]);
    let row = |a: &str, b: i128| -> Row { [text(a), Value::Integer(b)].into() };
    let unique = [row("x", 1), row("x", 2)];
    let compare = |left: &[Row], right: &[Row], names: &[&str]| {
        compare_rows(
            complete(&columns, left),
            complete(&columns, right),
            &key(names),
        )
    };
    assert_eq!(compare(&unique, &unique, &["a", "b"]).unwrap().equal, 2);
    let error = compare(&[], &unique, &["a"]).unwrap_err();
    let expected = Error::DuplicateKey {
        side: Side::Right,
        key: "x".to_owned(),
    };
    assert_eq!(error, expected);
    assert_eq!(
        error.to_string(),
        "The right result has more than one row with the key x. Choose columns that identify \
         each row."
    );
    let error = compare(&unique, &[], &["a"]).unwrap_err();
    assert!(matches!(
        error,
        Error::DuplicateKey {
            side: Side::Left,
            ..
        }
    ));
    assert!(matches!(compare(&[], &[], &[]), Err(Error::NotPossible(_))));
    assert!(matches!(
        compare(&[], &[], &["c"]),
        Err(Error::NotPossible(_))
    ));
}

#[test]
fn a_cut_result_makes_the_comparison_uncertain() {
    let columns = columns(&[("id", Kind::Integer)]);
    let coverage = |left: bool, right: bool| {
        let result = |is_complete| ResultSet {
            columns: &columns,
            rows: &[],
            is_complete,
        };
        compare_rows(result(left), result(right), &key(&["id"]))
            .unwrap()
            .coverage
    };
    for (left, right, expected) in [
        (true, true, Coverage::Complete),
        (false, true, Coverage::LeftIsCut),
        (true, false, Coverage::RightIsCut),
        (false, false, Coverage::BothAreCut),
    ] {
        assert_eq!(coverage(left, right), expected);
        // A row is certainly missing only in a complete result.
        assert_eq!(expected.is_certain(Side::Left), right);
        assert_eq!(expected.is_certain(Side::Right), left);
    }
}

#[test]
fn columns_with_the_same_name_match_in_their_order() {
    let left = columns(&[("a", Kind::Text), ("A", Kind::Text), ("a", Kind::Text)]);
    let right = columns(&[("A", Kind::Text), ("a", Kind::Text), ("a", Kind::Text)]);
    let pairs = pairs(&left, &right);
    let positions: Vec<_> = pairs.iter().map(|pair| (pair.left, pair.right)).collect();
    assert_eq!(positions, [(0, 1), (1, 0), (2, 2)]);
}

fn name(schema: &str, name: &str) -> TableName {
    TableName {
        schema: schema.to_owned(),
        name: name.to_owned(),
    }
}

fn definition(name: &str) -> ColumnDefinition {
    ColumnDefinition {
        name: name.to_owned(),
        type_name: "int".to_owned(),
        kind: Kind::Integer,
        is_nullable: true,
        default: None,
        generated: None,
        is_auto_increment: false,
        comment: None,
    }
}

fn index(name: &str, columns: &[&str]) -> Index {
    Index {
        name: name.to_owned(),
        columns: key(columns),
        is_unique: false,
        is_primary: name == "PRIMARY",
        method: "btree".to_owned(),
        condition: None,
    }
}

fn table(schema: &str, columns: &[&str]) -> TableStructure {
    TableStructure {
        name: name(schema, "t"),
        kind: RelationKind::Table,
        comment: None,
        columns: columns.iter().map(|name| definition(name)).collect(),
        primary_key: key(&["a"]),
        indexes: vec![index("PRIMARY", &["a"]), index("t_b", &["b"])],
        foreign_keys: vec![ForeignKey {
            name: "t_c".to_owned(),
            table: name(schema, "t"),
            columns: key(&["c"]),
            target: name(schema, "u"),
            target_columns: key(&["id"]),
            on_update: "NO ACTION".to_owned(),
            on_delete: "CASCADE".to_owned(),
        }],
        referenced_by: Vec::new(),
        distant_references: Vec::new(),
        triggers: Vec::new(),
        has_conflict_rules: false,
    }
}

/// Returns the differences as a name and a list of properties.
fn shorten<T>(items: &[Difference<T>], name: fn(&T) -> &str) -> Vec<(String, Vec<Property>)> {
    let items = items.iter().map(|item| match item {
        Difference::OnlyLeft(item) => (format!("-{}", name(item)), Vec::new()),
        Difference::OnlyRight(item) => (format!("+{}", name(item)), Vec::new()),
        Difference::Changed {
            left, properties, ..
        } => (name(left).to_owned(), properties.clone()),
    });
    items.collect()
}

#[test]
fn the_same_table_in_two_schemas_is_equal() {
    let comparison = compare_tables(&table("dev", &["a", "b"]), &table("prd", &["a", "b"]));
    assert_eq!(comparison, TableComparison::default());
    assert!(comparison.is_empty());
}

#[test]
fn columns_have_different_properties() {
    let left = table("s", &["a", "b", "c", "d", "e"]);
    let mut right = table("s", &["new", "a", "e", "B", "c"]);
    right.primary_key = key(&["a", "c"]);
    right.columns[1].type_name = "INT".to_owned();
    right.columns[4].type_name = "bigint".to_owned();
    right.columns[4].is_nullable = false;
    right.columns[4].default = Some("0".to_owned());
    let comparison = compare_tables(&left, &right);
    let expected = [
        ("b", vec![Property::Name]),
        (
            "c",
            vec![Property::Type, Property::Nullable, Property::Default],
        ),
        ("-d", vec![]),
        ("e", vec![Property::Position]),
        ("+new", vec![]),
    ]
    .map(|(name, properties)| (name.to_owned(), properties));
    assert_eq!(shorten(&comparison.columns, |item| &item.name), expected);
    let keys = (key(&["a"]), key(&["a", "c"]));
    assert_eq!(comparison.primary_key, Some(keys));
}

#[test]
fn indexes_and_references_match_without_their_names() {
    let mut left = table("s", &["a"]);
    left.indexes.push(index("old", &["x"]));
    left.indexes.push(index("gone", &["y"]));
    let mut right = left.clone();
    right.indexes[1].is_unique = true;
    right.indexes[1].condition = Some("b > 0".to_owned());
    right.indexes[2].name = "new".to_owned();
    right.indexes.remove(3);
    // SQLite does not return the name of a reference.
    right.foreign_keys[0].name.clear();
    right.foreign_keys[0].on_delete = "RESTRICT".to_owned();
    let comparison = compare_tables(&left, &right);
    let expected = [
        ("t_b", vec![Property::Unique, Property::Condition]),
        ("old", vec![Property::Name]),
        ("-gone", vec![]),
    ]
    .map(|(name, properties)| (name.to_owned(), properties));
    assert_eq!(shorten(&comparison.indexes, |item| &item.name), expected);
    assert_eq!(
        shorten(&comparison.foreign_keys, |item| &item.name),
        [("t_c".to_owned(), vec![Property::OnDelete])]
    );
    right.foreign_keys[0].target.schema = "other".to_owned();
    let comparison = compare_tables(&left, &right);
    assert_eq!(
        shorten(&comparison.foreign_keys, |item| &item.name),
        [("t_c".to_owned(), vec![Property::Target, Property::OnDelete])]
    );
}

#[test]
fn lists_of_tables_match_by_name() {
    let list = |schema: &str, names: &[&str]| -> Vec<Relation> {
        let relations = names.iter().map(|table| Relation {
            name: name(schema, table),
            kind: RelationKind::Table,
            comment: None,
            estimated_rows: None,
            size_bytes: None,
        });
        relations.collect()
    };
    let comparison = compare_table_lists(
        &list("dev", &["a", "Orders", "b"]),
        &list("prd", &["b", "c", "orders"]),
    );
    let expected = TableListComparison {
        only_left: vec![0],
        only_right: vec![1],
        both: vec![(1, 2), (2, 0)],
    };
    assert_eq!(comparison, expected);
}
