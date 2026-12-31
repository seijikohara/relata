//! The pages of documents.

use std::{
    collections::HashSet,
    thread,
    time::{Duration, Instant},
};

use mongodb::bson::{
    Binary, Bson, DateTime, Decimal128, Document as Fields, JavaScriptCodeWithScope, Regex,
    Timestamp, doc, oid::ObjectId, spec::BinarySubtype,
};
use yorozu_core::{
    Control, Data, DataStore, Direction, Document, DocumentQuery, Error, Place, PlaceKind,
};

use super::server::{Mongo, collection, find, open_operations, single};
use crate::servers::wait_until;

/// The number of documents of the large collection.
const MANY: i32 = 100_000;
/// The time that a cancellation can take. The operations run much longer.
pub const SHORT: Duration = Duration::from_secs(5);

fn query(filter: &str, page_size: usize) -> DocumentQuery {
    DocumentQuery {
        filter: filter.to_owned(),
        sort: Vec::new(),
        page_size,
    }
}

/// Reads all pages. Runs `between` after each page.
fn read_all(
    store: &DataStore,
    place: &Place,
    query: &DocumentQuery,
    mut between: impl FnMut(),
) -> Vec<Document> {
    let documents = store.documents().unwrap();
    let mut all = Vec::new();
    let mut mark = None;
    loop {
        let page = documents.page(place, query, mark.as_ref(), &Control::default());
        let page = page.unwrap();
        assert!(page.documents.len() <= query.page_size);
        all.extend(page.documents);
        mark = page.next;
        if mark.is_none() {
            return all;
        }
        between();
    }
}

/// Creates documents with the numbers from 0 as identifiers.
fn create_numbers(server: &Mongo, database: &str, count: i32) -> Place {
    let number = doc! { "_id": "$$this", "group": { "$mod": ["$$this", 7] } };
    let input = doc! { "$range": [0, count] };
    let documents = doc! { "$documents": { "$map": { "input": input, "in": number } } };
    let pipeline = [documents, doc! { "$out": "numbers" }].to_vec();
    server.run(
        database,
        doc! { "aggregate": 1, "pipeline": pipeline, "cursor": {} },
    );
    collection(database, "numbers")
}

fn numbers(documents: &[Document]) -> Vec<i64> {
    let ids = documents.iter().map(|document| document.id.as_integer());
    ids.collect::<Option<_>>().unwrap()
}

#[test]
#[ignore = "needs a server, see docs/development.md"]
fn of_mongo_continue_over_many_pages() {
    let server = single();
    let place = create_numbers(&server, "of_pages", MANY);
    let store = server.open();
    let all = numbers(&read_all(&store, &place, &query("", 5_000), || {}));
    assert_eq!(all.len(), 100_000);
    assert_eq!(all.iter().collect::<HashSet<_>>().len(), 100_000);
    // The identifier decides the order inside each group.
    let mut sorted = query("_id: { $lt: 20000 }", 3_000);
    sorted.sort = vec![("group".to_owned(), Direction::Descending)];
    let mut expected: Vec<i64> = (0..20_000).collect();
    expected.sort_by_key(|number| (-(number % 7), *number));
    assert_eq!(numbers(&read_all(&store, &place, &sorted, || {})), expected);

    let documents = store.documents().unwrap();
    let count = |filter: &str| documents.count(&place, filter, &Control::default());
    assert_eq!(count(""), Ok(100_000));
    assert_eq!(count("{ group: 0, _id: { $lt: 70 } }"), Ok(10));
    assert_eq!(count("group: 9"), Ok(0));
}

