use mongodb::bson::{doc, rawdoc};

use super::*;

fn bson(text: &str) -> Result<Bson, String> {
    to_bson(&Data::parse(text).unwrap())
}

/// Checks that a value has one text, and that the text gives the same value.
#[track_caller]
fn check(value: impl Into<Bson>, text: &str) {
    let value = value.into();
    assert_eq!(from_bson(&value).unwrap().to_text(), text);
    let read = bson(text).unwrap();
    // A comparison of floating-point numbers has no difference between the zeros.
    assert_eq!(format!("{read:?}"), format!("{value:?}"));
}

#[test]
fn every_number_keeps_its_type_and_its_digits() {
    check(5, "5");
    check(i32::MIN, "-2147483648");
    check(5_i64, r#"NumberLong("5")"#);
    check(i64::MAX, r#"NumberLong("9223372036854775807")"#);
    check(i64::MIN, r#"NumberLong("-9223372036854775808")"#);
    check(5.0, "5.0");
    check(0.1, "0.1");
    check(-0.0, "-0.0");
    check(1e300, "1e300");
    check(f64::MIN_POSITIVE, "2.2250738585072014e-308");
    check(9_007_199_254_740_993.0, "9007199254740992.0");
    check(f64::NAN, "NaN");
    check(f64::INFINITY, "Infinity");
    check(f64::NEG_INFINITY, "-Infinity");
    for text in [
        "1.10",
        "NaN",
        "-Infinity",
        "9.999999999999999999999999999999999E+6144",
    ] {
        let decimal = Bson::Decimal128(text.parse().unwrap());
        check(decimal, &format!("NumberDecimal(\"{text}\")"));
    }
}

#[test]
fn a_number_of_the_user_gets_the_smallest_type() {
    assert_eq!(bson("2147483647"), Ok(Bson::Int32(i32::MAX)));
    assert_eq!(bson("2147483648"), Ok(Bson::Int64(2_147_483_648)));
    assert_eq!(bson("1e3"), Ok(Bson::Double(1000.0)));
    assert_eq!(bson("NumberInt(7)"), Ok(Bson::Int32(7)));
    assert_eq!(bson("Int32(7)"), Ok(Bson::Int32(7)));
    assert_eq!(bson("Long(7)"), Ok(Bson::Int64(7)));
    assert_eq!(bson("Double(7)"), Ok(Bson::Double(7.0)));
    assert!(bson("9223372036854775808").unwrap_err().contains("64 bits"));
    assert!(bson("1e400").unwrap_err().contains("too large"));
    assert!(
        bson("NumberInt(3000000000)")
            .unwrap_err()
            .contains("32 bits")
    );
    assert!(bson("NumberLong(1.5)").unwrap_err().contains("64 bits"));
}

#[test]
fn every_type_of_bson_returns() {
    let id = ObjectId::parse_str("6774a1c0e5b2f3a4d5c6b7a8").unwrap();
    check(id, r#"ObjectId("6774a1c0e5b2f3a4d5c6b7a8")"#);
    check(
        DateTime::from_millis(1_798_709_400_000),
        r#"ISODate("2026-12-31T09:30:00.000Z")"#,
    );
    check(
        DateTime::from_millis(-1),
        r#"ISODate("1969-12-31T23:59:59.999Z")"#,
    );
    check(
        DateTime::MAX,
        r#"ISODate("+292278994-08-17T07:12:55.807Z")"#,
    );
    let time = Timestamp {
        time: u32::MAX,
        increment: 1,
    };
    check(time, "Timestamp(4294967295, 1)");
    let uuid = Uuid::parse_str("00112233-4455-6677-8899-aabbccddeeff").unwrap();
    check(uuid, r#"UUID("00112233-4455-6677-8899-aabbccddeeff")"#);
    let binary = |subtype: u8, bytes: &[u8]| Binary {
        subtype: subtype.into(),
        bytes: bytes.into(),
    };
    check(binary(0, b"\x00\xff"), r#"BinData(0, "AP8=")"#);
    check(binary(4, b"short"), r#"BinData(4, "c2hvcnQ=")"#);
    check(binary(128, b""), r#"BinData(128, "")"#);
    check(regex("^a/b", "si").unwrap(), r#"RegExp("^a/b", "is")"#);
    check(Bson::MinKey, "MinKey()");
    check(Bson::MaxKey, "MaxKey()");
    check(Bson::Undefined, "Undefined()");
    check(Bson::Symbol("old".to_owned()), r#"Symbol("old")"#);
    let code = "function () { return 1; }".to_owned();
    check(
        Bson::JavaScriptCode(code.clone()),
        r#"Code("function () { return 1; }")"#,
    );
    let scope = doc! { "x": 1_i64 };
    check(
        Bson::JavaScriptCodeWithScope(JavaScriptCodeWithScope { code, scope }),
        r#"Code("function () { return 1; }", {"x": NumberLong("1")})"#,
    );
}

#[test]
fn a_document_keeps_the_order_and_the_references() {
    let document = doc! {
        "b": 1,
        "a": [null, true, { "c": "日本" }],
        "owner": { "$ref": "users", "$id": 7 },
        "other": { "$ref": "users", "$id": 7, "$db": "crm" },
        "more": { "$ref": "users", "$id": 7, "extra": 1 },
    };
    check(
        document,
        concat!(
            r#"{"b": 1, "a": [null, true, {"c": "日本"}], "owner": DBRef("users", 7), "#,
            r#""other": DBRef("users", 7, "crm"), "#,
            r#""more": {"$ref": "users", "$id": 7, "extra": 1}}"#,
        ),
    );
}

#[test]
fn a_damaged_text_and_an_old_pointer_are_readable() {
    // The text has two bytes, and the second one is not valid.
    let mut bytes = rawdoc! { "a": "xy" }.into_bytes();
    let position = bytes.iter().position(|byte| *byte == b'y').unwrap();
    bytes[position] = 0xff;
    let document = RawDocument::from_bytes(&bytes).unwrap();
    let read = read_document(document).unwrap();
    assert_eq!(read.to_text(), "{\"a\": \"x\u{fffd}\"}");

    let mut bytes = vec![0, 0, 0, 0, 0x0c, b'p', 0, 5, 0, 0, 0];
    bytes.extend(b"shop\0");
    bytes.extend([1; ID_LENGTH]);
    bytes.push(0);
    bytes[0] = u8::try_from(bytes.len()).unwrap();
    let read = read_document(RawDocument::from_bytes(&bytes).unwrap()).unwrap();
    let text = r#"{"p": DBPointer("shop", ObjectId("010101010101010101010101"))}"#;
    assert_eq!(read.to_text(), text);
    assert!(to_bson(&read).unwrap_err().contains("DBPointer"));
}

#[test]
fn a_condition_explains_a_wrong_value() {
    let condition = read_condition(r#"status: "open", total: {$gt: 5}, n: /^a/i"#).unwrap();
    let pattern = regex("^a", "i").unwrap();
    assert_eq!(
        condition,
        doc! { "status": "open", "total": { "$gt": 5 }, "n": pattern }
    );
    assert_eq!(read_condition("  "), Ok(Document::new()));
    for (text, message) in [
        ("a: 1, a: 2", "The field a occurs twice"),
        (r#"_id: ObjectId("1")"#, "24 hexadecimal digits"),
        ("a: Shape(1)", "no type with the name Shape"),
        ("a: MinKey(1)", "other arguments"),
        (r#"a: ISODate("today")"#, "needs a date"),
        ("a: /x/g", "the flag g"),
        (r#"a: BinData(300, "")"#, "from 0 to 255"),
    ] {
        let problem = read_condition(text).unwrap_err();
        assert!(problem.message.contains(message), "{problem:?}");
    }
}
