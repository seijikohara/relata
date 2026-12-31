//! The operations that change the documents of a collection.

use mongodb::bson::{Bson, Document, doc, oid::ObjectId};

use super::{
    super::changes::ID,
    parse::Call,
    request::{Answer, Request},
};
use crate::SyntaxProblem;

const FILTER: &str = "a condition. Write {} for all documents";
const DOCUMENT: &str = "a document";
const MANY: &str = "a list of documents";
const NO_OPERATOR: &str = "The change needs an operator such as $set. Use replaceOne for a complete \
     document";
const NO_REPLACEMENT: &str = "A replacement is a complete document without operators such as $set";

/// The options of one change in a command.
const UPDATE_OPTIONS: [&str; 5] = ["arrayFilters", "collation", "hint", "sort", "upsert"];
const DELETE_OPTIONS: [&str; 2] = ["collation", "hint"];
/// The options of the complete command.
const WRITE_OPTIONS: [&str; 4] = ["bypassDocumentValidation", "comment", "let", "writeConcern"];
const INSERT_OPTIONS: [&str; 4] = [
    "bypassDocumentValidation",
    "comment",
    "ordered",
    "writeConcern",
];
const BULK_OPTIONS: [&str; 5] = [
    "bypassDocumentValidation",
    "comment",
    "let",
    "ordered",
    "writeConcern",
];
/// The options of `findOneAndUpdate` and of similar operations that keep their names.
const FIND_AND_CHANGE_OPTIONS: [&str; 10] = [
    "arrayFilters",
    "bypassDocumentValidation",
    "collation",
    "comment",
    "hint",
    "let",
    "maxTimeMS",
    "sort",
    "upsert",
    "writeConcern",
];
/// The names of the option for the new content, in the order of their age.
const RETURNED: [&str; 3] = ["returnDocument", "returnNewDocument", "returnOriginal"];

/// What a change does with the documents that fit.
#[derive(Clone, Copy, PartialEq)]
enum Change {
    Update,
    Replace,
    Delete,
}

/// Translates an operation that changes documents.
pub(super) fn request(
    database: Option<String>,
    name: &str,
    call: &Call,
) -> Result<Request, SyntaxProblem> {
    if let Some(change) = found(&call.name) {
        let command = find_and_change(name, call, change)?;
        return Ok(Request::new(database, command, Answer::Found));
    }
    let (mut command, options) = match call.name.as_str() {
        "insertOne" => {
            call.at_most(2)?;
            let document = with_id(call.needed(0, DOCUMENT)?);
            let command = doc! { "insert": name, "documents": [document] };
            (command, call.options(1, &INSERT_OPTIONS)?)
        }
        "insertMany" => {
            call.at_most(2)?;
            let documents = call
                .list(0, MANY)?
                .into_iter()
                .map(|document| match document {
                    Bson::Document(document) => Ok(with_id(document)),
                    _ => Err(call.problem(format!("insertMany needs {MANY}"))),
                });
            let documents = documents.collect::<Result<Vec<_>, _>>()?;
            if documents.is_empty() {
                return Err(call.problem("The list contains no documents"));
            }
            let command = doc! { "insert": name, "documents": documents };
            (command, call.options(1, &INSERT_OPTIONS)?)
        }
        "bulkWrite" => return bulk(database, name, call),
        operation => {
            let Some((change, has_all)) = changed(operation) else {
                let text = format!("Yorozu has no operation {operation} for a collection");
                return Err(call.problem(text));
            };
            let is_delete = change == Change::Delete;
            call.at_most(if is_delete { 2 } else { 3 })?;
            let mut options = call.document(if is_delete { 1 } else { 2 })?;
            let own = take(&mut options, own_options(change));
            let new = call.value(1)?.filter(|_| !is_delete);
            let filter = call.needed(0, FILTER)?;
            let statement = statement(call, change, has_all, filter, new, own)?;
            check(call, &options, &WRITE_OPTIONS)?;
            (command(name, change, vec![statement]), options)
        }
    };
    command.extend(options);
    let answer = Answer::Changes { is_ordered: true };
    Ok(Request::new(database, command, answer))
}

