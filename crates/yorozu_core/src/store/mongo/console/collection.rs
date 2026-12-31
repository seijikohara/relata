//! The operations of a collection.

use mongodb::bson::{Bson, Document, doc};

use super::{
    super::{access, link::ADMIN},
    parse::Call,
    request::{Answer, Request, explain},
    write,
};
use crate::SyntaxProblem;

/// The options of `find` that keep their names in the command.
const FIND_OPTIONS: [&str; 13] = [
    "allowDiskUse",
    "collation",
    "comment",
    "hint",
    "let",
    "limit",
    "max",
    "maxTimeMS",
    "min",
    "returnKey",
    "showRecordId",
    "skip",
    "sort",
];
const AGGREGATE_OPTIONS: [&str; 9] = [
    "allowDiskUse",
    "bypassDocumentValidation",
    "collation",
    "comment",
    "hint",
    "let",
    "maxTimeMS",
    "readConcern",
    "writeConcern",
];
const COUNT_OPTIONS: [&str; 6] = ["collation", "comment", "hint", "limit", "maxTimeMS", "skip"];
const DISTINCT_OPTIONS: [&str; 4] = ["collation", "comment", "hint", "maxTimeMS"];
const INDEX_COMMAND_OPTIONS: [&str; 2] = ["commitQuorum", "comment"];
/// The options of a cursor that `count` also has.
const COUNTED: [&str; 4] = ["collation", "comment", "hint", "maxTimeMS"];

/// Translates an operation of a collection.
pub(super) fn request(
    database: Option<String>,
    name: &str,
    call: &Call,
    chain: &[Call],
) -> Result<Request, SyntaxProblem> {
    let (command, answer) = match call.name.as_str() {
        "find" => {
            call.at_most(3)?;
            return cursor(database, find(name, call)?, Answer::Documents, call, chain);
        }
        "aggregate" => {
            call.at_most(2)?;
            let mut command = doc! { "aggregate": name };
            command.insert("pipeline", call.list(0, "a list of stages")?);
            command.insert("cursor", Document::new());
            command.extend(call.options(1, &AGGREGATE_OPTIONS)?);
            return cursor(database, command, Answer::Documents, call, chain);
        }
        "findOne" => {
            call.at_most(3)?;
            let mut command = find(name, call)?;
            command.insert("limit", 1);
            command.insert("singleBatch", true);
            (command, Answer::First)
        }
        "countDocuments" => (count(name, call)?, Answer::Count),
        "estimatedDocumentCount" => {
            call.at_most(1)?;
            let mut command = doc! { "count": name };
            command.extend(call.options(0, &["comment", "maxTimeMS"])?);
            (command, Answer::Count)
        }
        "distinct" => distinct(name, call)?,
        "createIndex" => {
            call.at_most(3)?;
            let keys = call.needed(0, "the fields of the index")?;
            create_indexes(name, call, vec![keys.into()])?
        }
        "createIndexes" => {
            call.at_most(3)?;
            create_indexes(name, call, call.list(0, "a list of indexes")?)?
        }
        "dropIndex" => {
            call.at_most(1)?;
            let index = match call.value(0)? {
                Some(index @ (Bson::String(_) | Bson::Document(_))) => index,
                _ => return Err(call.problem("dropIndex needs the name or the fields of an index")),
            };
            let command = doc! { "dropIndexes": name, "index": index };
            (command, message(format!("Removed an index of {name}.")))
        }
        "getIndexes" => {
            call.at_most(0)?;
            (doc! { "listIndexes": name }, Answer::Documents)
        }
        "drop" => {
            call.at_most(0)?;
            (
                doc! { "drop": name },
                message(format!("Removed the collection {name}.")),
            )
        }
        "renameCollection" => {
            refuse(chain)?;
            return rename(database, name, call);
        }
        "stats" => {
            call.at_most(1)?;
            let mut command = doc! { "collStats": name };
            command.extend(call.options(0, &["scale"])?);
            (command, Answer::Everything)
        }
        _ => {
            refuse(chain)?;
            return write::request(database, name, call);
        }
    };
    refuse(chain)?;
    Ok(Request::new(database, command, answer))
}

fn message(text: String) -> Answer {
    Answer::Message(text)
}

/// Refuses calls after an operation that returns no list.
pub(super) fn refuse(chain: &[Call]) -> Result<(), SyntaxProblem> {
    let is_layout = |call: &&Call| matches!(call.name.as_str(), "pretty" | "toArray");
    match chain.iter().find(|call| !is_layout(call)) {
        Some(call) => {
            let text = format!("{} is possible only after find or aggregate", call.name);
            Err(call.problem(text))
        }
        None => Ok(()),
    }
}

fn find(name: &str, call: &Call) -> Result<Document, SyntaxProblem> {
    let mut command = doc! { "find": name, "filter": call.document(0)? };
    let projection = call.document(1)?;
    if !projection.is_empty() {
        command.insert("projection", projection);
    }
    let mut known = FIND_OPTIONS.to_vec();
    known.push("projection");
    command.extend(call.options(2, &known)?);
    Ok(command)
}

