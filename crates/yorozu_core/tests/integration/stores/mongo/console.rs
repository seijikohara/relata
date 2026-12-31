//! The commands of the console.

use std::{thread, time::Instant};

use mongodb::bson::doc;
use yorozu_core::{
    Access, Command, Control, Data, DataStore, DocumentChange, Error, Place, PlaceKind, Reply,
};

use super::{
    documents::SHORT,
    server::{Mongo, collection, find, group, open_cursors, open_operations, single, try_open},
};
use crate::servers::wait_until;

/// The limit of a result in the tests.
const LIMIT: usize = 1_500;
/// An aggregation that needs some minutes, and that no index makes shorter. It depends on
/// a field, so the server cannot calculate the lists before it runs the command.
const SLOW: &str = "[{ $limit: 1 }, { $project: { a: { $range: [0, { $add: ['$_id', 1000000] }] } } }, \
     { $unwind: '$a' }, { $project: { b: { $range: [0, { $add: ['$_id', 1000000] }] } } }, \
     { $unwind: '$b' }, { $match: { b: -1 } }]";

fn database(name: &str) -> Place {
    Place::new(PlaceKind::Database, [name])
}

fn only(store: &DataStore, text: &str) -> Command {
    let mut commands = store.console().plan(text, 0..text.len());
    assert_eq!(commands.len(), 1, "{text}");
    commands.remove(0)
}

fn try_run(store: &DataStore, name: &str, text: &str) -> Result<Vec<Reply>, Error> {
    let command = only(store, text);
    let permit = match command.access {
        Access::Read => None,
        Access::Write => Some(store.permit()?),
    };
    let mut replies = Vec::new();
    let place = database(name);
    let on_reply = &mut |reply| replies.push(reply);
    let control = Control::default();
    let console = store.console();
    console.run(&command, Some(&place), LIMIT, permit, &control, on_reply)?;
    Ok(replies)
}

fn run(store: &DataStore, name: &str, text: &str) -> Vec<Reply> {
    try_run(store, name, text).unwrap_or_else(|error| panic!("{text}: {error}"))
}

/// Runs a command with one message as the result.
fn message(store: &DataStore, name: &str, text: &str) -> String {
    let replies = run(store, name, text);
    let [Reply::Message(message)] = replies.as_slice() else {
        panic!("{text}: {replies:?}");
    };
    message.clone()
}

fn documents(texts: &[&str]) -> Vec<Reply> {
    let documents = texts.iter().map(|text| Data::parse(text).unwrap());
    vec![Reply::Documents(documents.collect())]
}

fn rows(columns: &[&str], rows: &[&[&str]]) -> Vec<Reply> {
    let columns = columns.iter().map(|column| (*column).to_owned()).collect();
    let rows = rows
        .iter()
        .map(|row| row.iter().map(|cell| Data::parse(cell).unwrap()).collect());
    let rows = rows.collect();
    vec![Reply::Rows { columns, rows }]
}

fn number(number: i32) -> Vec<Reply> {
    vec![Reply::Value(Data::integer(number))]
}