/// Returns the change of an operation, and whether it applies to all documents that fit.
fn changed(operation: &str) -> Option<(Change, bool)> {
    Some(match operation {
        "updateOne" => (Change::Update, false),
        "updateMany" => (Change::Update, true),
        "replaceOne" => (Change::Replace, false),
        "deleteOne" => (Change::Delete, false),
        "deleteMany" => (Change::Delete, true),
        _ => return None,
    })
}

/// Returns the change of an operation that also returns the document.
fn found(operation: &str) -> Option<Change> {
    Some(match operation {
        "findOneAndUpdate" => Change::Update,
        "findOneAndReplace" => Change::Replace,
        "findOneAndDelete" => Change::Delete,
        _ => return None,
    })
}

fn own_options(change: Change) -> &'static [&'static str] {
    match change {
        Change::Delete => &DELETE_OPTIONS,
        Change::Update | Change::Replace => &UPDATE_OPTIONS,
    }
}

/// Creates a part of the command `update` or `delete`.
fn statement(
    call: &Call,
    change: Change,
    has_all: bool,
    filter: Document,
    new: Option<Bson>,
    options: Document,
) -> Result<Document, SyntaxProblem> {
    let mut statement = doc! { "q": filter };
    if change == Change::Delete {
        statement.insert("limit", i32::from(!has_all));
    } else {
        statement.insert("u", checked(call, change, new)?);
        statement.insert("multi", has_all);
    }
    statement.extend(options);
    Ok(statement)
}

fn command(name: &str, change: Change, statements: Vec<Document>) -> Document {
    match change {
        Change::Delete => doc! { "delete": name, "deletes": statements },
        Change::Update | Change::Replace => doc! { "update": name, "updates": statements },
    }
}

/// Checks the new content. The server reads a document without operators as a complete
/// replacement, and the other fields would be lost.
fn checked(call: &Call, change: Change, new: Option<Bson>) -> Result<Bson, SyntaxProblem> {
    let is_operator = |name: &String| name.starts_with('$');
    let is_valid = match (&new, change) {
        (Some(Bson::Document(new)), Change::Replace) => !new.keys().any(is_operator),
        (Some(Bson::Document(new)), _) => !new.is_empty() && new.keys().all(is_operator),
        (Some(Bson::Array(_)), Change::Update) => true,
        _ => false,
    };
    match new.filter(|_| is_valid) {
        Some(new) => Ok(new),
        None if change == Change::Replace => Err(call.problem(NO_REPLACEMENT)),
        None => Err(call.problem(NO_OPERATOR)),
    }
}

/// Adds an identifier, so the message can contain it.
fn with_id(mut document: Document) -> Document {
    if document.contains_key(ID) {
        return document;
    }
    let mut new = doc! { ID: ObjectId::new() };
    new.extend(std::mem::take(&mut document));
    new
}

/// Removes certain options, and returns them.
fn take(options: &mut Document, names: &[&str]) -> Document {
    let taken = names
        .iter()
        .filter_map(|name| Some(((*name).to_owned(), options.remove(name)?)));
    taken.collect()
}

fn check(call: &Call, options: &Document, known: &[&str]) -> Result<(), SyntaxProblem> {
    match options.keys().find(|name| !known.contains(&name.as_str())) {
        Some(name) => {
            let text = format!("{} has no option {name} in Yorozu", call.name);
            Err(call.problem(text))
        }
        None => Ok(()),
    }
}

