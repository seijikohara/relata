//! Runs `find` and `aggregate`, and a few other commands of the MongoDB shell.

use std::{ops::Range, time::Duration};

use yorozu_core::{
    Access, CandidateKind, Command, Console, Control, Data, Direction, Document, DocumentQuery,
    Error, Fields, Language, Permit, Place, Reply, Suggestions, SyntaxProblem,
};

use super::{
    super::{
        ELAPSED, Request, Sample,
        condition::{self, Condition, Missing, conditions, problem},
        documents::{Collections, DATABASE, fits},
    },
    LineEnd, check_permit, mask_after, quoted, replies, select, split, suggest, word_start,
};

const READING: [&str; 4] = ["find", "findOne", "countDocuments", "aggregate"];
const CHANGING: [&str; 2] = ["insertOne", "deleteMany"];
/// The stages of a pipeline that write the result into a collection.
const WRITING_STAGES: [&str; 2] = ["$out", "$merge"];

/// The call of a function.
struct Call {
    name: String,
    arguments: Vec<Data>,
}

impl Call {
    /// Returns the fields of the first argument. A missing argument has no fields.
    fn fields(&self) -> Fields {
        let first = self.arguments.first();
        first.and_then(Data::fields).cloned().unwrap_or_default()
    }

    /// Returns the stages of a pipeline with their names.
    fn stages(&self) -> Vec<(&str, &Data)> {
        let stages = match self.arguments.first() {
            Some(Data::Array(stages)) => stages.as_slice(),
            _ => &[],
        };
        let fields = stages.iter().filter_map(Data::fields).flatten();
        fields.map(|(name, value)| (name.as_str(), value)).collect()
    }
}

/// A command such as `db.orders.find({}).limit(5)`.
struct Chain {
    collection: String,
    first: Call,
    rest: Vec<Call>,
}

/// Reads a command.
fn parse(text: &str) -> Result<Chain, SyntaxProblem> {
    let Some(rest) = text.strip_prefix("db.") else {
        let end = text.find(char::is_whitespace).unwrap_or(text.len());
        return Err(SyntaxProblem {
            message: "The console does not run JavaScript. Write a command such as \
                      db.orders.find()"
                .to_owned(),
            range: 0..end,
        });
    };
    let mut position = text.len() - rest.len();
    let end = rest.find('.').unwrap_or(rest.len());
    let collection = rest[..end].to_owned();
    position += end;
    let mut calls = Vec::new();
    while position < text.len() {
        let (call, end) = call(text, position)?;
        calls.push(call);
        position = end + text[end..].len() - text[end..].trim_start().len();
    }
    if calls.is_empty() {
        return Err(problem(
            "The name of a function is missing",
            &collection,
            text,
        ));
    }
    Ok(Chain {
        collection,
        first: calls.remove(0),
        rest: calls,
    })
}

/// Reads a call such as `.find({ status: "open" })`, and returns the position after it.
fn call(text: &str, start: usize) -> Result<(Call, usize), SyntaxProblem> {
    let at = |position: usize, message: &str| SyntaxProblem {
        message: message.to_owned(),
        range: position..text.len().min(position + 1),
    };
    let Some(rest) = text[start..].strip_prefix('.') else {
        return Err(at(start, "A point is missing before the next function"));
    };
    let Some(open) = rest.find('(').map(|open| start + 1 + open) else {
        return Err(at(text.len(), "A parenthesis is missing"));
    };
    let Some(close) = closing(text, open) else {
        return Err(at(open, "The parenthesis has no end"));
    };
    // A list has the same syntax between its brackets as the arguments.
    let list = format!("[{}]", &text[open + 1..close]);
    let arguments = Data::parse(&list).map_err(|problem| SyntaxProblem {
        range: open + problem.range.start..open + problem.range.end,
        ..problem
    })?;
    let call = Call {
        name: text[start + 1..open].trim().to_owned(),
        arguments: match arguments {
            Data::Array(arguments) => arguments,
            _ => Vec::new(),
        },
    };
    Ok((call, close + 1))
}

/// Returns the position of the bracket that ends the one at a position.
fn closing(text: &str, open: usize) -> Option<usize> {
    let (mut position, mut depth) = (open, 0_usize);
    while let Some(character) = text[position..].chars().next() {
        match character {
            '(' | '[' | '{' => depth += 1,
            ')' | ']' | '}' => {
                depth -= 1;
                if depth == 0 {
                    return Some(position);
                }
            }
            '"' | '\'' => {
                position += quoted(&text[position..]);
                continue;
            }
            _ => {}
        }
        position += character.len_utf8();
    }
    None
}