#[test]
#[ignore = "needs a server, see docs/development.md"]
fn of_mongo_reads() {
    let server = single();
    let name = "of_reads";
    let items = (1..=3).map(|number| doc! { "_id": number, "kind": number % 2, "tags": ["a"] });
    let items: Vec<_> = items.collect();
    server.run(name, doc! { "insert": "items", "documents": items });
    server.run(
        name,
        doc! { "create": "open", "viewOn": "items", "pipeline": [] },
    );
    let store = server.open();
    let read = |text: &str| run(&store, name, text);
    let first = r#"{"_id": 1, "kind": 1}"#;
    assert_eq!(
        read("db.items.find({ _id: 1 }, { tags: 0 })"),
        documents(&[first])
    );
    assert_eq!(
        read("db.items.findOne({ _id: 1 }, { tags: 0 })"),
        documents(&[first])
    );
    assert_eq!(
        read("db.items.find({}, { _id: 1 }).sort({ _id: -1 }).skip(1).limit(1)"),
        documents(&[r#"{"_id": 2}"#])
    );
    assert_eq!(read("db.items.find({ _id: 9 })"), documents(&[]));
    assert_eq!(
        message(&store, name, "db.items.findOne({ _id: 9 })"),
        "No document fits the condition."
    );
    assert_eq!(
        read(
            "db.items.aggregate([{ $group: { _id: '$kind', n: { $sum: 1 } } }, { $sort: { _id: 1 } }])"
        ),
        documents(&[r#"{"_id": 0, "n": 1}"#, r#"{"_id": 1, "n": 2}"#])
    );
    assert_eq!(read("db.items.countDocuments({ kind: 1 })"), number(2));
    assert_eq!(read("db.items.countDocuments({ kind: 7 })"), number(0));
    assert_eq!(read("db.items.estimatedDocumentCount()"), number(3));
    assert_eq!(
        read("db.items.find({ kind: 1 }).limit(1).count()"),
        number(2)
    );
    assert_eq!(
        read("db.items.distinct('kind')"),
        rows(&["kind"], &[&["0"], &["1"]])
    );
    assert_eq!(
        read("db.getCollectionNames()"),
        rows(&["name"], &[&["'items'"], &["'open'"], &["'system.views'"]])
    );
    let kinds: &[&[&str]] = &[
        &["'items'", "'collection'"],
        &["'open'", "'view'"],
        &["'system.views'", "'collection'"],
    ];
    assert_eq!(read("show collections"), rows(&["name", "type"], kinds));
    assert_eq!(
        read("db.runCommand({ count: 'items', query: { kind: 1 } })").len(),
        1
    );
    assert_eq!(
        read("db.runCommand({ find: 'items', filter: { _id: 1 }, projection: { tags: 0 } })"),
        documents(&[first])
    );

    let field = |text: &str, field: &str| match read(text).as_slice() {
        [Reply::Value(value)] => value.get(field).cloned(),
        [Reply::Documents(documents)] => documents[0].get(field).cloned(),
        replies => panic!("{text}: {replies:?}"),
    };
    assert_eq!(
        field("db.items.getIndexes()", "name"),
        Some(Data::text("_id_"))
    );
    assert_eq!(field("db.items.stats()", "count"), Some(Data::integer(3)));
    assert_eq!(field("db.stats()", "db"), Some(Data::text(name)));
    assert_eq!(
        field("db.getCollectionInfos({ name: 'open' })", "type"),
        Some(Data::text("view"))
    );
    assert_eq!(
        field("db.adminCommand('ping')", "ok"),
        Some(Data::Number("1.0".to_owned()))
    );
    assert!(field("db.serverStatus()", "$clusterTime").is_none());
    assert!(field("db.currentOp({ 'command.currentOp': 1 })", "opid").is_some());
    let version = Data::text(store.info().version);
    assert_eq!(read("db.version()"), [Reply::Value(version)]);
    let Some(Reply::Rows { rows, .. }) = read("show dbs").pop() else {
        panic!("a list of the databases is missing");
    };
    let row = rows.iter().find(|row| row[0] == Data::text(name)).unwrap();
    assert_eq!(
        (row[1].type_name(), &row[2]),
        ("NumberLong", &Data::Bool(false))
    );

    // A command without a database.
    let command = only(&store, "db.items.find()");
    let console = store.console();
    let error = console.run(&command, None, 9, None, &Control::default(), &mut |_| {});
    let error = error.unwrap_err();
    assert!(error.to_string().contains("getSiblingDB"), "{error}");
    let text = "db.getSiblingDB('of_reads').items.countDocuments()";
    assert_eq!(run(&store, "other", text), number(3));
    let error = try_run(&store, name, "db.items.find({ $wrong: 1 })").unwrap_err();
    assert!(matches!(error, Error::Server(error) if error.code == "2"));
}

#[test]
#[ignore = "needs a server, see docs/development.md"]
fn of_mongo_changes() {
    let server = single();
    let name = "of_console_changes";
    let store = server.open();
    let place = collection(name, "items");
    let steps = [
        (
            "db.items.insertOne({ _id: 1, n: 1 })",
            "Inserted the document 1.",
        ),
        (
            "db.items.insertMany([{ _id: 2, n: 1 }, { _id: 3, n: 2 }])",
            "Inserted 2 documents.",
        ),
        (
            "db.items.updateMany({ n: 1 }, { $inc: { n: 1 } })",
            "Found 2 documents. Changed 2 documents.",
        ),
        (
            "db.items.updateOne({ _id: 7 }, { $set: { n: 7 } }, { upsert: true })",
            "Found 0 documents. Changed 0 documents. Inserted the document 7.",
        ),
        (
            "db.items.replaceOne({ _id: 7 }, { m: 1 })",
            "Found 1 document. Changed 1 document.",
        ),
        ("db.items.deleteOne({ n: 2 })", "Deleted 1 document."),
        (
            "db.items.bulkWrite([{ insertOne: { document: { _id: 8 } } }, { updateMany: \
             { filter: {}, update: { $set: { x: 0 } } } }, { deleteOne: { filter: { _id: 8 } } }])",
            "Inserted 1 document. Found 4 documents. Changed 4 documents. Deleted 1 document.",
        ),
        ("db.items.createIndex({ n: -1 })", "Created the index n_-1."),
        (
            "db.items.createIndex({ n: -1 })",
            "The server already has the index n_-1.",
        ),
        ("db.items.dropIndex('n_-1')", "Removed an index of items."),
        (
            "db.items.aggregate([{ $out: 'copy' }])",
            "The server stored the result.",
        ),
        ("db.createCollection('new')", "Created the collection new."),
        (
            "db.copy.renameCollection('new', true)",
            "Renamed the collection copy to new.",
        ),
        ("db.new.deleteMany({})", "Deleted 3 documents."),
        ("db.new.drop()", "Removed the collection new."),
    ];
    for (text, expected) in steps {
        assert_eq!(message(&store, name, text), expected, "{text}");
    }
    let found =
        "db.items.findOneAndUpdate({ _id: 7 }, { $set: { m: 2 } }, { returnDocument: 'after' })";
    assert_eq!(
        run(&store, name, found),
        documents(&[r#"{"_id": 7, "m": 2, "x": 0}"#])
    );
    let expected = [
        doc! { "_id": 2, "n": 2, "x": 0 },
        doc! { "_id": 3, "n": 2, "x": 0 },
        doc! { "_id": 7, "m": 2, "x": 0 },
    ];
    assert_eq!(find(&server, &place, doc! {}), expected);

    // A failure tells how much the command changed before.
    for (options, count, id) in [("{}", 2, 20), ("{ ordered: false }", 4, 30)] {
        let next = id + 1;
        let text = format!(
            "db.items.bulkWrite([{{ insertOne: {{ document: {{ _id: {id} }} }} }}, {{ updateOne: \
             {{ filter: {{ _id: {id} }}, update: {{ $set: {{ a: 1 }} }} }} }}, {{ insertOne: \
             {{ document: {{ _id: 2 }} }} }}, {{ deleteOne: {{ filter: {{ _id: {id} }} }} }}, \
             {{ insertOne: {{ document: {{ _id: {next} }} }} }}], {options})"
        );
        let error = try_run(&store, name, &text).unwrap_err();
        let expected = format!("The other parts of the command changed {count} documents.");
        assert!(error.to_string().contains(&expected), "{error}");
    }
    let count = find(&server, &place, doc! { "_id": { "$gte": 20 } }).len();
    assert_eq!(count, 2);
    let text = format!("Removed the database {name}.");
    assert_eq!(message(&store, name, "db.dropDatabase()"), text);
    assert_eq!(
        find(&server, &place, doc! {}),
        Vec::<mongodb::bson::Document>::new()
    );
}

#[test]
#[ignore = "needs a server, see docs/development.md"]
fn of_mongo_runs_the_commands_that_yorozu_writes() {
    let server = single();
    let name = "of_written_commands";
    let place = collection(name, "a-b");
    let index = doc! { "key": { "n": 1 }, "name": "by n", "unique": true };
    server.run(name, doc! { "createIndexes": "a-b", "indexes": [index] });
    let store = server.open();
    let structure = store.structure(&place, &Control::default()).unwrap();
    server.run(name, doc! { "drop": "a-b" });
    let text = structure.definition.unwrap();
    for command in store.console().plan(&text, 0..text.len()) {
        run(&store, name, &command.text);
    }
    assert_eq!(
        store
            .structure(&place, &Control::default())
            .unwrap()
            .definition,
        Some(text)
    );

    let value = |text: &str| Data::parse(text).unwrap();
    let before = value(r#"{"_id": 1, "n": 5, "a.b": NumberLong("7"), "s": "it's"}"#);
    let after = value(r#"{"_id": 1, "n": 6, "a.b": NumberLong("7")}"#);
    let moved = value(r#"{"_id": 1, "a.b": NumberLong("7"), "n": 6}"#);
    let document = |value: &Data| yorozu_core::Document {
        id: Data::integer(1),
        value: value.clone(),
        version: None,
    };
    let replace = |before: &Data, after: &Data| DocumentChange::Replace {
        before: document(before),
        after: after.clone(),
    };
    let changes = [
        DocumentChange::Insert(before.clone()),
        replace(&before, &after),
        replace(&after, &moved),
        DocumentChange::Delete(document(&moved)),
    ];
    let plan = store.documents().unwrap().plan(&place, &changes).unwrap();
    let expected = [
        "Inserted the document 1.",
        "Found 1 document. Changed 1 document.",
        "Found 1 document. Changed 1 document.",
        "Deleted 1 document.",
    ];
    for (command, expected) in plan.commands.iter().zip(expected) {
        assert_eq!(message(&store, name, command), expected, "{command}");
    }
}

#[test]
#[ignore = "needs a server, see docs/development.md"]
fn of_mongo_stops_at_the_limit() {
    let server = Mongo::start(Default::default());
    let name = "shop";
    let range = doc! { "$range": [0, 5_000] };
    let numbers = doc! { "$map": { "input": range, "in": { "_id": "$$this" } } };
    let pipeline = [doc! { "$documents": numbers }, doc! { "$out": "numbers" }].to_vec();
    server.run(
        name,
        doc! { "aggregate": 1, "pipeline": pipeline, "cursor": {} },
    );
    let store = server.open();
    for (text, expected, is_truncated) in [
        ("db.numbers.find()", LIMIT, true),
        ("db.numbers.aggregate([{ $sort: { _id: 1 } }])", LIMIT, true),
        (
            "db.runCommand({ find: 'numbers', batchSize: 10 })",
            LIMIT,
            true,
        ),
        ("db.numbers.find().limit(1500)", LIMIT, false),
        ("db.numbers.find().limit(1200)", 1_200, false),
        ("db.numbers.distinct('_id')", LIMIT, true),
    ] {
        let replies = run(&store, name, text);
        let counts = replies.iter().map(|reply| match reply {
            Reply::Documents(documents) => documents.len(),
            Reply::Rows { rows, .. } => rows.len(),
            _ => 0,
        });
        assert_eq!(counts.sum::<usize>(), expected, "{text}");
        assert_eq!(
            replies.last() == Some(&Reply::Truncated),
            is_truncated,
            "{text}"
        );
    }
    // The server keeps no part of the results.
    wait_until(|| open_cursors(&server) == 0);

    // Large documents reach the limit of the size.
    let content = "x".repeat(8 << 20);
    for number in 0..10 {
        let document = doc! { "_id": number, "content": &content };
        server.run(name, doc! { "insert": "large", "documents": [document] });
    }
    let replies = run(&store, name, "db.large.find()");
    let count = replies.iter().map(|reply| match reply {
        Reply::Documents(documents) => documents.len(),
        _ => 0,
    });
    assert_eq!(count.sum::<usize>(), 8);
    assert_eq!(replies.last(), Some(&Reply::Truncated));
    wait_until(|| open_cursors(&server) == 0);
}

#[test]
#[ignore = "needs a server, see docs/development.md"]
fn of_mongo_protects_the_data() {
    let server = single();
    let name = "of_protection";
    server.run(
        name,
        doc! { "insert": "items", "documents": [{ "_id": 1 }] },
    );
    let mut profile = server.profile();
    profile.is_protected = true;
    let store = try_open(profile).unwrap();
    let console = store.console();
    let place = database(name);
    for text in [
        "db.items.deleteMany({})",
        "db.items.aggregate([{ $out: 'copy' }])",
        "db.items.aggregate([{ $merge: { into: 'copy' } }])",
        "db.items.aggregate([{ $facet: { a: [{ $out: 'copy' }] } }])",
        "db.items.aggregate([{ $unionWith: { coll: 'items', pipeline: [{ $out: 'copy' }] } }])",
        "db.runCommand({ aggregate: 'items', pipeline: [{ $out: 'copy' }], cursor: {} })",
        "db.runCommand({ delete: 'items', deletes: [{ q: {}, limit: 0 }] })",
        "db.adminCommand({ setParameter: 1, notablescan: true })",
        "db.runCommand({ explain: { delete: 'items', deletes: [{ q: {}, limit: 0 }] } })",
        "db.items.drop()",
    ] {
        let mut command = only(&store, text);
        assert_eq!(command.access, Access::Write, "{text}");
        // The rules do not depend on the plan.
        command.access = Access::Read;
        let on_reply = &mut |reply| panic!("{text}: {reply:?}");
        let result = console.run(
            &command,
            Some(&place),
            9,
            None,
            &Control::default(),
            on_reply,
        );
        assert_eq!(result, Err(Error::Protected), "{text}");
    }
    assert_eq!(run(&store, name, "db.items.countDocuments()"), number(1));
    assert_eq!(
        run(&store, name, "db.getCollectionNames()"),
        rows(&["name"], &[&["'items'"]])
    );
}

#[test]
#[ignore = "needs a server, see docs/development.md"]
fn of_mongo_explains_without_a_change() {
    let server = single();
    let name = "of_explanations";
    let index = doc! { "key": { "a": 1 }, "name": "a_1" };
    server.run(name, doc! { "createIndexes": "items", "indexes": [index] });
    server.run(
        name,
        doc! { "insert": "items", "documents": [{ "_id": 1, "a": 1 }] },
    );
    let store = server.open();
    let place = database(name);
    let explain = |text: &str| {
        let command = only(&store, text);
        let plan = store
            .console()
            .explain(&command, Some(&place), &Control::default());
        plan.unwrap()
    };
    let plan = explain("db.items.find({ a: 1 })").unwrap().to_text();
    assert!(
        plan.contains("queryPlanner") && plan.contains("a_1"),
        "{plan}"
    );
    assert!(!plan.contains("executionStats"), "{plan}");
    for text in [
        "db.items.deleteMany({ a: 1 })".to_owned(),
        "db.items.updateMany({ a: 1 }, { $set: { b: 1 } })".to_owned(),
        "db.items.findOneAndDelete({ a: 1 })".to_owned(),
        "db.items.aggregate([{ $out: 'copy' }])".to_owned(),
        "db.items.countDocuments()".to_owned(),
        "db.items.distinct('a')".to_owned(),
        format!("db.items.aggregate({SLOW})"),
    ] {
        assert!(explain(&text).is_some(), "{text}");
    }
    assert_eq!(explain("db.items.insertOne({ _id: 2 })"), None);
    let items = find(&server, &collection(name, "items"), doc! {});
    assert_eq!(items, [doc! { "_id": 1, "a": 1 }]);
    assert!(find(&server, &collection(name, "copy"), doc! {}).is_empty());
}

fn stop_after_a_cancellation(server: &Mongo) {
    let name = "of_stopped_commands";
    server.run(
        name,
        doc! { "insert": "items", "documents": [{ "_id": 1 }] },
    );
    let store = server.open();
    let stages = SLOW.strip_suffix(']').unwrap();
    let store_result = format!("{stages}, {{ $out: 'copy' }}]");
    let place = database(name);
    for text in [
        format!("db.items.aggregate({SLOW})"),
        format!("db.items.aggregate({store_result})"),
        "db.items.find({ $where: 'while (true) {}' })".to_owned(),
        "db.items.countDocuments({ $expr: { $function: { lang: 'js', args: [], body: \
         'function () { while (true) {} }' } } })"
            .to_owned(),
        "db.items.updateMany({ $where: 'while (true) {}' }, { $set: { a: 1 } })".to_owned(),
    ] {
        let command = only(&store, &text);
        let permit = (command.access == Access::Write).then(|| store.permit().unwrap());
        let control = Control::default();
        thread::scope(|scope| {
            let running = scope.spawn(|| {
                let on_reply = &mut |reply| panic!("{reply:?}");
                let console = store.console();
                console.run(&command, Some(&place), LIMIT, permit, &control, on_reply)
            });
            wait_until(|| running.is_finished() || open_operations(server, name) > 0);
            assert!(!running.is_finished(), "{text}: {:?}", running.join());
            let start = Instant::now();
            control.cancel();
            assert_eq!(running.join().unwrap(), Err(Error::Canceled), "{text}");
            assert!(start.elapsed() < SHORT, "{text}");
            assert_eq!(open_operations(server, name), 0, "{text}");
        });
    }
    // The next command does not wait for the canceled one.
    assert_eq!(run(&store, name, "db.items.countDocuments()"), number(1));
    assert!(find(server, &collection(name, "copy"), doc! {}).is_empty());
}

#[test]
#[ignore = "needs a server, see docs/development.md"]
fn of_mongo_stops_after_a_cancellation() {
    stop_after_a_cancellation(&single());
    stop_after_a_cancellation(&group());
}

#[test]
#[ignore = "needs a server, see docs/development.md"]
fn of_mongo_suggests_the_names_that_it_read() {
    let server = single();
    let name = "of_suggestions";
    server.run(
        name,
        doc! { "insert": "orders", "documents": [{ "_id": 1, "total": 5 }] },
    );
    let store = server.open();
    let place = database(name);
    let suggest = |text: &str| {
        let found = store.console().suggest(text, text.len(), Some(&place));
        let names = found
            .candidates
            .into_iter()
            .map(|candidate| candidate.label);
        names.collect::<Vec<_>>()
    };
    assert!(!suggest("db.ord").contains(&"orders".to_owned()));
    store.places(Some(&place), &Control::default()).unwrap();
    assert_eq!(suggest("db.ord"), ["orders"]);
    let orders = collection(name, "orders");
    store.structure(&orders, &Control::default()).unwrap();
    assert_eq!(suggest("db.orders.find({ tot"), ["total"]);
}
