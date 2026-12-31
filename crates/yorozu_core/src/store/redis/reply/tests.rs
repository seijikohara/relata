use super::*;
use crate::store::redis::words::split;

fn bulk(text: &str) -> Value {
    Value::BulkString(text.into())
}

fn result(line: &str, value: Value) -> Vec<Reply> {
    replies(value, &split(line).unwrap(), 10)
}

/// Returns the columns and the texts of a result that is one table.
fn cells(replies: &[Reply]) -> (Vec<String>, Vec<String>) {
    let [Reply::Rows { columns, rows }] = replies else {
        panic!("{replies:?} is not a table");
    };
    let rows = rows.iter().map(|row| Data::Array(row.clone()).to_text());
    (columns.to_vec(), rows.collect())
}

#[test]
fn a_simple_answer_is_a_message_or_a_value() {
    assert_eq!(
        result("SET a 1", Value::Okay),
        [Reply::Message("OK".to_owned())]
    );
    assert_eq!(result("GET a", Value::Nil), [Reply::Value(Data::Null)]);
    assert_eq!(
        result("STRLEN a", Value::Int(3)),
        [Reply::Value(Data::integer(3))]
    );
}

#[test]
fn bytes_that_are_not_text_stay_complete() {
    let value = data(Value::BulkString(b"a\xff\n".to_vec()));
    assert_eq!(value, Data::typed("Bytes", [Data::text("a\\xff\\n")]));
    let map = Value::Map(vec![(Value::BulkString(vec![0xff]), Value::Int(1))]);
    assert_eq!(data(map).to_text(), r#"[[Bytes("\\xff"), 1]]"#);
}

#[test]
fn both_protocols_give_the_same_tables() {
    let pairs = (
        vec!["Field".to_owned(), "Value".to_owned()],
        vec![r#"["f", "1"]"#.to_owned(), r#"["g", "2"]"#.to_owned()],
    );
    let list = Value::Array(vec![bulk("f"), bulk("1"), bulk("g"), bulk("2")]);
    let map = Value::Map(vec![(bulk("f"), bulk("1")), (bulk("g"), bulk("2"))]);
    assert_eq!(cells(&result("hgetall h", list.clone())), pairs);
    assert_eq!(cells(&result("HGETALL h", map.clone())), pairs);
    assert_eq!(cells(&result("CONFIG GET *", map)), pairs);

    let list = result("LRANGE l 0 -1", list);
    assert_eq!(cells(&list).0, ["#", "Value"]);
    assert_eq!(cells(&list).1[0], r#"[1, "f"]"#);

    let line = "ZRANGE z 0 -1 WITHSCORES";
    let old = Value::Array(vec![bulk("a"), bulk("1.5")]);
    let new = Value::Array(vec![Value::Array(vec![bulk("a"), Value::Double(1.5)])]);
    assert_eq!(cells(&result(line, old)).0, ["Member", "Score"]);
    let table = result(line, new);
    assert_eq!(cells(&table).0, ["Member", "Score"]);
    assert_eq!(cells(&table).1, [r#"["a", 1.5]"#]);
}

#[test]
fn a_nested_answer_is_one_value() {
    let entry = Value::Array(vec![bulk("1-0"), Value::Array(vec![bulk("f"), bulk("v")])]);
    assert_eq!(
        result("XRANGE s - +", Value::Array(vec![entry])),
        [Reply::Value(
            Data::parse(r#"[["1-0", ["f", "v"]]]"#).unwrap()
        )]
    );
}

#[test]
fn a_long_answer_ends_at_the_limit() {
    let items = |count| Value::Array(vec![Value::Int(1); count]);
    let line = split("LRANGE l 0 -1").unwrap();
    assert_eq!(replies(items(2), &line, 2).len(), 1);
    let replies = replies(items(3), &line, 2);
    assert!(matches!(&replies[0], Reply::Rows { rows, .. } if rows.len() == 2));
    assert_eq!(replies[1], Reply::Truncated);
}

#[test]
fn a_number_keeps_its_value() {
    for (number, short) in [
        (1.0, "1"),
        (0.1, "0.1"),
        (-2.5, "-2.5"),
        (1e300, "1e300"),
        (5e-324, "5e-324"),
        (f64::INFINITY, "inf"),
        (f64::NEG_INFINITY, "-inf"),
    ] {
        assert_eq!(score(number), short);
        assert_eq!(short.parse::<f64>().unwrap(), number);
    }
    assert_eq!(data(Value::Double(1.0)), Data::Number("1.0".to_owned()));
    let infinite = data(Value::Double(f64::NEG_INFINITY));
    assert_eq!(infinite, Data::Number("-Infinity".to_owned()));
}
