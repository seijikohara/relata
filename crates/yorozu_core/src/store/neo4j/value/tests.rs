use super::*;

fn typed(name: &str, value: Json) -> Json {
    json!({ "$type": name, "_value": value })
}

fn text(name: &str, value: &str) -> (Json, Data) {
    (
        typed(name, json!(value)),
        Data::typed(name, [Data::text(value)]),
    )
}

/// The values that return to the server in the same form.
fn pairs() -> Vec<(Json, Data)> {
    let number = |text: &str| Data::Number(text.to_owned());
    vec![
        (typed("Null", Json::Null), Data::Null),
        (typed("Boolean", json!(true)), Data::Bool(true)),
        (
            typed("Integer", json!("9007199254740993")),
            number("9007199254740993"),
        ),
        (typed("Float", json!("1.0")), number("1.0")),
        (typed("Float", json!("1.0E-10")), number("1.0E-10")),
        (typed("Float", json!("NaN")), number("NaN")),
        (typed("Float", json!("-Infinity")), number("-Infinity")),
        (typed("String", json!("日 \u{0}")), Data::text("日 \u{0}")),
        text("Base64", "AQID"),
        text("Date", "2026-12-31"),
        text("Time", "12:50:35.556+01:00"),
        text("LocalTime", "12:50:35.556"),
        text(
            "ZonedDateTime",
            "2015-11-21T21:40:32.142+01:00[Europe/Paris]",
        ),
        text("OffsetDateTime", "2015-06-24T12:50:35.556+01:00"),
        text("LocalDateTime", "2015-07-04T19:32:24"),
        text("Duration", "P14DT16H12M"),
        text("Point", "SRID=7203;POINT (1.2 3.4)"),
        text("UUID", "00000000-0000-0000-0000-000000000001"),
        (
            typed(
                "Vector",
                json!({ "coordinatesType": "FLOAT32", "coordinates": ["1.5", "2.0"] }),
            ),
            Data::typed(
                "Vector",
                [
                    Data::text("FLOAT32"),
                    Data::Array(vec![number("1.5"), number("2.0")]),
                ],
            ),
        ),
        (
            typed(
                "List",
                json!([typed("Integer", json!("1")), typed("Null", Json::Null)]),
            ),
            Data::Array(vec![number("1"), Data::Null]),
        ),
        (
            typed("Map", json!({ "a": typed("String", json!("x")) })),
            Data::Object(vec![("a".to_owned(), Data::text("x"))]),
        ),
    ]
}

#[test]
fn a_value_returns_in_the_same_form() {
    for (json, data) in pairs() {
        assert_eq!(read(json.clone()), data);
        assert_eq!(write(&data).unwrap(), json);
        // The user can edit the text of the value.
        assert_eq!(Data::parse(&data.to_text()).unwrap(), data);
    }
}

fn node(id: &str) -> Json {
    typed(
        "Node",
        json!({
            "_element_id": id,
            "_labels": ["Customer"],
            "_properties": { "b": typed("Integer", json!("1")), "a": typed("Null", Json::Null) },
        }),
    )
}

#[test]
fn the_parts_of_a_graph_keep_their_identifiers() {
    let relationship = typed(
        "Relationship",
        json!({
            "_element_id": "5:x:0",
            "_start_node_element_id": "4:x:0",
            "_end_node_element_id": "4:x:1",
            "_type": "KNOWS",
            "_properties": {},
        }),
    );
    let path = typed("Path", json!([node("4:x:0"), relationship, node("4:x:1")]));
    let Data::Path(parts) = read(path) else {
        panic!("the value is a path");
    };
    let Data::Node(first) = &parts[0] else {
        panic!("a path starts with a node");
    };
    assert_eq!(
        (first.id.as_str(), &first.labels[..]),
        ("4:x:0", &["Customer".to_owned()][..])
    );
    // The properties have no order in the database.
    let names: Vec<&str> = first
        .properties
        .iter()
        .map(|(name, _)| name.as_str())
        .collect();
    assert_eq!(names, ["a", "b"]);
    let Data::Relationship(step) = &parts[1] else {
        panic!("a relationship follows");
    };
    assert_eq!((step.start.as_str(), step.end.as_str()), ("4:x:0", "4:x:1"));
    assert_eq!((step.id.as_str(), step.kind.as_str()), ("5:x:0", "KNOWS"));
    assert_eq!(parts.len(), 3);
    assert!(write(&parts[0]).is_err());
}

#[test]
fn a_map_can_have_a_field_with_the_name_of_the_type() {
    let fields =
        json!({ "$type": typed("String", json!("x")), "b": typed("Boolean", json!(true)) });
    let map = Data::Object(vec![
        ("$type".to_owned(), Data::text("x")),
        ("b".to_owned(), Data::Bool(true)),
    ]);
    assert_eq!(read(typed("Map", fields)), map);
    assert_eq!(read(write(&map).unwrap()), map);
}

#[test]
fn a_plan_contains_plain_values() {
    let plan = json!({ "operatorType": "Scan", "dbHits": 7, "arguments": {
        "Rows": typed("Float", json!("1.5")) }, "children": [{ "time": 1.5 }] });
    let data = read(plan);
    assert_eq!(data.get("dbHits"), Some(&Data::integer(7)));
    let rows = data.get("arguments").unwrap().get("Rows");
    assert_eq!(rows, Some(&Data::Number("1.5".to_owned())));
    assert_eq!(
        data.get("children").unwrap().to_text(),
        r#"[{"time": 1.5}]"#
    );
}