#[test]
#[ignore = "needs a server, see docs/development.md"]
fn of_mongo_continue_after_a_lost_cursor() {
    let server = Mongo::start(Default::default());
    let place = create_numbers(&server, "shop", 1_000);
    let store = server.open();
    let all: Vec<i64> = (0..1_000).collect();
    let end_cursors = || {
        server.admin(doc! { "killAllSessions": [] });
    };
    let read = read_all(&store, &place, &query("", 150), end_cursors);
    assert_eq!(numbers(&read), all);
    let restart = || {
        server.stop();
        server.launch();
    };
    let read = read_all(&store, &place, &query("", 400), restart);
    assert_eq!(numbers(&read), all);

    // Yorozu closes the oldest lists.
    let documents = store.documents().unwrap();
    let mut open = Vec::new();
    for size in 10..30 {
        let query = query("", size);
        let page = documents.page(&place, &query, None, &Control::default());
        open.push((query, page.unwrap().next.unwrap()));
    }
    let status = server.admin(doc! { "serverStatus": 1 });
    let cursors = status
        .get_document("metrics")
        .unwrap()
        .get_document("cursor")
        .unwrap();
    let cursors = cursors
        .get_document("open")
        .unwrap()
        .get_i64("total")
        .unwrap();
    assert!(cursors <= 10, "{cursors} cursors are open");
    for (query, mark) in open {
        let page = documents.page(&place, &query, Some(&mark), &Control::default());
        let first = page.unwrap().documents[0].id.as_integer();
        assert_eq!(first, i64::try_from(query.page_size).ok());
    }
}

#[test]
#[ignore = "needs a server, see docs/development.md"]
fn of_mongo_keep_every_type() {
    let server = single();
    let id = ObjectId::parse_str("6774a1c0e5b2f3a4d5c6b7a8").unwrap();
    let decimal: Decimal128 = "1.10".parse().unwrap();
    let pattern = Regex {
        pattern: "^a".try_into().unwrap(),
        options: "i".try_into().unwrap(),
    };
    let scope = doc! { "x": 1 };
    let code = JavaScriptCodeWithScope {
        code: "return x".to_owned(),
        scope,
    };
    let binary = Binary {
        subtype: BinarySubtype::Generic,
        bytes: vec![0, 255],
    };
    let content = doc! {
        "_id": id,
        "int": 5,
        "long": 5_i64,
        "limit": i64::MIN,
        "double": 5.0,
        "zero": -0.0,
        "nan": f64::NAN,
        "decimal": decimal,
        "early": DateTime::from_millis(-1),
        "late": DateTime::from_millis(253_402_300_800_000),
        "time": Timestamp { time: 7, increment: 1 },
        "uuid": mongodb::bson::Uuid::from_bytes([1; 16]),
        "binary": binary,
        "pattern": pattern,
        "min": Bson::MinKey,
        "max": Bson::MaxKey,
        "code": code,
        "reference": { "$ref": "users", "$id": 1 },
        "null": null,
    };
    let database = "of_types";
    server.run(database, doc! { "insert": "all", "documents": [&content] });
    let store = server.open();
    let place = collection(database, "all");
    let filter = r#"_id: ObjectId("6774a1c0e5b2f3a4d5c6b7a8"), limit: NumberLong("-9223372036854775808"),
        late: { $gt: ISODate("9999-12-31") }, "reference.$id": 1, zero: -0.0"#;
    let read = read_all(&store, &place, &query(filter, 10), || {});
    let expected = concat!(
        r#"{"_id": ObjectId("6774a1c0e5b2f3a4d5c6b7a8"), "int": 5, "long": NumberLong("5"), "#,
        r#""limit": NumberLong("-9223372036854775808"), "double": 5.0, "zero": -0.0, "#,
        r#""nan": NaN, "decimal": NumberDecimal("1.10"), "#,
        r#""early": ISODate("1969-12-31T23:59:59.999Z"), "#,
        r#""late": ISODate("+010000-01-01T00:00:00.000Z"), "time": Timestamp(7, 1), "#,
        r#""uuid": UUID("01010101-0101-0101-0101-010101010101"), "binary": BinData(0, "AP8="), "#,
        r#""pattern": RegExp("^a", "i"), "min": MinKey(), "max": MaxKey(), "#,
        r#""code": Code("return x", {"x": 1}), "reference": DBRef("users", 1), "null": null}"#,
    );
    assert_eq!(read[0].value.to_text(), expected);
    assert_eq!(read[0].id.type_name(), "ObjectId");

    // Yorozu writes the same content.
    let copy = Place::new(PlaceKind::Collection, [database, "copy"]);
    let change = [yorozu_core::DocumentChange::Insert(read[0].value.clone())];
    let documents = store.documents().unwrap();
    let permit = store.permit().unwrap();
    documents
        .apply(&copy, &change, permit, &Control::default())
        .unwrap();
    let copied: Vec<Fields> = find(&server, &copy, doc! {});
    // A comparison of the texts finds also a different zero and a number that is not equal
    // to itself.
    assert_eq!(format!("{copied:?}"), format!("{:?}", [content]));
}

