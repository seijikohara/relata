//! The values of all types.

use yorozu_core::{Control, Data, DocumentChange};

use super::{TestServer, apply, data, documents, table};

/// The type of a column, a value for the server, and the same value in Yorozu.
const VALUES: &[(&str, &str, &str)] = &[
    ("text", "'it''s; -- \"日本語\"'", r#""it's; -- \"日本語\"""#),
    ("text", "''", r#""""#),
    ("text", "'a\n\\b'", r#""a\n\\b""#),
    ("ascii", "'a''b'", r#""a'b""#),
    ("varchar", "'NaN'", r#""NaN""#),
    ("boolean", "true", "true"),
    ("tinyint", "-128", "-128"),
    ("smallint", "32767", "32767"),
    ("int", "-2147483648", "-2147483648"),
    ("int", "blobAsInt(0x)", "Empty()"),
    ("bigint", "9223372036854775807", "9223372036854775807"),
    ("bigint", "-9223372036854775808", "-9223372036854775808"),
    ("varint", "0", "0"),
    ("varint", "-129", "-129"),
    (
        "varint",
        "123456789012345678901234567890123456789012345678901234567890",
        "123456789012345678901234567890123456789012345678901234567890",
    ),
    ("decimal", "1.50", "1.50"),
    ("decimal", "-0.00", "0.00"),
    ("decimal", "1E+30", "1E+30"),
    ("decimal", "-1.23E-20", "-1.23E-20"),
    (
        "decimal",
        "12345678901234567890.123456789",
        "12345678901234567890.123456789",
    ),
    ("float", "0.1", "0.1"),
    ("float", "3.4028235E38", "3.4028235e38"),
    ("float", "1.0E-45", "1e-45"),
    ("float", "NaN", "NaN"),
    ("double", "0.1", "0.1"),
    ("double", "5", "5.0"),
    ("double", "-0.0", "-0.0"),
    ("double", "4.9E-324", "5e-324"),
    ("double", "1.7976931348623157E308", "1.7976931348623157e308"),
    ("double", "Infinity", "Infinity"),
    ("double", "-Infinity", "-Infinity"),
    (
        "uuid",
        "6774a1c0-0000-4000-8000-00000000abcd",
        r#"UUID("6774a1c0-0000-4000-8000-00000000abcd")"#,
    ),
    (
        "timeuuid",
        "c232ab00-9414-11ec-b3c8-9f6bdeced846",
        r#"UUID("c232ab00-9414-11ec-b3c8-9f6bdeced846")"#,
    ),
    (
        "timestamp",
        "1798793999999",
        r#"Timestamp("2027-01-01T08:59:59.999Z")"#,
    ),
    (
        "timestamp",
        "-1",
        r#"Timestamp("1969-12-31T23:59:59.999Z")"#,
    ),
    (
        "timestamp",
        "-12219292800001",
        r#"Timestamp("1582-10-14T23:59:59.999Z")"#,
    ),
    (
        "timestamp",
        "-62167219200000",
        r#"Timestamp("0000-01-01T00:00:00.000Z")"#,
    ),
    (
        "timestamp",
        "253402300799999",
        r#"Timestamp("9999-12-31T23:59:59.999Z")"#,
    ),
    ("timestamp", "253402300800000", "Timestamp(253402300800000)"),
    (
        "timestamp",
        "-9223372036854775808",
        "Timestamp(-9223372036854775808)",
    ),
    ("date", "'2027-01-01'", r#"Date("2027-01-01")"#),
    ("date", "2147483647", r#"Date("1969-12-31")"#),
    ("date", "0", "Date(-2147483648)"),
    ("date", "4294967295", "Date(2147483647)"),
    (
        "time",
        "'09:00:00.123456789'",
        r#"Time("09:00:00.123456789")"#,
    ),
    ("time", "'23:59:59'", r#"Time("23:59:59.000000000")"#),
    ("duration", "1y2mo3d4h5m6s", r#"Duration("1y2mo3d4h5m6s")"#),
    (
        "duration",
        "-178956970y7mo2147483647d9ns",
        r#"Duration("-178956970y7mo2147483647d9ns")"#,
    ),
    ("duration", "0s", r#"Duration("0s")"#),
    ("inet", "'192.0.2.1'", r#"Inet("192.0.2.1")"#),
    ("inet", "'2001:db8::1'", r#"Inet("2001:db8::1")"#),
    ("blob", "0xcafe", r#"Blob("0xCAFE")"#),
    ("blob", "0x", r#"Blob("0x")"#),
    ("list<int>", "[2, 1, 2]", "[2, 1, 2]"),
    ("frozen<list<text>>", "[]", "[]"),
    ("list<frozen<list<int>>>", "[[1], []]", "[[1], []]"),
    ("set<text>", "{'b', 'a'''}", r#"Set(["a'", "b"])"#),
    ("frozen<set<int>>", "{}", "Set([])"),
    (
        "map<text, int>",
        "{'b': 2, 'a''': 1}",
        r#"{"a'": 1, "b": 2}"#,
    ),
    ("frozen<map<text, int>>", "{}", "{}"),
    (
        "map<int, text>",
        "{2: 'b', 1: 'a'}",
        r#"Map([[1, "a"], [2, "b"]])"#,
    ),
    (
        "frozen<map<uuid, int>>",
        "{6774a1c0-0000-4000-8000-00000000abcd: 1}",
        r#"Map([[UUID("6774a1c0-0000-4000-8000-00000000abcd"), 1]])"#,
    ),
    (
        "tuple<int, text, boolean>",
        "(1, 'a', null)",
        r#"Tuple([1, "a", null])"#,
    ),
    ("vector<float, 3>", "[1.5, -2, 0.1]", "[1.5, -2.0, 0.1]"),
    ("vector<text, 2>", "['a', 'bc']", r#"["a", "bc"]"#),
    (
        "address",
        "{street: 'x', \"No\": 5, tags: {'t'}}",
        r#"{"street": "x", "No": 5, "tags": Set(["t"])}"#,
    ),
    (
        "address",
        "{street: 'x'}",
        r#"{"street": "x", "No": null, "tags": null}"#,
    ),
    (
        "frozen<address>",
        "{\"No\": 5}",
        r#"{"street": null, "No": 5, "tags": null}"#,
    ),
    (
        "list<frozen<address>>",
        "[{\"No\": 5}]",
        r#"[{"street": null, "No": 5, "tags": null}]"#,
    ),
];

#[test]
#[ignore = "needs a server, see docs/development.md"]
fn each_value_returns_to_the_server() {
    let server = TestServer::shared();
    let mut kinds: Vec<&str> = VALUES.iter().map(|(kind, ..)| *kind).collect();
    kinds.sort_unstable();
    kinds.dedup();
    let column = |kind: &str| {
        let position = kinds.iter().position(|known| *known == kind);
        format!("c{}", position.unwrap())
    };
    let cql = server.prepare("types", "id text PRIMARY KEY");
    cql.run("CREATE TYPE types.address (street text, \"No\" int, tags frozen<set<text>>)");
    let columns: Vec<String> = kinds
        .iter()
        .map(|kind| format!("{} {kind}", column(kind)))
        .collect();
    cql.run("DROP TABLE types.t");
    cql.run(&format!(
        "CREATE TABLE types.t (id text PRIMARY KEY, {})",
        columns.join(", ")
    ));
    let store = server.open();
    let place = table("types");
    let mut problems = Vec::new();
    for (index, (kind, literal, text)) in VALUES.iter().enumerate() {
        let column = column(kind);
        cql.run(&format!(
            "INSERT INTO types.t (id, {column}) VALUES ('raw-{index}', {literal})"
        ));
        let value_of = |id: &str| {
            let rows = documents(&store, &place, &format!("id = '{id}'"));
            rows.first()
                .map(|row| row.value.get(&column).unwrap().to_text())
        };
        let found = value_of(&format!("raw-{index}"));
        if found.as_deref() != Some(*text) {
            problems.push(format!("{kind} {literal}: {found:?} is not {text}"));
            continue;
        }
        let id = format!("own-{index}");
        let own = data(&format!(r#"{{"id": "{id}", "{column}": {text}}}"#));
        let report = apply(&store, &place, &[DocumentChange::Insert(own)]);
        let found = value_of(&id);
        if let Some(error) = report.failure {
            problems.push(format!("{kind} {text}: {error}"));
        } else if found.as_deref() != Some(*text) {
            problems.push(format!("{kind} {text} became {found:?}"));
        }
        // The deletion compares the value on the server.
        let deletion = store.documents().unwrap().apply(
            &place,
            &report.undo,
            store.permit().unwrap(),
            &Control::default(),
        );
        match deletion {
            Ok(_) if value_of(&id).is_none() => {}
            other => problems.push(format!("{kind} {text}: no deletion: {other:?}")),
        }
    }
    assert!(problems.is_empty(), "{}", problems.join("\n"));
}

#[test]
#[ignore = "needs a server, see docs/development.md"]
fn each_type_can_be_a_part_of_the_key() {
    let server = TestServer::shared();
    server.prepare(
        "key_types",
        "a uuid, b timestamp, c decimal, d blob, e frozen<list<int>>, f date, g inet, h double, \
         i text, PRIMARY KEY ((a, b), c, d, e, f, g, h)",
    );
    let store = server.open();
    let place = table("key_types");
    assert_eq!(documents(&store, &place, ""), []);
    let row = data(
        r#"{"a": UUID("6774a1c0-0000-4000-8000-00000000abcd"),
            "b": Timestamp("2027-01-01T09:00:00.000Z"), "c": 1.50, "d": Blob("0xCA"), "e": [1, 2],
            "f": Date("2027-01-01"), "g": Inet("192.0.2.1"), "h": 0.1, "i": "x"}"#,
    );
    apply(&store, &place, &[DocumentChange::Insert(row.clone())]);
    let found = documents(&store, &place, "");
    assert_eq!(found.len(), 1);
    assert_eq!(found[0].value, row);
    let Data::Object(id) = &found[0].id else {
        panic!("the identifier has the columns of the key");
    };
    let names: Vec<&str> = id.iter().map(|(name, _)| name.as_str()).collect();
    assert_eq!(names, ["a", "b", "c", "d", "e", "f", "g", "h"]);
    apply(&store, &place, &[DocumentChange::Delete(found[0].clone())]);
    assert_eq!(documents(&store, &place, ""), []);
}
