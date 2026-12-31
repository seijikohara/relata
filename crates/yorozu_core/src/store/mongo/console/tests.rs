//! The commands of the server for the commands of the user.

use mongodb::bson::{Document, doc};

use super::{
    plan,
    request::{Answer, Request, request},
};
use crate::{Access, Command};

fn translate(text: &str) -> Request {
    request(text, Some("shop")).unwrap_or_else(|problem| panic!("{text}: {problem:?}"))
}

/// Returns the only command of the server.
fn command(text: &str) -> Document {
    let mut request = translate(text);
    assert_eq!(request.commands.len(), 1);
    request.commands.remove(0)
}

fn problem(text: &str) -> String {
    let problem = request(text, Some("shop")).expect_err(text);
    assert!(text.get(problem.range).is_some());
    problem.message
}

#[test]
fn a_query_has_the_options_of_its_cursor() {
    let text = "db.orders.find({ a: 1 }, { b: 1 }).sort({ c: -1 }).skip(2).limit(3).hint('x')\
                .collation({ locale: 'en' }).maxTimeMS(50).projection({ d: 1 }).toArray()";
    let expected = doc! {
        "find": "orders", "filter": { "a": 1 }, "projection": { "d": 1 }, "sort": { "c": -1 },
        "skip": 2_i64, "limit": 3_i64, "hint": "x", "collation": { "locale": "en" },
        "maxTimeMS": 50_i64,
    };
    assert_eq!(command(text), expected);
    assert_eq!(command("db.a.find()"), doc! { "find": "a", "filter": {} });
    let text = "db.a.find({ b: 1 }).limit(5).hint({ b: 1 }).count()";
    assert_eq!(
        command(text),
        doc! { "count": "a", "query": { "b": 1 }, "hint": { "b": 1 } }
    );
    assert_eq!(translate(text).answer, Answer::Count);
    let text = "db.a.find({}, null, { sort: { a: 1 } }).explain('executionStats')";
    let find = doc! { "find": "a", "filter": {}, "sort": { "a": 1 } };
    assert_eq!(
        command(text),
        doc! { "explain": find, "verbosity": "executionStats" }
    );
    let text = "db.a.findOne({ b: 1 })";
    let find = doc! { "find": "a", "filter": { "b": 1 }, "limit": 1, "singleBatch": true };
    assert_eq!(command(text), find);
}

#[test]
fn other_operations_read() {
    let group = doc! { "$group": { "_id": 1, "n": { "$sum": 1 } } };
    for (text, expected) in [
        (
            "db.a.aggregate([{ $match: { b: 1 } }], { allowDiskUse: true }).pretty()",
            doc! {
                "aggregate": "a", "pipeline": [{ "$match": { "b": 1 } }], "cursor": {},
                "allowDiskUse": true,
            },
        ),
        (
            "db.a.countDocuments({ b: 1 }, { limit: 5, hint: 'x', skip: 2 })",
            doc! {
                "aggregate": "a",
                "pipeline": [{ "$match": { "b": 1 } }, { "$skip": 2 }, { "$limit": 5 }, group],
                "cursor": {}, "hint": "x",
            },
        ),
        ("db.a.estimatedDocumentCount()", doc! { "count": "a" }),
        (
            "db.a.distinct('b')",
            doc! { "distinct": "a", "key": "b", "query": {} },
        ),
        ("db.a.getIndexes()", doc! { "listIndexes": "a" }),
        (
            "db.a.stats({ scale: 1024 })",
            doc! { "collStats": "a", "scale": 1024 },
        ),
        ("db.stats(1024)", doc! { "dbStats": 1, "scale": 1024 }),
        (
            "db.serverStatus({ repl: 0 })",
            doc! { "serverStatus": 1, "repl": 0 },
        ),
        ("db.version()", doc! { "buildInfo": 1 }),
        ("db.currentOp(true)", doc! { "currentOp": 1, "$all": true }),
        (
            "db.currentOp({ op: 'query' })",
            doc! { "currentOp": 1, "op": "query" },
        ),
        ("db.runCommand('ping')", doc! { "ping": 1 }),
        ("db.adminCommand({ hello: 1 })", doc! { "hello": 1 }),
        (
            "db.getCollectionInfos({ name: 'a' })",
            doc! { "listCollections": 1, "filter": { "name": "a" } },
        ),
    ] {
        assert_eq!(command(text), expected, "{text}");
        assert_eq!(translate(text).access(), Access::Read, "{text}");
        assert_eq!(translate(text).danger(), None, "{text}");
    }
    for text in [
        "db.version()",
        "db.currentOp()",
        "db.serverStatus()",
        "db.adminCommand('ping')",
    ] {
        assert_eq!(
            request(text, None).unwrap().database.as_deref(),
            Some("admin")
        );
    }
    let request = translate("db.getSiblingDB('crm').users.find()");
    assert_eq!(request.database.as_deref(), Some("crm"));
}

