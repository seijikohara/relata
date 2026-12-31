//! The operations of a database.

use mongodb::bson::{Bson, Document, doc};

use super::{
    collection::refuse,
    parse::Call,
    request::{Answer, Request, list_collections},
};
use crate::SyntaxProblem;

/// The commands with a cursor in the answer.
const HAS_CURSOR: [&str; 4] = ["aggregate", "find", "listCollections", "listIndexes"];

/// Translates an operation of a database.
pub(super) fn request(
    database: Option<String>,
    call: &Call,
    chain: &[Call],
) -> Result<Request, SyntaxProblem> {
    refuse(chain)?;
    let new =
        |command: Document, answer: Answer| Ok(Request::new(database.clone(), command, answer));
    match call.name.as_str() {
        "runCommand" => {
            let command = command(call)?;
            let answer = answer(&command);
            new(command, answer)
        }
        "adminCommand" => {
            let command = command(call)?;
            let answer = answer(&command);
            Ok(Request::admin(command, answer))
        }
        "createCollection" => {
            call.at_most(2)?;
            let Some(Bson::String(name)) = call.value(0)? else {
                return Err(call.problem("createCollection needs a name in quotation marks"));
            };
            let options = call.document(1)?;
            if options.contains_key("create") {
                return Err(call.problem("createCollection has no option create"));
            }
            let mut command = doc! { "create": &name };
            command.extend(options);
            new(
                command,
                Answer::Message(format!("Created the collection {name}.")),
            )
        }
        "dropDatabase" => {
            call.at_most(0)?;
            let text = match &database {
                Some(database) => format!("Removed the database {database}."),
                None => "Removed the database.".to_owned(),
            };
            new(doc! { "dropDatabase": 1 }, Answer::Message(text))
        }
        "getCollectionNames" => {
            call.at_most(0)?;
            new(list_collections(), Answer::Columns(&["name"]))
        }
        "getCollectionInfos" => {
            call.at_most(2)?;
            let mut command = doc! { "listCollections": 1, "filter": call.document(0)? };
            command.extend(call.options(1, &["authorizedCollections", "nameOnly"])?);
            new(command, Answer::Documents)
        }
        "stats" => {
            call.at_most(1)?;
            let mut command = doc! { "dbStats": 1 };
            match call.value(0)? {
                None => {}
                Some(Bson::Document(_)) => {
                    command.extend(call.options(0, &["freeStorage", "scale"])?);
                }
                Some(scale) => {
                    command.insert("scale", scale);
                }
            }
            new(command, Answer::Everything)
        }
        "serverStatus" => {
            call.at_most(1)?;
            let mut command = doc! { "serverStatus": 1 };
            extend(&mut command, call)?;
            Ok(Request::admin(command, Answer::Everything))
        }
        "version" => {
            call.at_most(0)?;
            Ok(Request::admin(
                doc! { "buildInfo": 1 },
                Answer::Field("version"),
            ))
        }
        "currentOp" => {
            call.at_most(1)?;
            let mut command = doc! { "currentOp": 1 };
            match call.value(0)? {
                Some(Bson::Boolean(has_all)) => {
                    command.insert("$all", has_all);
                }
                _ => extend(&mut command, call)?,
            }
            Ok(Request::admin(command, Answer::Operations))
        }
        "killOp" => {
            call.at_most(1)?;
            let Some(operation) = call.value(0)? else {
                return Err(call.problem("killOp needs the field opid of an operation"));
            };
            let text = "The server ends the operation at its next safe point.".to_owned();
            let command = doc! { "killOp": 1, "op": operation };
            Ok(Request::admin(command, Answer::Message(text)))
        }
        name => {
            let text = format!("Yorozu has no operation {name} for a database");
            Err(call.problem(text))
        }
    }
}

/// Adds the fields of the only argument to a command. The name of the command stays the
/// first field.
fn extend(command: &mut Document, call: &Call) -> Result<(), SyntaxProblem> {
    let fields = call.document(0)?;
    match fields.keys().find(|name| command.contains_key(name)) {
        Some(name) => Err(call.problem(format!("{} has no option {name}", call.name))),
        None => {
            command.extend(fields);
            Ok(())
        }
    }
}

/// Reads the command of `runCommand`. A text is the name of a command without options.
fn command(call: &Call) -> Result<Document, SyntaxProblem> {
    call.at_most(1)?;
    match call.value(0)? {
        Some(Bson::String(name)) => Ok(doc! { name: 1 }),
        Some(Bson::Document(command)) if !command.is_empty() => Ok(command),
        _ => Err(call.problem(format!(
            "{} needs a command, such as {{ ping: 1 }}",
            call.name
        ))),
    }
}

/// Selects the form of the answer for a command of the user.
fn answer(command: &Document) -> Answer {
    let name = command
        .keys()
        .next()
        .map(String::as_str)
        .unwrap_or_default();
    // The explanation of an aggregation is one document.
    let is_explanation = command.get_bool("explain").unwrap_or_default();
    match HAS_CURSOR.contains(&name) && !is_explanation {
        true => Answer::Documents,
        false => Answer::Everything,
    }
}