#[test]
fn a_user_can_write_the_names_of_cypher() {
    let written = |text: &str| write(&Data::parse(text).unwrap());
    for (text, json) in [
        ("date('2026-12-31')", typed("Date", json!("2026-12-31"))),
        (
            "localdatetime('2015-07-04T19:32:24')",
            typed("LocalDateTime", json!("2015-07-04T19:32:24")),
        ),
        (
            "datetime('2015-06-24T12:50:35Z')",
            typed("OffsetDateTime", json!("2015-06-24T12:50:35Z")),
        ),
        (
            "DateTime('2015-06-24T12:50+02:00[Europe/Paris]')",
            typed(
                "ZonedDateTime",
                json!("2015-06-24T12:50+02:00[Europe/Paris]"),
            ),
        ),
        ("1e3", typed("Float", json!("1e3"))),
        ("-7", typed("Integer", json!("-7"))),
    ] {
        assert_eq!(written(text), Ok(json), "{text}");
    }
    for text in [
        "9223372036854775808",
        "1e999",
        "ObjectId('1')",
        "Date(1)",
        "Date('a', 'b')",
        "Vector('FLOAT32')",
        "Unsupported('a')",
    ] {
        assert!(
            matches!(written(text), Err(Error::NotPossible(_))),
            "{text}"
        );
    }
}

#[test]
fn a_value_has_a_text_in_cypher() {
    for (text, cypher) in [
        (
            r#"{"a b": [1, 1.5, "it's"], "c": null}"#,
            r"{`a b`: [1, 1.5, 'it\'s'], `c`: null}",
        ),
        ("Date('2026-12-31')", "date('2026-12-31')"),
        (
            "OffsetDateTime('2015-06-24T12:50:35Z')",
            "datetime('2015-06-24T12:50:35Z')",
        ),
        (
            "LocalDateTime('2015-07-04T19:32:24')",
            "localdatetime('2015-07-04T19:32:24')",
        ),
        ("Duration('P1D')", "duration('P1D')"),
        (
            "Point('SRID=7203;POINT (1.2 -3.4)')",
            "point({srid: 7203, x: 1.2, y: -3.4})",
        ),
        (
            "Point('SRID=4979;POINT Z (1.0 2.0 3.0)')",
            "point({srid: 4979, x: 1.0, y: 2.0, z: 3.0})",
        ),
        ("Vector('INT8', [1, 2])", "vector([1, 2], 2, INT8)"),
        ("[NaN, -Infinity]", "[NaN, -Infinity]"),
        ("Base64('AQID')", "$bytes"),
    ] {
        assert_eq!(
            literal(&Data::parse(text).unwrap()).unwrap(),
            cypher,
            "{text}"
        );
    }
}

#[test]
fn a_condition_has_the_form_of_cypher() {
    let mut written = Vec::new();
    for (_, data) in pairs() {
        let Some(condition) = write_condition("n.x", Some(&data)) else {
            written.push(format!("no condition: {}", data.to_text()));
            continue;
        };
        assert_eq!(super::super::script::check(&condition), Ok(()));
        // The value of the condition is the value of the cell.
        if let Some(text) = condition.strip_prefix("n.x = ")
            && !text.starts_with("point(")
        {
            let again = Data::parse(text).unwrap();
            assert_eq!(write(&again).unwrap(), write(&data).unwrap(), "{text}");
        }
        written.push(condition);
    }
    assert_eq!(
        written,
        [
            "n.x IS NULL",
            "n.x = true",
            "n.x = 9007199254740993",
            "n.x = 1.0",
            "n.x = 1.0E-10",
            "n.x <> n.x",
            "n.x = -Infinity",
            "n.x = '日 \u{0}'",
            "no condition: Base64(\"AQID\")",
            "n.x = date('2026-12-31')",
            "n.x = time('12:50:35.556+01:00')",
            "n.x = localtime('12:50:35.556')",
            "n.x = datetime('2015-11-21T21:40:32.142+01:00[Europe/Paris]')",
            "n.x = datetime('2015-06-24T12:50:35.556+01:00')",
            "n.x = localdatetime('2015-07-04T19:32:24')",
            "n.x = duration('P14DT16H12M')",
            "n.x = point({srid: 7203, x: 1.2, y: 3.4})",
            "n.x = uuid('00000000-0000-0000-0000-000000000001')",
            "no condition: Vector(\"FLOAT32\", [1.5, 2.0])",
            "no condition: [1, null]",
            "no condition: {\"a\": \"x\"}",
        ]
    );
    assert_eq!(write_condition("n.x", None).unwrap(), "n.x IS NULL");
}

#[test]
fn a_list_has_a_condition_if_all_its_values_have_one() {
    let written = |text: &str| write_condition("r.x", Some(&Data::parse(text).unwrap()));
    assert_eq!(
        written("[Date('2026-12-31')]").unwrap(),
        "r.x = [date('2026-12-31')]"
    );
    assert_eq!(written("[]").unwrap(), "r.x = []");
    for text in ["[1.5, NaN]", "[Base64('AQID')]", "Unsupported('a')"] {
        assert_eq!(written(text), None, "{text}");
    }
}