#[test]
fn a_change_has_a_condition_and_an_operator() {
    let locale = doc! { "locale": "simple" };
    for (text, expected) in [
        (
            "db.a.updateOne({ _id: 1 }, { $set: { b: 1 } }, { collation: { locale: 'simple' } })",
            doc! { "update": "a", "updates": [
                { "q": { "_id": 1 }, "u": { "$set": { "b": 1 } }, "multi": false, "collation": &locale },
            ] },
        ),
        (
            "db.a.updateMany({}, [{ $set: { b: '$c' } }], { upsert: true, comment: 'x' })",
            doc! {
                "update": "a",
                "updates": [{ "q": {}, "u": [{ "$set": { "b": "$c" } }], "multi": true, "upsert": true }],
                "comment": "x",
            },
        ),
        (
            "db.a.replaceOne({ _id: 1 }, { b: 1 })",
            doc! { "update": "a", "updates": [{ "q": { "_id": 1 }, "u": { "b": 1 }, "multi": false }] },
        ),
        (
            "db.a.deleteOne({ _id: 1 }, { collation: { locale: 'simple' } })",
            doc! { "delete": "a", "deletes": [{ "q": { "_id": 1 }, "limit": 1, "collation": locale }] },
        ),
        (
            "db.a.deleteMany({ b: 1 })",
            doc! { "delete": "a", "deletes": [{ "q": { "b": 1 }, "limit": 0 }] },
        ),
        (
            "db.a.findOneAndUpdate({ b: 1 }, { $inc: { c: 1 } }, { returnDocument: 'after', \
             projection: { c: 1 }, sort: { d: 1 } })",
            doc! {
                "findAndModify": "a", "query": { "b": 1 }, "fields": { "c": 1 },
                "update": { "$inc": { "c": 1 } }, "new": true, "sort": { "d": 1 },
            },
        ),
        (
            "db.a.findOneAndDelete({ b: 1 })",
            doc! { "findAndModify": "a", "query": { "b": 1 }, "remove": true },
        ),
        (
            "db.a.insertMany([{ _id: 1 }, { b: 1, _id: 2 }], { ordered: false })",
            doc! { "insert": "a", "documents": [{ "_id": 1 }, { "b": 1, "_id": 2 }], "ordered": false },
        ),
    ] {
        assert_eq!(command(text), expected, "{text}");
        assert_eq!(translate(text).access(), Access::Write, "{text}");
    }
    let insert = command("db.a.insertOne({ b: 1 })");
    let document = insert.get_array("documents").unwrap()[0]
        .as_document()
        .unwrap();
    assert_eq!(document.keys().collect::<Vec<_>>(), ["_id", "b"]);
}

#[test]
fn a_list_of_operations_becomes_few_commands() {
    let text = "db.a.bulkWrite([
        { insertOne: { document: { _id: 1 } } }, { insertOne: { document: { _id: 2 } } },
        { updateOne: { filter: { _id: 1 }, update: { $set: { b: 1 } }, upsert: true } },
        { replaceOne: { filter: { _id: 2 }, replacement: { c: 1 } } },
        { deleteMany: { filter: {} } },
        { insertOne: { document: { _id: 3 } } },
    ], { ordered: false, let: { x: 1 } })";
    let request = translate(text);
    let set = doc! { "$set": { "b": 1 } };
    let expected = [
        doc! { "insert": "a", "documents": [{ "_id": 1 }, { "_id": 2 }], "ordered": false },
        doc! {
            "update": "a",
            "updates": [
                { "q": { "_id": 1 }, "u": set, "multi": false, "upsert": true },
                { "q": { "_id": 2 }, "u": { "c": 1 }, "multi": false },
            ],
            "ordered": false, "let": { "x": 1 },
        },
        doc! {
            "delete": "a", "deletes": [{ "q": {}, "limit": 0 }], "ordered": false,
            "let": { "x": 1 },
        },
        doc! { "insert": "a", "documents": [{ "_id": 3 }], "ordered": false },
    ];
    assert_eq!(request.commands, expected);
    assert_eq!(request.answer, Answer::Changes { is_ordered: false });
    assert!(
        request
            .danger()
            .unwrap()
            .contains("all documents of shop.a")
    );
}

