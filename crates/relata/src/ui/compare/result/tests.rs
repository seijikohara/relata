use relata_core::compare_rows;

use super::*;

fn loaded(names: &[&str], rows: &[&[i128]], is_complete: bool) -> Loaded {
    let columns = names.iter().map(|name| Column {
        name: (*name).to_owned(),
        type_name: "INTEGER".to_owned(),
        kind: Kind::Integer,
    });
    let rows = rows
        .iter()
        .map(|row| row.iter().copied().map(Value::Integer).collect());
    Loaded {
        structure: None,
        columns: columns.collect(),
        rows: rows.collect(),
        is_complete,
    }
}

fn compare([left, right]: &[Loaded; 2]) -> RowComparison {
    compare_rows(left.result_set(), right.result_set(), &["id".to_owned()]).unwrap()
}

fn names() -> [String; 2] {
    ["staging".to_owned(), "production".to_owned()]
}

fn sides() -> [Loaded; 2] {
    [
        loaded(&["id", "price"], &[&[1, 10], &[2, 20], &[3, 30]], true),
        loaded(
            &["id", "price", "stock"],
            &[&[0, 5, 1], &[1, 10, 1], &[3, 33, 1]],
            true,
        ),
    ]
}

fn text(value: &str) -> Value {
    Value::Text(value.to_owned())
}

#[test]
fn the_summary_counts_every_kind_of_difference() {
    let sides = sides();
    let comparison = compare(&sides);
    assert_eq!(
        summary(&comparison, &names()),
        "3 rows differ: 1 only in staging, 1 only in production, 1 changed. 1 row is equal."
    );
    assert_eq!(
        ignored_columns(&comparison, &sides, &names()).unwrap(),
        "Not compared: stock (only in production)"
    );
    assert_eq!(coverage(&comparison, &names(), 3), None);
    let same = [sides[0].clone(), sides[0].clone()];
    assert_eq!(
        summary(&compare(&same), &names()),
        "No row differs. 3 rows are equal."
    );
}

#[test]
fn a_changed_cell_has_both_values() {
    let sides = sides();
    let comparison = compare(&sides);
    let rows = |shown| grid_rows(&comparison, &sides, &names(), shown);
    let all = rows(Shown::All);
    assert_eq!(all.len(), 3);
    assert_eq!(all[0].values[0], text("Only in staging"));
    assert_eq!(all[1].values[..2], [text("Changed"), Value::Integer(3)]);
    assert_eq!(all[1].second, [(2, Value::Integer(33))]);
    assert_eq!(all[2].values[1], Value::Integer(0));
    assert_eq!(rows(Shown::OnlyRight), all[2..]);
}

#[test]
fn a_file_has_a_column_for_each_side() {
    let sides = sides();
    let (columns, rows) = file_rows(&compare(&sides), &sides, &names(), Shown::All);
    let titles: Vec<&str> = columns.iter().map(|column| column.name.as_str()).collect();
    assert_eq!(
        titles,
        ["difference", "id", "price (staging)", "price (production)"]
    );
    assert_eq!(rows[1][1..], [3, 30, 33].map(Value::Integer));
    assert_eq!(
        rows[2][1..],
        [Value::Integer(0), Value::Null, Value::Integer(5)]
    );
}

#[test]
fn an_incomplete_comparison_names_the_uncertain_rows() {
    let [left, mut right] = sides();
    right.is_complete = false;
    let text = coverage(&compare(&[left, right]), &names(), 3).unwrap();
    assert!(text.contains("the first 3 rows of production"), "{text}");
    assert!(text.contains("only in staging can exist"), "{text}");
}