fn find_and_change(name: &str, call: &Call, change: Change) -> Result<Document, SyntaxProblem> {
    let is_delete = change == Change::Delete;
    call.at_most(if is_delete { 2 } else { 3 })?;
    let mut command = doc! { "findAndModify": name, "query": call.needed(0, FILTER)? };
    let mut options = call.document(if is_delete { 1 } else { 2 })?;
    if let Some(projection) = options.remove("projection") {
        command.insert("fields", projection);
    }
    if is_delete {
        command.insert("remove", true);
    } else {
        command.insert("update", checked(call, change, call.value(1)?)?);
        let mut returned = take(&mut options, &RETURNED).into_iter();
        if let Some((name, value)) = returned.next() {
            let is_new = match (name.as_str(), &value) {
                ("returnDocument", Bson::String(which)) => which.eq_ignore_ascii_case("after"),
                ("returnNewDocument", Bson::Boolean(is_new)) => *is_new,
                ("returnOriginal", Bson::Boolean(is_old)) => !is_old,
                _ => return Err(call.problem(format!("The option {name} has a wrong value"))),
            };
            command.insert("new", is_new);
        }
    }
    check(call, &options, &FIND_AND_CHANGE_OPTIONS)?;
    command.extend(options);
    Ok(command)
}

/// Creates one command for each group of similar operations.
fn bulk(database: Option<String>, name: &str, call: &Call) -> Result<Request, SyntaxProblem> {
    call.at_most(2)?;
    let options = call.options(1, &BULK_OPTIONS)?;
    let is_ordered = options.get_bool("ordered").unwrap_or(true);
    let mut groups: Vec<(&str, Vec<Document>)> = Vec::new();
    for operation in call.list(0, "a list of operations")? {
        let (list, statement) = bulk_operation(call, &operation)?;
        match groups.last_mut().filter(|(last, _)| *last == list) {
            Some((_, statements)) => statements.push(statement),
            None => groups.push((list, vec![statement])),
        }
    }
    if groups.is_empty() {
        return Err(call.problem("The list contains no operations"));
    }
    let commands = groups.into_iter().map(|(list, statements)| {
        let mut command = match list {
            "documents" => doc! { "insert": name, "documents": statements },
            "deletes" => command(name, Change::Delete, statements),
            _ => command(name, Change::Update, statements),
        };
        command.extend(options.clone());
        // The server rejects an option that has no meaning for a command.
        match list {
            "documents" => command.remove("let"),
            "deletes" => command.remove("bypassDocumentValidation"),
            _ => None,
        };
        command
    });
    Ok(Request {
        database,
        commands: commands.collect(),
        answer: Answer::Changes { is_ordered },
    })
}

/// Reads an operation of `bulkWrite`, such as `{ deleteOne: { filter: {} } }`. Returns the
/// name of the list in the command, and the part of the list.
fn bulk_operation(
    call: &Call,
    operation: &Bson,
) -> Result<(&'static str, Document), SyntaxProblem> {
    let wrong = || {
        call.problem("Each operation of bulkWrite looks like { deleteOne: { filter: { ... } } }")
    };
    let operation = operation
        .as_document()
        .filter(|operation| operation.len() == 1);
    let (name, fields) = operation
        .and_then(|fields| fields.iter().next())
        .ok_or_else(wrong)?;
    let mut fields = fields.as_document().ok_or_else(wrong)?.clone();
    if name == "insertOne" {
        let document = match fields.remove("document") {
            Some(Bson::Document(document)) if fields.is_empty() => document,
            _ => return Err(wrong()),
        };
        return Ok(("documents", with_id(document)));
    }
    let (change, has_all) = changed(name).ok_or_else(wrong)?;
    let Some(Bson::Document(filter)) = fields.remove("filter") else {
        return Err(call.problem(format!("The operation {name} needs a filter")));
    };
    let new = match change {
        Change::Update => fields.remove("update"),
        Change::Replace => fields.remove("replacement"),
        Change::Delete => None,
    };
    check(call, &fields, own_options(change))?;
    let list = match change {
        Change::Delete => "deletes",
        Change::Update | Change::Replace => "updates",
    };
    Ok((list, statement(call, change, has_all, filter, new, fields)?))
}