#[test]
fn an_operation_changes_a_collection() {
    for (text, expected) in [
        (
            "db.a.createIndex({ b: 1, 'c.d': -1 }, { unique: true, commitQuorum: 1 })",
            doc! {
                "createIndexes": "a",
                "indexes": [{ "key": { "b": 1, "c.d": -1 }, "name": "b_1_c.d_-1", "unique": true }],
                "commitQuorum": 1,
            },
        ),
        (
            "db.a.createIndex({ b: 'text' }, { name: 'x' })",
            doc! { "createIndexes": "a", "indexes": [{ "key": { "b": "text" }, "name": "x" }] },
        ),
        (
            "db.a.createIndexes([{ b: 1 }, { c: 1.0 }])",
            doc! { "createIndexes": "a", "indexes": [
                { "key": { "b": 1 }, "name": "b_1" }, { "key": { "c": 1.0 }, "name": "c_1" },
            ] },
        ),
        (
            "db.a.dropIndex('b_1')",
            doc! { "dropIndexes": "a", "index": "b_1" },
        ),
        ("db.a.drop()", doc! { "drop": "a" }),
        (
            "db.a.renameCollection('b', true)",
            doc! { "renameCollection": "shop.a", "to": "shop.b", "dropTarget": true },
        ),
        (
            "db.createCollection('a', { capped: true, size: 100 })",
            doc! { "create": "a", "capped": true, "size": 100 },
        ),
        ("db.dropDatabase()", doc! { "dropDatabase": 1 }),
        ("db.killOp(5)", doc! { "killOp": 1, "op": 5 }),
    ] {
        assert_eq!(command(text), expected, "{text}");
        assert_eq!(translate(text).access(), Access::Write, "{text}");
    }
    let rename = translate("db.a.renameCollection('b')");
    assert_eq!(rename.database.as_deref(), Some("admin"));
    assert_eq!(
        request("db.a.renameCollection('b')", None)
            .unwrap()
            .database,
        None
    );
}

#[test]
fn a_wrong_command_has_an_explanation() {
    for (text, expected) in [
        (
            "db.a.deleteMany()",
            "deleteMany needs a condition. Write {} for all documents",
        ),
        (
            "db.a.updateOne({}, { b: 1 })",
            "needs an operator such as $set",
        ),
        ("db.a.updateMany({}, {})", "needs an operator such as $set"),
        (
            "db.a.replaceOne({}, { $set: { b: 1 } })",
            "without operators",
        ),
        ("db.a.findOneAndReplace({}, [])", "without operators"),
        ("db.a.find(1)", "Value 1 of find is not a document"),
        ("db.a.find({}, {}, {}, {})", "find accepts at most 3 values"),
        (
            "db.a.find({}, {}, { wrong: 1 })",
            "find has no option wrong in Yorozu",
        ),
        (
            "db.a.updateOne({}, { $set: {} }, { multi: true })",
            "no option multi",
        ),
        (
            "db.a.find().limit(-1)",
            "limit needs one whole number from 0",
        ),
        (
            "db.a.find().forEach(1)",
            "Yorozu has no operation forEach after find",
        ),
        (
            "db.a.aggregate({ $match: {} })",
            "aggregate needs a list of stages",
        ),
        (
            "db.a.aggregate([]).sort({ a: 1 })",
            "no operation sort after aggregate",
        ),
        (
            "db.a.drop().limit(1)",
            "limit is possible only after find or aggregate",
        ),
        (
            "db.a.mapReduce()",
            "Yorozu has no operation mapReduce for a collection",
        ),
        (
            "db.createUser({ user: 'a' })",
            "Yorozu has no operation createUser for a database",
        ),
        ("db.a.find({ _id: ObjectId('x') })", "ObjectId"),
        ("db.a.find({ b: 1, b: 2 })", "The field b occurs twice"),
        ("db.runCommand({})", "runCommand needs a command"),
        (
            "db.a.bulkWrite([{ drop: {} }])",
            "Each operation of bulkWrite looks like",
        ),
        ("db.a.bulkWrite([])", "The list contains no operations"),
        (
            "db.a.insertMany([1])",
            "insertMany needs a list of documents",
        ),
        (
            "db.serverStatus({ serverStatus: 2 })",
            "no option serverStatus",
        ),
    ] {
        let message = problem(text);
        assert!(message.contains(expected), "{text}: {message}");
    }
}

#[test]
fn a_plan_has_the_rules_of_each_command() {
    let text = "db.a.find();\ndb.a.aggregate([{ $facet: { x: [{ $out: 'b' }] } }]);\n\
                db.a.deleteMany({});\ndb.runCommand({ shutdown: 1 }); db.a.find({ b: c })";
    let commands = plan(text, 0..text.len());
    let rules: Vec<_> = commands
        .iter()
        .map(|command| (command.access, command.danger.is_some()))
        .collect();
    let (read, write) = (Access::Read, Access::Write);
    let expected = [
        (read, false),
        (write, false),
        (write, true),
        (write, true),
        (write, false),
    ];
    assert_eq!(rules, expected);
    for Command {
        range, text: part, ..
    } in commands
    {
        assert_eq!(&text[range], part);
    }
    let position = text.find("deleteMany").unwrap();
    let commands = plan(text, position..position);
    assert_eq!(commands.len(), 1);
    assert_eq!(commands[0].text, "db.a.deleteMany({})");
    // A selection can contain a part of a command.
    let commands = plan("db.a.find().limit(5)", 0..11);
    assert_eq!(
        (commands[0].text.as_str(), commands[0].range.clone()),
        ("db.a.find()", 0..11)
    );
    assert!(plan("", 0..0).is_empty());
    assert!(plan("x", 5..9).is_empty());
}
