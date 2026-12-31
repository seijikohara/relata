//! Reads one command of the MongoDB shell. The functions read values only, and they run
//! no JavaScript.

use std::ops::Range;

use super::scan::{TokenKind, tokens};
use crate::{Data, SyntaxProblem, data::Reader};

const NO_SCRIPT: &str = "Yorozu reads one command at a time, and it does not run JavaScript.";
const NO_OPERATION: &str = "The command has no operation. Add one, for example .find().";
const NO_USE: &str = "Yorozu does not know the command use. Select the database in the window, \
     or start with db.getSiblingDB(\"name\").";
/// The words of a program that cannot start a value.
const SCRIPT_WORDS: [&str; 14] = [
    "async", "await", "class", "const", "for", "function", "if", "let", "return", "throw", "try",
    "typeof", "var", "while",
];

/// A command.
#[derive(Debug, PartialEq)]
pub(super) enum Input {
    /// `show` with the name of a list.
    Show(Name),
    /// An operation, such as `db.orders.find()`.
    Operation(Operation),
}

/// A name and its position.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Name {
    pub text: String,
    pub range: Range<usize>,
}

/// An operation of a database or of a collection.
#[derive(Debug, PartialEq)]
pub(super) struct Operation {
    /// The name from `getSiblingDB`.
    pub database: Option<String>,
    /// The collection, or `None` for an operation of the database.
    pub collection: Option<String>,
    pub call: Call,
    /// The calls after the operation, such as `.limit(10)`.
    pub chain: Vec<Call>,
}

/// The call of a function.
#[derive(Debug, PartialEq)]
pub(super) struct Call {
    pub name: String,
    pub arguments: Vec<Data>,
    /// The position of the name and of the arguments.
    pub range: Range<usize>,
}

impl Call {
    /// Creates a problem at the position of the call.
    pub fn problem(&self, message: impl Into<String>) -> SyntaxProblem {
        let message = message.into();
        let range = self.range.clone();
        SyntaxProblem { message, range }
    }

    /// Returns the only argument if it is a text.
    pub fn only_text(&self) -> Result<&str, SyntaxProblem> {
        match self.arguments.as_slice() {
            [Data::Text(text)] => Ok(text),
            _ => Err(self.problem(format!("{} needs one name in quotation marks", self.name))),
        }
    }
}

/// Reads a command.
pub(super) fn parse(text: &str) -> Result<Input, SyntaxProblem> {
    read(text).map_err(|problem| find_script(text).unwrap_or(problem))
}

fn read(text: &str) -> Result<Input, SyntaxProblem> {
    let mut reader = Reader::new(text);
    let start = name(&mut reader);
    match start.as_ref().map(|start| start.text.as_str()) {
        Some("db") => {
            let operation = operation(&mut reader)?;
            reader.finish()?;
            Ok(Input::Operation(operation))
        }
        Some("show") => {
            let list = name(&mut reader);
            let list = list.ok_or_else(|| reader.problem("Add dbs or collections"))?;
            reader.finish()?;
            Ok(Input::Show(list))
        }
        word => {
            let message = match word {
                Some("use") => NO_USE.to_owned(),
                _ => format!("{NO_SCRIPT} Start with db or show."),
            };
            let range = start.map_or(reader.problem("").range, |start| start.range);
            Err(SyntaxProblem { message, range })
        }
    }
}

fn name(reader: &mut Reader<'_>) -> Option<Name> {
    let text = reader.name()?.to_owned();
    let end = reader.position();
    let range = end - text.len()..end;
    Some(Name { text, range })
}

/// Reads everything after `db`.
fn operation(reader: &mut Reader<'_>) -> Result<Operation, SyntaxProblem> {
    let mut database = None;
    let mut collection: Vec<String> = Vec::new();
    loop {
        if reader.take('[') {
            let Data::Text(name) = reader.value()? else {
                return Err(reader.problem("The name needs quotation marks"));
            };
            if !reader.take(']') {
                return Err(reader.problem("A bracket is missing"));
            }
            collection.push(name);
            continue;
        }
        let Some(name) = member(reader)? else {
            return Err(reader.problem(NO_OPERATION));
        };
        let Some(call) = call(reader, &name)? else {
            collection.push(name.text);
            continue;
        };
        match call.name.as_str() {
            "getSiblingDB" if collection.is_empty() => {
                database = Some(call.only_text()?.to_owned());
            }
            "getCollection" if collection.is_empty() => {
                collection.push(call.only_text()?.to_owned());
            }
            _ => {
                return Ok(Operation {
                    database,
                    collection: (!collection.is_empty()).then(|| collection.join(".")),
                    call,
                    chain: chain(reader)?,
                });
            }
        }
    }
}

/// Reads a point and a name.
fn member(reader: &mut Reader<'_>) -> Result<Option<Name>, SyntaxProblem> {
    if !reader.take('.') {
        return Ok(None);
    }
    let name = name(reader);
    name.map(Some)
        .ok_or_else(|| reader.problem("A name is missing after the point"))
}

/// Reads the arguments after a name. Returns `None` if there are none.
fn call(reader: &mut Reader<'_>, name: &Name) -> Result<Option<Call>, SyntaxProblem> {
    reader.skip_space();
    if !reader.rest().starts_with('(') {
        return Ok(None);
    }
    let arguments = reader.arguments()?;
    Ok(Some(Call {
        name: name.text.clone(),
        arguments,
        range: name.range.start..reader.position(),
    }))
}