#[test]
#[ignore = "needs a server, see docs/development.md"]
fn of_mongo_can_be_large() {
    let server = single();
    let database = "of_large";
    let content = "x".repeat(4 << 20);
    for number in 0..20 {
        let document = doc! { "_id": number, "content": &content };
        server.run(
            database,
            doc! { "insert": "large", "documents": [document] },
        );
    }
    let store = server.open();
    let place = collection(database, "large");
    let documents = store.documents().unwrap();
    let page = documents.page(&place, &query("", 100), None, &Control::default());
    let page = page.unwrap();
    // The size limits the page.
    assert!(
        (8..=9).contains(&page.documents.len()),
        "{}",
        page.documents.len()
    );
    assert!(page.next.is_some());
    let all = read_all(&store, &place, &query("", 100), || {});
    assert_eq!(numbers(&all), (0..20).collect::<Vec<i64>>());
    let text = all[19].value.get("content").and_then(Data::as_text);
    assert_eq!(text.map(str::len), Some(content.len()));
}

#[test]
#[ignore = "needs a server, see docs/development.md"]
fn of_mongo_explain_a_wrong_condition() {
    let server = single();
    let store = server.open();
    let documents = store.documents().unwrap();
    let place = collection("of_conditions", "orders");
    assert_eq!(documents.check(&documents.example(&place)), Ok(()));
    let problem = documents.check("{ status: }").unwrap_err();
    let page = documents.page(&place, &query("{ status: }", 10), None, &Control::default());
    assert_eq!(page.unwrap_err(), Error::Syntax(problem));
    let page = documents.page(&place, &query("$wrong: 1", 10), None, &Control::default());
    let Error::Server(error) = page.unwrap_err() else {
        panic!("the server accepted an unknown operator");
    };
    assert_eq!(error.code, "2");
    assert!(error.message.contains("$wrong"), "{error}");
    // A missing collection has no documents.
    assert_eq!(read_all(&store, &place, &query("", 10), || {}), []);
}

#[test]
#[ignore = "needs a server, see docs/development.md"]
fn of_mongo_stop_after_a_cancellation() {
    let server = single();
    let database = "of_cancellation";
    let place = create_numbers(&server, database, 1_000);
    let store = server.open();
    let documents = store.documents().unwrap();
    let slow = "{ $where: 'sleep(100) || true' }";
    let read = |control: &Control| documents.page(&place, &query(slow, 1_000), None, control);
    let count = |control: &Control| documents.count(&place, slow_count(), control);
    let is_active = || open_operations(&server, database) > 0;
    for work in [
        &(|control: &Control| read(control).map(drop)) as &(dyn Fn(&Control) -> _ + Sync),
        &(|control: &Control| count(control).map(drop)),
    ] {
        let control = Control::default();
        thread::scope(|scope| {
            let running = scope.spawn(|| work(&control));
            wait_until(is_active);
            let start = Instant::now();
            control.cancel();
            assert_eq!(running.join().unwrap(), Err(Error::Canceled));
            assert!(start.elapsed() < SHORT);
            assert!(!is_active());
        });
    }
    // The connection is still usable.
    assert_eq!(documents.count(&place, "", &Control::default()), Ok(1_000));

    // The end of the connection also ends the work.
    thread::scope(|scope| {
        let running = scope.spawn(|| read(&Control::default()));
        wait_until(is_active);
        store.close();
        assert_eq!(running.join().unwrap(), Err(Error::Closed));
        assert!(!is_active());
    });
}

/// A condition that needs much time for each document.
fn slow_count() -> &'static str {
    "{ $expr: { $function: { body: 'function () { sleep(100); return true; }', args: [], \
     lang: 'js' } } }"
}
