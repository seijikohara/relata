//! Runs a small part of Cypher.

use std::{ops::Range, time::Duration};

use yorozu_core::{
    Access, CandidateKind, Command, Console, Control, Data, Error, Language, Permit, Place, Reply,
    ServerError, Suggestions, SyntaxProblem,
};

use super::{
    super::{
        ELAPSED, Request, Sample, cypher,
        graph::{Graph, Outcome, execute},
    },
    LineEnd, QUOTES, check_permit, mask_after, quoted, select, split, suggest, table, word_start,
};

/// The first words of the statements that only read.
const READING: [&str; 6] = ["MATCH", "OPTIONAL", "RETURN", "UNWIND", "WITH", "SHOW"];
/// The words that change something, or that can do it.
const CHANGING: [&str; 9] = [
    "CREATE", "MERGE", "DELETE", "SET", "REMOVE", "DROP", "CALL", "LOAD", "FOREACH",
];
const KEYWORDS: [&str; 7] = [
    "MATCH", "WHERE", "RETURN", "LIMIT", "CREATE", "DETACH", "DELETE",
];

/// Returns the words of a statement in upper case, without the ones in texts.
fn words(text: &str) -> Vec<String> {
    let mut words = vec![String::new()];
    let mut position = 0;
    while let Some(character) = text[position..].chars().next() {
        if QUOTES.contains(&character) {
            position += quoted(&text[position..]);
            words.push(String::new());
            continue;
        }
        if character.is_alphanumeric() || character == '_' {
            let last = words.last_mut();
            last.into_iter()
                .for_each(|word| word.extend(character.to_uppercase()));
        } else {
            words.push(String::new());
        }
        position += character.len_utf8();
    }
    words.retain(|word| !word.is_empty());
    words
}

/// Returns whether a statement changes something, and what it can destroy.
fn check(text: &str) -> (Access, Option<String>) {
    let words = words(text);
    let has = |keyword: &str| words.iter().any(|word| word == keyword);
    let is_reading = words
        .first()
        .is_some_and(|first| READING.contains(&first.as_str()));
    if is_reading && !CHANGING.iter().any(|word| has(word)) {
        return (Access::Read, None);
    }
    let danger = if has("DELETE") && !has("WHERE") {
        Some("The statement has no condition, so it can delete all nodes of the pattern.")
    } else if has("DROP") {
        Some("The statement deletes a part of the structure of the database.")
    } else {
        None
    };
    (Access::Write, danger.map(str::to_owned))
}

/// Converts a problem to the error of a server. The real server reads the statement too.
fn syntax_error(problem: SyntaxProblem, text: &str) -> Error {
    let before = &text[..problem.range.start];
    Error::Server(ServerError {
        code: "Neo.ClientError.Statement.SyntaxError".to_owned(),
        message: problem.message,
        detail: None,
        position: Some(before.chars().count()),
        line: Some(before.matches('\n').count()),
    })
}

impl Console for Sample<Graph> {
    fn language(&self) -> Language {
        Language::Cypher
    }

    fn plan(&self, text: &str, selection: Range<usize>) -> Vec<Command> {
        let ranges = select(text, selection, |text| split(text, LineEnd::Continues));
        let ranges = ranges.into_iter();
        ranges
            .map(|range| super::command(text, range, check))
            .collect()
    }

    fn run(
        &self,
        command: &Command,
        _: Option<&Place>,
        limit: usize,
        permit: Option<Permit>,
        control: &Control,
        on_reply: &mut dyn FnMut(Reply),
    ) -> Result<Duration, Error> {
        check_permit(command, permit)?;
        let outcome = self.request(Request::Run, control, |graph| {
            let statement = cypher::statement(&command.text)
                .map_err(|problem| syntax_error(problem, &command.text))?;
            execute(graph, &statement)
        })?;
        let replies = match outcome {
            Outcome::Message(text) => vec![Reply::Message(text)],
            Outcome::Rows { columns, rows } => table(columns, rows, limit),
        };
        replies.into_iter().for_each(on_reply);
        Ok(ELAPSED)
    }

    fn explain(
        &self,
        command: &Command,
        _: Option<&Place>,
        control: &Control,
    ) -> Result<Option<Data>, Error> {
        self.request(Request::Run, control, |_| {
            cypher::statement(&command.text)
                .map_err(|problem| syntax_error(problem, &command.text))?;
            let step = |name: &str, children: Vec<Data>| {
                let fields = [
                    ("operatorType", Data::text(name)),
                    ("children", Data::Array(children)),
                ];
                Data::Object(fields.map(|(name, value)| (name.to_owned(), value)).into())
            };
            let scan = step("NodeByLabelScan@neo4j", Vec::new());
            Ok(Some(step("ProduceResults@neo4j", vec![scan])))
        })
    }

    fn suggest(&self, text: &str, offset: usize, _: Option<&Place>) -> Suggestions {
        let start = word_start(text, offset, |part| part.is_alphanumeric() || part == '_');
        let range = start..text.floor_char_boundary(offset);
        if text[..start].ends_with(':') {
            let graph = self.data();
            let names = graph.labels().into_iter().chain(graph.types());
            let names = names.map(str::to_owned);
            return suggest(text, range, names, CandidateKind::Table);
        }
        let keywords = KEYWORDS.map(str::to_owned);
        suggest(text, range, keywords, CandidateKind::Keyword)
    }

    fn mask_secrets(&self, text: &str) -> String {
        mask_after(text, "password")
    }
}
