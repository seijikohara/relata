//! Translates the commands of the MongoDB shell into the commands of the server.

use mongodb::bson::{Bson, Document, doc};

use super::{
    super::{access, link::ADMIN, values},
    collection, database,
    parse::{self, Call, Input, Name},
};
use crate::{Access, SyntaxProblem};

/// The commands of the server for one command of the user.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Request {
    /// The database, or `None` if the user must select one first.
    pub database: Option<String>,
    /// More than one command only for `bulkWrite`.
    pub commands: Vec<Document>,
    pub answer: Answer,
}

/// How to show the answer of the server.
#[derive(Clone, Debug, PartialEq)]
pub(super) enum Answer {
    /// The documents of a cursor.
    Documents,
    /// The only document of a cursor.
    First,
    /// The document that the command found and changed.
    Found,
    /// The field `n` of the answer, or of the only document of a cursor.
    Count,
    /// The list `values` of the answer, as a column with a name.
    Values(String),
    /// The complete answer.
    Everything,
    /// A field of the answer.
    Field(&'static str),
    /// The operations that run now.
    Operations,
    /// The list of the databases.
    Databases,
    /// Certain fields of the documents of a cursor, as columns.
    Columns(&'static [&'static str]),
    /// The number of changed documents.
    Changes {
        /// Whether a failure prevents the next commands.
        is_ordered: bool,
    },
    /// The names of new indexes.
    Indexes(Vec<String>),
    /// A message after the success.
    Message(String),
}

impl Request {
    pub fn new(database: Option<String>, command: Document, answer: Answer) -> Self {
        Self {
            database,
            commands: vec![command],
            answer,
        }
    }

    /// Creates a request for the database with the settings of the server.
    pub fn admin(command: Document, answer: Answer) -> Self {
        Self::new(Some(ADMIN.to_owned()), command, answer)
    }

    pub fn access(&self) -> Access {
        match self.commands.iter().all(access::reads_only) {
            true => Access::Read,
            false => Access::Write,
        }
    }

    /// Describes what the commands can destroy.
    pub fn danger(&self) -> Option<String> {
        let database = self.database.as_deref();
        let mut commands = self.commands.iter();
        commands.find_map(|command| access::danger(command, database))
    }

    /// Returns the request that explains the command without its execution, or `None` if
    /// the server cannot explain it.
    pub fn explained(&self) -> Option<Self> {
        let [command] = self.commands.as_slice() else {
            return None;
        };
        let name = command.keys().next()?;
        let mut command = match name.as_str() {
            "explain" => command.get_document("explain").ok()?.clone(),
            "aggregate" | "count" | "delete" | "distinct" | "find" | "findAndModify" | "update" => {
                command.clone()
            }
            _ => return None,
        };
        // An explanation stores nothing, so the server rejects the option.
        command.remove("writeConcern");
        let command = explain(command, access::PLAN_ONLY);
        Some(Self::new(
            self.database.clone(),
            command,
            Answer::Everything,
        ))
    }
}

pub(super) fn explain(command: Document, verbosity: &str) -> Document {
    doc! { "explain": command, "verbosity": verbosity }
}

/// Translates a command. `selected` is the database for a command without a database.
pub(super) fn request(text: &str, selected: Option<&str>) -> Result<Request, SyntaxProblem> {
    match parse::parse(text)? {
        Input::Show(list) => show(&list, selected),
        Input::Operation(operation) => {
            let selected = operation.database.or(selected.map(str::to_owned));
            match &operation.collection {
                Some(name) => {
                    collection::request(selected, name, &operation.call, &operation.chain)
                }
                None => database::request(selected, &operation.call, &operation.chain),
            }
        }
    }
}

fn show(list: &Name, selected: Option<&str>) -> Result<Request, SyntaxProblem> {
    match list.text.as_str() {
        "dbs" | "databases" => {
            let command = doc! { "listDatabases": 1 };
            Ok(Request::admin(command, Answer::Databases))
        }
        "collections" | "tables" => Ok(Request::new(
            selected.map(str::to_owned),
            list_collections(),
            Answer::Columns(&["name", "type"]),
        )),
        _ => Err(SyntaxProblem {
            message: "Yorozu knows show dbs and show collections".to_owned(),
            range: list.range.clone(),
        }),
    }
}