/// Returns whether a command changes something, and what it can destroy.
fn check(text: &str) -> (Access, Option<String>) {
    let Ok(chain) = parse(text) else {
        return (Access::Write, None);
    };
    let (name, collection) = (chain.first.name.as_str(), &chain.collection);
    let stages = chain.first.stages();
    let writing = stages
        .iter()
        .find(|(stage, _)| WRITING_STAGES.contains(stage));
    if READING.contains(&name) && writing.is_none() {
        return (Access::Read, None);
    }
    let danger = match (name, writing) {
        ("deleteMany", _) if chain.first.fields().is_empty() => Some(format!(
            "The command deletes all documents of the collection {collection}."
        )),
        ("drop", _) => Some(format!(
            "The command deletes the collection {collection} with its indexes."
        )),
        (_, Some(("$out", target))) => Some(format!(
            "The command replaces the collection {}.",
            target.as_text().unwrap_or_default()
        )),
        _ => None,
    };
    (Access::Write, danger)
}

/// Performs a command. The text gives the positions of the problems.
fn execute(
    data: &mut Collections,
    database: &str,
    chain: &Chain,
    limit: usize,
    text: &str,
) -> Result<Vec<Reply>, Error> {
    let name = chain.collection.as_str();
    let first = &chain.first;
    let read = |fields: &Fields| conditions(fields, text).map_err(Error::Syntax);
    let find = |data: &Collections| -> Result<Vec<Data>, Error> {
        Ok(matching(data.read(database, name), &read(&first.fields())?))
    };
    let documents = |documents| replies(documents, limit, Reply::Documents);
    match first.name.as_str() {
        "find" => {
            let mut found = find(data)?;
            for call in &chain.rest {
                let argument = call.arguments.first();
                match (call.name.as_str(), argument) {
                    ("sort", Some(order)) => found = sorted(found, order)?,
                    ("limit", Some(count)) => found.truncate(size(count)),
                    _ => return Err(unknown(&call.name, text)),
                }
            }
            Ok(documents(found))
        }
        "findOne" => Ok(vec![match find(data)?.into_iter().next() {
            Some(document) => Reply::Documents(vec![document]),
            None => Reply::Message("No document fits the condition.".to_owned()),
        }]),
        "countDocuments" => {
            let count = find(data)?.len();
            Ok(vec![Reply::Value(Data::integer(count as i64))])
        }
        "aggregate" => {
            let mut found = data.read(database, name);
            for (stage, value) in first.stages() {
                found = match (stage, value) {
                    ("$match", Data::Object(fields)) => matching(found, &read(fields)?),
                    ("$group", Data::Object(fields)) => grouped(&found, fields, text)?,
                    ("$sort", order) => sorted(found, order)?,
                    ("$limit", count) => {
                        found.truncate(size(count));
                        found
                    }
                    _ => return Err(unknown(stage, text)),
                };
            }
            Ok(documents(found))
        }
        "insertOne" => {
            let document = Data::Object(first.fields());
            let id = data.insert(database, name, &document).to_text();
            Ok(vec![Reply::Message(format!("Inserted the document {id}."))])
        }
        "deleteMany" => {
            let conditions = read(&first.fields())?;
            let count = data.delete(database, name, &conditions);
            let noun = if count == 1 { "document" } else { "documents" };
            Ok(vec![Reply::Message(format!("Deleted {count} {noun}."))])
        }
        other => Err(unknown(other, text)),
    }
}

fn unknown(name: &str, text: &str) -> Error {
    let message = format!("The sample server does not know {name}");
    Error::Syntax(problem(message, name, text))
}

fn matching(documents: Vec<Data>, conditions: &[Condition]) -> Vec<Data> {
    let documents = documents.into_iter();
    documents
        .filter(|document| fits(document, conditions))
        .collect()
}

/// Reads the number of a limit. No limit is too large for the sample.
fn size(count: &Data) -> usize {
    let count = count.as_integer().and_then(|count| count.try_into().ok());
    count.unwrap_or(usize::MAX)
}

/// Sorts documents by the fields of `{ name: 1 }`.
fn sorted(documents: Vec<Data>, order: &Data) -> Result<Vec<Data>, Error> {
    let fields = order.fields().cloned().unwrap_or_default().into_iter();
    let sort = fields.map(|(name, direction)| match direction.as_integer() {
        Some(-1) => (name, Direction::Descending),
        _ => (name, Direction::Ascending),
    });
    let query = DocumentQuery {
        filter: String::new(),
        sort: sort.collect(),
        page_size: usize::MAX,
    };
    let documents = documents.into_iter().map(|value| Document {
        id: value.get("_id").cloned().unwrap_or(Data::Null),
        value,
        version: None,
    });
    let page = condition::page(documents, &query, Missing::First, None)?;
    let documents = page.documents.into_iter();
    Ok(documents.map(|document| document.value).collect())
}