fn chain(reader: &mut Reader<'_>) -> Result<Vec<Call>, SyntaxProblem> {
    let mut chain = Vec::new();
    while let Some(name) = member(reader)? {
        let call = call(reader, &name)?;
        chain.push(call.ok_or_else(|| SyntaxProblem {
            message: format!(
                "{NO_SCRIPT} The parentheses after {} are missing.",
                name.text
            ),
            range: name.range,
        })?);
    }
    Ok(chain)
}

/// Finds the first part of a text that only a program can contain. The explanation is
/// more useful than a message about the next character.
fn find_script(text: &str) -> Option<SyntaxProblem> {
    let tokens = tokens(text);
    let is_script = |index: usize| {
        let token = &tokens[index];
        let previous = index.checked_sub(1).map(|index| &tokens[index]);
        let next = tokens.get(index + 1);
        match token.kind {
            TokenKind::Word => {
                SCRIPT_WORDS.contains(&token.content(text))
                    && !previous.is_some_and(|previous| previous.is_sign('.'))
                    && !next.is_some_and(|next| next.is_sign(':'))
            }
            TokenKind::Text => text[token.range.clone()].starts_with('`'),
            TokenKind::Sign('=') => true,
            _ => false,
        }
    };
    let index = (0..tokens.len()).find(|index| is_script(*index))?;
    Some(SyntaxProblem {
        message: NO_SCRIPT.to_owned(),
        range: tokens[index].range.clone(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn operation(text: &str) -> Operation {
        match parse(text).unwrap() {
            Input::Operation(operation) => operation,
            input => panic!("{input:?}"),
        }
    }

    fn problem(text: &str) -> (String, &str) {
        let problem = parse(text).expect_err(text);
        (problem.message, &text[problem.range])
    }

    #[test]
    fn a_command_names_its_target() {
        for (text, database, collection, name) in [
            ("db.orders.find()", None, Some("orders"), "find"),
            ("db.a.b.c.find()", None, Some("a.b.c"), "find"),
            ("db[\"a-b\"].x.find()", None, Some("a-b.x"), "find"),
            ("db.getCollection('a b').drop()", None, Some("a b"), "drop"),
            ("db.stats()", None, None, "stats"),
            ("db.stats.stats()", None, Some("stats"), "stats"),
            (
                "db.getSiblingDB('crm').version()",
                Some("crm"),
                None,
                "version",
            ),
            (
                "db /* x */ .getSiblingDB('crm')\n .getCollection('u') . find ( )",
                Some("crm"),
                Some("u"),
                "find",
            ),
        ] {
            let operation = operation(text);
            assert_eq!(operation.database.as_deref(), database, "{text}");
            assert_eq!(operation.collection.as_deref(), collection, "{text}");
            assert_eq!(operation.call.name, name, "{text}");
            assert!(operation.chain.is_empty());
        }
    }

    #[test]
    fn a_command_has_calls_with_values() {
        let text = "db.a.find({ $or: [{ n: /x/i }] }, null).sort({ n: -1 }).limit(5)";
        let operation = operation(text);
        assert_eq!(operation.call.arguments.len(), 2);
        let expected = r#"{"$or": [{"n": RegExp("x", "i")}]}"#;
        assert_eq!(operation.call.arguments[0].to_text(), expected);
        let chain = operation.chain.iter().map(|call| &text[call.range.clone()]);
        assert_eq!(chain.collect::<Vec<_>>(), ["sort({ n: -1 })", "limit(5)"]);
        let input = parse("show dbs").unwrap();
        assert!(matches!(input, Input::Show(list) if list.text == "dbs" && list.range == (5..8)));
    }

    #[test]
    fn a_program_has_an_explanation() {
        for (text, part) in [
            ("var x = db.a.find()", "var"),
            ("x = db.a.find()", "="),
            ("for (const x of y) { db.a.find() }", "for"),
            ("db.a.find().forEach(d => print(d))", "="),
            ("db.a.find({ $where: function() { return 1 } })", "function"),
            ("db.a.insertOne({ t: `x` })", "`x`"),
            ("print(1)", "print"),
            ("db.a.find().length", "length"),
        ] {
            let (message, range) = problem(text);
            assert!(message.starts_with(NO_SCRIPT), "{text}: {message}");
            assert_eq!(range, part, "{text}");
        }
        // The names of fields and collections can be words of a program.
        let text = "db.for.find({ if: 1, a: { $let: { vars: {}, in: 'x = 1' } } })";
        assert_eq!(operation(text).collection.as_deref(), Some("for"));
    }

    #[test]
    fn a_mistake_has_a_position() {
        for (text, message, part) in [
            ("db.a", NO_OPERATION, ""),
            ("use shop", NO_USE, "use"),
            (
                "db.a.find({a: open})",
                "A text needs quotation marks",
                "open",
            ),
            ("db.a.find({ a: 1 }", "A comma or ) is missing", ""),
            ("db.a.find() db.b", "The text must end here", "d"),
            ("db.", "A name is missing after the point", ""),
            ("db[1].find()", "The name needs quotation marks", "]"),
            ("show", "Add dbs or collections", ""),
            ("db.getCollection(a.b)", "A text needs quotation marks", "a"),
            (
                "db.getCollection()",
                "getCollection needs one name in quotation marks",
                "getCollection()",
            ),
        ] {
            assert_eq!(problem(text), (message.to_owned(), part), "{text}");
        }
    }
}