/// Creates a command for the names of the collections. The two options together also work
/// for a user who can read only some collections.
pub(super) fn list_collections() -> Document {
    doc! { "listCollections": 1, "nameOnly": true, "authorizedCollections": true }
}

/// Reads the arguments of a call.
impl Call {
    /// Checks the number of the arguments.
    pub fn at_most(&self, count: usize) -> Result<(), SyntaxProblem> {
        if self.arguments.len() <= count {
            return Ok(());
        }
        let count = match count {
            0 => "no values".to_owned(),
            1 => "at most one value".to_owned(),
            count => format!("at most {count} values"),
        };
        Err(self.problem(format!("{} accepts {count}", self.name)))
    }

    /// Returns an argument, or `None` if it is missing or `null`.
    pub fn value(&self, index: usize) -> Result<Option<Bson>, SyntaxProblem> {
        let Some(argument) = self.arguments.get(index) else {
            return Ok(None);
        };
        let value = values::to_bson(argument).map_err(|message| self.problem(message))?;
        Ok(Some(value).filter(|value| *value != Bson::Null))
    }

    /// Returns a document, or an empty document if the argument is missing.
    pub fn document(&self, index: usize) -> Result<Document, SyntaxProblem> {
        match self.value(index)? {
            Some(Bson::Document(document)) => Ok(document),
            None => Ok(Document::new()),
            Some(_) => {
                let name = &self.name;
                let message = format!("Value {} of {name} is not a document", index + 1);
                Err(self.problem(message))
            }
        }
    }

    /// Returns a document that the operation needs.
    pub fn needed(&self, index: usize, purpose: &str) -> Result<Document, SyntaxProblem> {
        if self.value(index)?.is_none() {
            return Err(self.problem(format!("{} needs {purpose}", self.name)));
        }
        self.document(index)
    }

    /// Returns a list that the operation needs.
    pub fn list(&self, index: usize, purpose: &str) -> Result<Vec<Bson>, SyntaxProblem> {
        match self.value(index)? {
            Some(Bson::Array(list)) => Ok(list),
            _ => Err(self.problem(format!("{} needs {purpose}", self.name))),
        }
    }

    /// Returns the options, and checks their names.
    pub fn options(&self, index: usize, known: &[&str]) -> Result<Document, SyntaxProblem> {
        let options = self.document(index)?;
        match options.keys().find(|name| !known.contains(&name.as_str())) {
            Some(name) => {
                let message = format!("{} has no option {name} in Yorozu", self.name);
                Err(self.problem(message))
            }
            None => Ok(options),
        }
    }

    /// Returns the only argument if it is a number of documents or of milliseconds.
    pub fn only_number(&self) -> Result<i64, SyntaxProblem> {
        match self.arguments.as_slice() {
            [number] => number.as_integer().filter(|number| *number >= 0),
            _ => None,
        }
        .ok_or_else(|| self.problem(format!("{} needs one whole number from 0", self.name)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_list_needs_a_database_or_none() {
        let dbs = request("show dbs", None).unwrap();
        assert_eq!(dbs.database.as_deref(), Some("admin"));
        assert_eq!(dbs.access(), Access::Read);
        let collections = request("show collections", Some("shop")).unwrap();
        assert_eq!(collections.database.as_deref(), Some("shop"));
        assert_eq!(request("show collections", None).unwrap().database, None);
        assert!(request("show users", None).is_err());
    }

    #[test]
    fn an_explanation_never_runs_the_command() {
        let explained = |text| request(text, Some("shop")).unwrap().explained();
        for text in [
            "db.a.find({ a: 1 }).explain('executionStats')",
            "db.a.aggregate([{ $out: 'b' }])",
            "db.a.deleteMany({}, { writeConcern: { w: 1 } })",
            "db.a.updateOne({}, { $set: { a: 1 } })",
            "db.a.findOneAndDelete({})",
            "db.a.countDocuments()",
            "db.a.distinct('a')",
        ] {
            let request = explained(text).unwrap();
            assert_eq!(request.access(), Access::Read, "{text}");
            let command = &request.commands[0];
            assert_eq!(command.get_str("verbosity").unwrap(), "queryPlanner");
            let inner = command.get_document("explain").unwrap();
            assert!(!inner.contains_key("explain") && !inner.contains_key("writeConcern"));
        }
        for text in ["db.a.drop()", "db.a.insertOne({})", "show dbs"] {
            assert!(explained(text).is_none(), "{text}");
        }
    }
}