/// Counts the documents for each value of a field, such as
/// `{ _id: "$status", orders: { $sum: 1 } }`.
fn grouped(documents: &[Data], fields: &Fields, text: &str) -> Result<Vec<Data>, Error> {
    let mut path = None;
    let mut names = Vec::new();
    for (name, value) in fields {
        match (name.as_str(), value) {
            ("_id", value) => {
                let value = value.as_text().unwrap_or_default();
                path = value.strip_prefix('$').map(str::to_owned);
            }
            (_, sum) if sum.get("$sum").and_then(Data::as_integer) == Some(1) => names.push(name),
            _ => return Err(unknown(name, text)),
        }
    }
    let mut groups: Vec<(Data, i64)> = Vec::new();
    for document in documents {
        let key = path.as_deref().map(|path| condition::value(document, path));
        let key = key.unwrap_or(Data::Null);
        match groups.iter_mut().find(|(group, _)| *group == key) {
            Some((_, count)) => *count += 1,
            None => groups.push((key, 1)),
        }
    }
    let groups = groups.into_iter().map(|(key, count)| {
        let counts = names
            .iter()
            .map(|name| ((*name).clone(), Data::integer(count)));
        let id = ("_id".to_owned(), key);
        Data::Object([id].into_iter().chain(counts).collect())
    });
    Ok(groups.collect())
}

fn database(place: Option<&Place>) -> &str {
    place.map_or(DATABASE, Place::root)
}

impl Console for Sample<Collections> {
    fn language(&self) -> Language {
        Language::MongoShell
    }

    fn plan(&self, text: &str, selection: Range<usize>) -> Vec<Command> {
        let ranges = select(text, selection, |text| split(text, LineEnd::Ends));
        let ranges = ranges.into_iter();
        ranges
            .map(|range| super::command(text, range, check))
            .collect()
    }

    fn run(
        &self,
        command: &Command,
        place: Option<&Place>,
        limit: usize,
        permit: Option<Permit>,
        control: &Control,
        on_reply: &mut dyn FnMut(Reply),
    ) -> Result<Duration, Error> {
        check_permit(command, permit)?;
        let chain = parse(&command.text).map_err(Error::Syntax)?;
        let replies = self.request(Request::Run, control, |data| {
            execute(data, database(place), &chain, limit, &command.text)
        })?;
        replies.into_iter().for_each(on_reply);
        Ok(ELAPSED)
    }

    fn explain(
        &self,
        command: &Command,
        place: Option<&Place>,
        control: &Control,
    ) -> Result<Option<Data>, Error> {
        let chain = parse(&command.text).map_err(Error::Syntax)?;
        self.request(Request::Run, control, |_| {
            let object = |fields: Vec<(&str, Data)>| {
                let fields = fields.into_iter();
                Data::Object(
                    fields
                        .map(|(name, value)| (name.to_owned(), value))
                        .collect(),
                )
            };
            let namespace = format!("{}.{}", database(place), chain.collection);
            let filter = Data::Object(chain.first.fields());
            let stage = object(vec![
                ("stage", Data::text("COLLSCAN")),
                ("filter", filter.clone()),
                ("direction", Data::text("forward")),
            ]);
            let planner = object(vec![
                ("namespace", Data::text(namespace)),
                ("parsedQuery", filter),
                ("winningPlan", stage),
                ("rejectedPlans", Data::Array(Vec::new())),
            ]);
            Ok(Some(object(vec![("queryPlanner", planner)])))
        })
    }

    fn suggest(&self, text: &str, offset: usize, place: Option<&Place>) -> Suggestions {
        let is_part = |part: char| part.is_alphanumeric() || part == '_';
        let start = word_start(text, offset, is_part);
        let range = start..text.floor_char_boundary(offset);
        // The word before the point decides whether a collection or a function follows.
        let before = text[..start].strip_suffix('.').unwrap_or_default();
        let owner = &before[word_start(before, before.len(), is_part)..];
        if owner == "db" {
            let names = self.data().names(database(place));
            return suggest(text, range, names, CandidateKind::Table);
        }
        let functions = READING.iter().chain(&CHANGING);
        let functions = functions.filter(|_| !owner.is_empty());
        let functions = functions.map(|name| (*name).to_owned());
        suggest(text, range, functions, CandidateKind::Function)
    }

    fn mask_secrets(&self, text: &str) -> String {
        mask_after(text, "pwd")
    }
}
