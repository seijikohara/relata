//! Runs the statements of CQL that the sample server knows.

use std::{ops::Range, time::Duration};

use yorozu_core::{
    Access, CandidateKind, Command, Console, Control, Data, Error, Language, Permit, Place, Reply,
    Suggestions,
};

use super::{
    super::{
        ELAPSED, Request, Sample,
        cassandra::{
            Keyspaces,
            cql::{TokenKind, tokens},
            parser::{self, Name, Statement},
        },
    },
    check_permit, command, mask_after, select, suggest, table, word_start,
};

/// The first words of the statements that only read.
const READING: [&str; 4] = ["SELECT", "DESCRIBE", "DESC", "LIST"];
const KEYWORDS: [&str; 20] = [
    "ALLOW FILTERING",
    "AND",
    "DELETE",
    "DESCRIBE",
    "FROM",
    "IF EXISTS",
    "IF NOT EXISTS",
    "IN",
    "INSERT INTO",
    "KEYSPACES",
    "LIMIT",
    "ORDER BY",
    "SELECT",
    "SET",
    "TABLE",
    "TABLES",
    "TRUNCATE",
    "UPDATE",
    "VALUES",
    "WHERE",
];
const USE: &str = "The console has no statement USE. Open the keyspace in the list, or write the \
                   keyspace before the table, such as shop.orders.";

/// Finds the statements without the semicolons and without the comments around them.
fn statements(text: &str) -> Vec<Range<usize>> {
    let mut ranges = Vec::new();
    let mut is_inside = false;
    for token in tokens(text) {
        match (token.kind, &text[token.range.clone()]) {
            (TokenKind::Comment, _) => {}
            (TokenKind::Symbol, ";") => is_inside = false,
            _ if is_inside => {
                if let Some(range) = ranges.last_mut() {
                    let range: &mut Range<usize> = range;
                    range.end = token.range.end;
                }
            }
            _ => {
                ranges.push(token.range);
                is_inside = true;
            }
        }
    }
    ranges
}

fn first_word(text: &str) -> String {
    let word = text.split(|part: char| !part.is_alphanumeric()).next();
    word.unwrap_or_default().to_uppercase()
}

fn examine(text: &str, keyspaces: &Keyspaces) -> (Access, Option<String>) {
    if READING.contains(&first_word(text).as_str()) {
        return (Access::Read, None);
    }
    let written = |name: &Name| match &name.keyspace {
        Some(keyspace) => format!("{keyspace}.{}", name.name),
        None => name.name.clone(),
    };
    let danger = match parser::read(text) {
        Ok(Statement::Truncate(table)) => {
            let table = written(&table);
            Some(format!(
                "The statement deletes all rows of the table {table}."
            ))
        }
        Ok(Statement::Delete { table, key, .. }) => {
            let keyspace = table.keyspace.clone();
            let known =
                keyspace.and_then(|keyspace| keyspaces.known_key(&[keyspace, table.name.clone()]));
            let table = written(&table);
            match known {
                None => Some(format!(
                    "The statement can delete more than one row of the table {table}."
                )),
                Some(names) => {
                    let has = |name: &&str| key.iter().any(|part| part.column == *name);
                    (!names.iter().all(has)).then(|| {
                        format!(
                            "The condition does not set the complete primary key ({}), so the \
                             statement can delete many rows of the table {table}.",
                            names.join(", ")
                        )
                    })
                }
            }
        }
        _ => None,
    };
    (Access::Write, danger)
}

impl Console for Sample<Keyspaces> {
    fn language(&self) -> Language {
        Language::Cql
    }

    fn plan(&self, text: &str, selection: Range<usize>) -> Vec<Command> {
        let keyspaces = self.data();
        let ranges = select(text, selection, statements).into_iter();
        ranges
            .map(|range| command(text, range, |text| examine(text, &keyspaces)))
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
        if first_word(&command.text) == "USE" {
            return Err(Error::NotPossible(USE.to_owned()));
        }
        check_permit(command, permit)?;
        let keyspace = place.map(|place| place.root().to_owned());
        let answer = self.request(Request::Run, control, |keyspaces| {
            keyspaces.run(&command.text, keyspace.as_deref())
        })?;
        match answer {
            Some((columns, rows)) => table(columns, rows, limit).into_iter().for_each(on_reply),
            None => on_reply(Reply::Message("Done.".to_owned())),
        }
        Ok(ELAPSED)
    }

    fn explain(&self, _: &Command, _: Option<&Place>, _: &Control) -> Result<Option<Data>, Error> {
        Ok(None)
    }

    fn suggest(&self, text: &str, offset: usize, place: Option<&Place>) -> Suggestions {
        let start = word_start(text, offset, |part| part.is_alphanumeric() || part == '_');
        let before = text[..start].trim_end();
        let keyspaces = self.data();
        if let Some(before) = before.strip_suffix('.') {
            let owner = word_start(before, before.len(), |part| {
                part.is_alphanumeric() || part == '_'
            });
            let names = keyspaces.names_in(&before[owner..]);
            return suggest(text, start..offset, names, CandidateKind::Table);
        }
        let last = before.split_whitespace().next_back().unwrap_or_default();
        let is_table = ["FROM", "INTO", "UPDATE", "TABLE"]
            .iter()
            .any(|word| last.eq_ignore_ascii_case(word));
        if is_table {
            let names = place.map(|place| keyspaces.names_in(place.root()));
            let names = names.unwrap_or_else(|| keyspaces.names());
            return suggest(text, start..offset, names, CandidateKind::Table);
        }
        let columns = suggest(
            text,
            start..offset,
            keyspaces.known_columns(),
            CandidateKind::Column,
        );
        let keywords = KEYWORDS.map(str::to_owned);
        let mut suggestions = suggest(text, start..offset, keywords, CandidateKind::Keyword);
        suggestions.candidates.splice(0..0, columns.candidates);
        suggestions
    }

    fn mask_secrets(&self, text: &str) -> String {
        mask_after(text, "password")
    }
}