/// Adds the calls after `find` or `aggregate` to the command.
fn cursor(
    database: Option<String>,
    mut command: Document,
    mut answer: Answer,
    operation: &Call,
    chain: &[Call],
) -> Result<Request, SyntaxProblem> {
    let is_find = operation.name == "find";
    let mut verbosity = None;
    for call in chain {
        call.at_most(1)?;
        match call.name.as_str() {
            "pretty" | "toArray" => call.at_most(0)?,
            "explain" => {
                verbosity = Some(match call.value(0)? {
                    None | Some(Bson::Boolean(false)) => access::PLAN_ONLY.to_owned(),
                    Some(Bson::String(verbosity)) => verbosity,
                    Some(_) => {
                        return Err(
                            call.problem("explain needs a text, such as \"executionStats\"")
                        );
                    }
                });
            }
            "maxTimeMS" => {
                command.insert("maxTimeMS", call.only_number()?);
            }
            name @ ("limit" | "skip") if is_find => {
                command.insert(name, call.only_number()?);
            }
            name @ ("sort" | "projection" | "collation") if is_find => {
                command.insert(name, call.needed(0, "a document")?);
            }
            "hint" if is_find => match call.value(0)? {
                Some(hint @ (Bson::String(_) | Bson::Document(_))) => {
                    command.insert("hint", hint);
                }
                _ => return Err(call.problem("hint needs the name or the fields of an index")),
            },
            // The shell ignores the limit here, too.
            "count" if is_find => {
                call.at_most(0)?;
                answer = Answer::Count;
            }
            name => {
                let text = format!("Yorozu has no operation {name} after {}", operation.name);
                return Err(call.problem(text));
            }
        }
    }
    if answer == Answer::Count {
        let mut count = doc! { "count": command.get("find"), "query": command.get("filter") };
        let kept = command
            .into_iter()
            .filter(|(name, _)| COUNTED.contains(&name.as_str()));
        count.extend(kept);
        command = count;
    }
    if let Some(verbosity) = verbosity {
        command = explain(command, &verbosity);
        answer = Answer::Everything;
    }
    Ok(Request::new(database, command, answer))
}

fn count(name: &str, call: &Call) -> Result<Document, SyntaxProblem> {
    call.at_most(2)?;
    let mut options = call.options(1, &COUNT_OPTIONS)?;
    let mut stages = vec![doc! { "$match": call.document(0)? }];
    for (option, stage) in [("skip", "$skip"), ("limit", "$limit")] {
        if let Some(number) = options.remove(option) {
            stages.push(doc! { stage: number });
        }
    }
    stages.push(doc! { "$group": { "_id": 1, "n": { "$sum": 1 } } });
    let mut command = doc! { "aggregate": name, "pipeline": stages, "cursor": {} };
    command.extend(options);
    Ok(command)
}

fn distinct(name: &str, call: &Call) -> Result<(Document, Answer), SyntaxProblem> {
    call.at_most(3)?;
    let Some(Bson::String(field)) = call.value(0)? else {
        return Err(call.problem("distinct needs the name of a field in quotation marks"));
    };
    let mut command = doc! { "distinct": name, "key": &field, "query": call.document(1)? };
    command.extend(call.options(2, &DISTINCT_OPTIONS)?);
    Ok((command, Answer::Values(field)))
}

fn create_indexes(
    name: &str,
    call: &Call,
    keys: Vec<Bson>,
) -> Result<(Document, Answer), SyntaxProblem> {
    // The server checks the options, because they depend on its version.
    let mut options = call.document(1)?;
    let command_options = INDEX_COMMAND_OPTIONS
        .iter()
        .filter_map(|option| Some((option.to_string(), options.remove(option)?)))
        .collect::<Document>();
    let quorum = call.value(2)?;
    let mut names = Vec::new();
    let mut indexes = Vec::new();
    for keys in keys {
        let Bson::Document(keys) = keys else {
            return Err(call.problem("Each index needs a document with its fields"));
        };
        let index_name = match options.get_str("name") {
            Ok(name) => name.to_owned(),
            Err(_) => index_name(&keys)
                .ok_or_else(|| call.problem("The order of a field is 1, -1, or a text"))?,
        };
        let mut index = doc! { "key": keys, "name": &index_name };
        index.extend(options.clone());
        names.push(index_name);
        indexes.push(index);
    }
    let mut command = doc! { "createIndexes": name, "indexes": indexes };
    command.extend(command_options);
    if let Some(quorum) = quorum {
        command.insert("commitQuorum", quorum);
    }
    Ok((command, Answer::Indexes(names)))
}

/// Returns the name that the shell gives to an index, such as `status_1_total_-1`.
fn index_name(keys: &Document) -> Option<String> {
    let parts = keys.iter().map(|(name, order)| {
        let order = match order {
            Bson::Int32(order) => order.to_string(),
            Bson::Int64(order) => order.to_string(),
            Bson::Double(order) => order.to_string(),
            Bson::String(order) => order.clone(),
            _ => return None,
        };
        Some(format!("{name}_{order}"))
    });
    parts
        .collect::<Option<Vec<_>>>()
        .map(|parts| parts.join("_"))
}

fn rename(database: Option<String>, name: &str, call: &Call) -> Result<Request, SyntaxProblem> {
    call.at_most(2)?;
    let Some(Bson::String(new)) = call.value(0)? else {
        return Err(call.problem("renameCollection needs the new name in quotation marks"));
    };
    let replaces = match call.value(1)? {
        None => false,
        Some(Bson::Boolean(replaces)) => replaces,
        Some(_) => return Err(call.problem("The second value is true or false")),
    };
    // The command needs the names with the database, but the server runs it only in
    // another database.
    let full = |name: &str| match &database {
        Some(database) => format!("{database}.{name}"),
        None => name.to_owned(),
    };
    let command = doc! {
        "renameCollection": full(name),
        "to": full(&new),
        "dropTarget": replaces,
    };
    let answer = message(format!("Renamed the collection {name} to {new}."));
    let runs_in = database.map(|_| ADMIN.to_owned());
    Ok(Request::new(runs_in, command, answer))
}
