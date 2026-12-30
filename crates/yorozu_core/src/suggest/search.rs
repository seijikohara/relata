//! Finds the candidates for a position in a statement.

use std::{
    borrow::Cow,
    collections::{HashMap, HashSet},
};

use yorozu_sql::{Completion, Dialect, Suggestion, TableReference};

use super::{CandidateKind, Catalog, catalog::Table};
use crate::ForeignKey;

/// How well a name fits the typed text. The best is first.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum Fit {
    Complete,
    Start,
    /// The start of a word inside the name, such as `id` in `customer_id`.
    Word,
    Inside,
}

/// The place in the list for candidates with the same [`Fit`].
pub(super) type Group = usize;

/// The groups of one [`Suggestion`] have following numbers.
const GROUP_SIZE: Group = 8;

/// A candidate before the texts exist. Only the best ones need texts.
pub(super) struct Found<'a> {
    pub fit: Fit,
    pub group: Group,
    /// The place between the columns of the statement. Other candidates have the
    /// order of their names.
    pub order: usize,
    pub kind: CandidateKind,
    pub name: Cow<'a, str>,
    /// The name before the period.
    pub qualifier: Option<&'a str>,
    pub detail: Detail<'a>,
}

pub(super) enum Detail<'a> {
    Nothing,
    Text(Cow<'a, str>),
    Column(&'a str, &'a str),
}

/// A table of the statement.
struct Used<'a> {
    reference: &'a TableReference,
    /// The table of the database. Queries in parentheses have none.
    table: Option<&'a Table>,
}

impl<'a> Found<'a> {
    fn new(name: impl Into<Cow<'a, str>>, kind: CandidateKind, group: Group) -> Self {
        Self {
            fit: Fit::Inside,
            group,
            order: 0,
            kind,
            name: name.into(),
            qualifier: None,
            detail: Detail::Nothing,
        }
    }
}

/// Collects the candidates for one position.
pub(super) struct Search<'a> {
    catalog: &'a Catalog,
    completion: &'a Completion,
    dialect: Dialect,
    used: Vec<Used<'a>>,
    found: Vec<Found<'a>>,
}

impl<'a> Search<'a> {
    pub fn new(catalog: &'a Catalog, completion: &'a Completion) -> Self {
        let used = completion.tables.iter().map(|reference| Used {
            reference,
            table: match reference.columns {
                Some(_) => None,
                None => catalog.table(&reference.qualifiers, &reference.name),
            },
        });
        Self {
            catalog,
            completion,
            dialect: catalog.engine.dialect(),
            used: used.collect(),
            found: Vec::new(),
        }
    }

    /// Finds all candidates. `before` is the script before the word.
    pub fn run(mut self, before: &str) -> Vec<Found<'a>> {
        let suggestions = &self.completion.suggestions;
        let has_qualifier = !self.completion.qualifiers.is_empty();
        // A list of columns, such as in "INSERT INTO t (a, b)", has no conditions.
        let is_value = suggestions.len() > 1 || has_qualifier;
        for (index, suggestion) in suggestions.iter().enumerate() {
            let group = index * GROUP_SIZE;
            match suggestion {
                Suggestion::Table => self.add_tables(group),
                Suggestion::Column => {
                    if is_value {
                        self.add_conditions(before, group);
                    }
                    self.add_columns(group + 1, is_value && !has_qualifier);
                }
                // The functions of the product have no schema. "CALL" needs a
                // procedure of the user.
                Suggestion::Function if has_qualifier || suggestions.len() == 1 => {}
                Suggestion::Function => {
                    self.add_words(self.dialect.functions(), CandidateKind::Function, group);
                }
                Suggestion::Keyword => {
                    self.add_words(self.dialect.keywords(), CandidateKind::Keyword, group);
                }
            }
        }
        self.found
    }

    /// Adds a candidate if its name fits.
    fn add(&mut self, found: Found<'a>) {
        if let Some(fit) = fit(&found.name, &self.completion.prefix) {
            self.found.push(Found { fit, ..found });
        }
    }

    /// Adds the words that start with the typed text.
    fn add_words(&mut self, words: Vec<&'static str>, kind: CandidateKind, group: Group) {
        let typed = &self.completion.prefix;
        for word in words {
            if fit(word, typed).is_some_and(|fit| fit <= Fit::Start) {
                self.add(Found::new(word, kind, group));
            }
        }
    }

    fn add_tables(&mut self, group: Group) {
        let catalog = self.catalog;
        let related = self.related_tables();
        if let Some(schema) = self.completion.qualifiers.last() {
            if let Some((_, content)) = catalog.schema(schema) {
                for table in &content.tables {
                    self.add_table(table, group + 2, None, &related);
                }
            } else if let Some(table) = self.table_before_period() {
                // The statement does not use the table yet.
                self.add_columns_of(table, group);
            }
            return;
        }
        for table in &self.completion.common_tables {
            let kind = CandidateKind::CommonTable;
            self.add(Found::new(&table.name, kind, group + 1));
        }
        for (schema, content) in &catalog.schemas {
            let is_default = catalog.default_schemas.contains(schema);
            let (qualifier, group) = if is_default {
                (None, group + 2)
            } else {
                (Some(schema.as_str()), group + 4)
            };
            for table in &content.tables {
                self.add_table(table, group, qualifier, &related);
            }
        }
        for schema in catalog.schemas.keys() {
            self.add(Found::new(schema, CandidateKind::Schema, group + 3));
        }
    }

    fn add_table(
        &mut self,
        table: &'a Table,
        group: Group,
        qualifier: Option<&'a str>,
        related: &HashMap<(&str, &str), String>,
    ) {
        let name = &table.name;
        let condition = related.get(&(name.schema.as_str(), name.name.as_str()));
        let (group, detail) = match condition {
            // The first group of the suggestion.
            Some(condition) => (group - group % GROUP_SIZE, condition.clone().into()),
            None => (group, name.schema.as_str().into()),
        };
        self.add(Found {
            qualifier,
            detail: Detail::Text(detail),
            ..Found::new(&name.name, CandidateKind::Table, group)
        });
    }

    /// Finds the table before the period, such as `s.t` in `s.t.`.
    fn table_before_period(&self) -> Option<&'a Table> {
        let (name, qualifiers) = self.completion.qualifiers.split_last()?;
        self.catalog.table(qualifiers, name)
    }

    fn add_columns_of(&mut self, table: &'a Table, group: Group) {
        for (order, column) in table.columns.iter().enumerate() {
            self.add(Found {
                order,
                detail: Detail::Column(&column.type_name, &table.name.name),
                ..Found::new(&column.name, CandidateKind::Column, group)
            });
        }
    }

    /// Adds the columns of the tables of the statement. If `accepts_table` is
    /// true, a column of several tables gets the name of its table.
    fn add_columns(&mut self, group: Group, accepts_table: bool) {
        let tables = self.completion.column_tables();
        let mut columns: Vec<(&'a str, &'a str, &'a str)> = Vec::new();
        for used in &self.used {
            if !tables
                .iter()
                .any(|table| std::ptr::eq(*table, used.reference))
            {
                continue;
            }
            let table = used.reference.visible_name();
            if let Some(names) = &used.reference.columns {
                columns.extend(names.iter().map(|name| (name.as_str(), "", table)));
            }
            let known = used.table.iter().flat_map(|table| &table.columns);
            columns.extend(known.map(|column| {
                let type_name = column.type_name.as_str();
                (column.name.as_str(), type_name, table)
            }));
        }
        if columns.is_empty() && tables.is_empty() && !self.completion.prefix.is_empty() {
            self.add_columns_of_all_tables(group);
        }
        let mut counts: HashMap<String, usize> = HashMap::new();
        for (name, ..) in &columns {
            *counts.entry(name.to_lowercase()).or_default() += 1;
        }
        for (order, (name, type_name, table)) in columns.into_iter().enumerate() {
            let count = counts.entry(name.to_lowercase()).or_default();
            let is_ambiguous = *count > 1;
            if is_ambiguous && !accepts_table {
                // The first of the columns stands for all of them.
                *count = 0;
            } else if *count == 0 {
                continue;
            }
            self.add(Found {
                order,
                qualifier: (is_ambiguous && accepts_table && !table.is_empty()).then_some(table),
                detail: Detail::Column(type_name, table),
                ..Found::new(name, CandidateKind::Column, group)
            });
        }
    }

    /// Adds the columns of the default schemas, because the statement has no
    /// table yet. The user often writes the columns before the table.
    fn add_columns_of_all_tables(&mut self, group: Group) {
        let catalog = self.catalog;
        let mut names = HashSet::new();
        let schemas = catalog.default_schemas.iter();
        let contents = schemas.filter_map(|schema| catalog.schemas.get(schema));
        for table in contents.flat_map(|content| &content.tables) {
            for column in &table.columns {
                if fit(&column.name, &self.completion.prefix).is_some()
                    && names.insert(column.name.as_str())
                {
                    self.add(Found {
                        detail: Detail::Column(&column.type_name, &table.name.name),
                        ..Found::new(&column.name, CandidateKind::Column, group)
                    });
                }
            }
        }
    }

    /// Finds the tables with a foreign key to or from a table of the statement.
    /// The key is the schema and the name, and the value is the condition.
    fn related_tables(&self) -> HashMap<(&'a str, &'a str), String> {
        let mut related = HashMap::new();
        for used in &self.used {
            let Some(table) = used.table else {
                continue;
            };
            let name = used.reference.visible_name();
            for key in &table.keys {
                let target = (key.target.schema.as_str(), key.target.name.as_str());
                related
                    .entry(target)
                    .or_insert_with(|| self.condition(key, name, target.1));
            }
            let contents = self.catalog.schemas.values();
            for source in contents.flat_map(|content| &content.tables) {
                for key in source.keys.iter().filter(|key| key.target == table.name) {
                    let source = (source.name.schema.as_str(), source.name.name.as_str());
                    related
                        .entry(source)
                        .or_insert_with(|| self.condition(key, source.1, name));
                }
            }
        }
        related
    }

    /// Writes the condition of a join, such as `orders.customer_id = customers.id`.
    fn condition(&self, key: &ForeignKey, source: &str, target: &str) -> String {
        self.equations((source, &key.columns), (target, &key.target_columns))
    }

    fn equations(&self, left: (&str, &[String]), right: (&str, &[String])) -> String {
        let name = |table: &str, column: &str| {
            let table = self.dialect.identifier(table);
            format!("{table}.{}", self.dialect.identifier(column))
        };
        let pairs = left.1.iter().zip(right.1);
        let parts: Vec<String> = pairs
            .map(|(a, b)| format!("{} = {}", name(left.0, a), name(right.0, b)))
            .collect();
        parts.join(" AND ")
    }

    /// Adds the conditions after `ON`. `before` is the script before the word.
    fn add_conditions(&mut self, before: &str, group: Group) {
        let mut before = before;
        while let Some(rest) = before.strip_suffix('.') {
            before = split_name(rest).0;
        }
        let before = before.trim_end_matches(|c: char| c.is_whitespace() || c == '(');
        let (before, word) = split_name(before);
        if !word.eq_ignore_ascii_case("ON") {
            return;
        }
        // The last table before "ON" is the joined table.
        let joined = self
            .dialect
            .unquote_identifier(split_name(before.trim_end()).1);
        let is_joined = |used: &Used<'_>| {
            let name = used.reference.visible_name();
            name.eq_ignore_ascii_case(&joined)
        };
        let has_joined = self.used.iter().any(is_joined);
        let mut conditions = Vec::new();
        for (source_index, source) in self.used.iter().enumerate() {
            for (target_index, target) in self.used.iter().enumerate() {
                let (Some(source_table), Some(target_table)) = (source.table, target.table) else {
                    continue;
                };
                if source_index == target_index
                    || has_joined && !is_joined(source) && !is_joined(target)
                {
                    continue;
                }
                let keys = source_table.keys.iter();
                for key in keys.filter(|key| key.target == target_table.name) {
                    let source = (source.reference.visible_name(), key.columns.as_slice());
                    let target = (
                        target.reference.visible_name(),
                        key.target_columns.as_slice(),
                    );
                    let Some(written) = self.completion.qualifiers.last() else {
                        conditions.push(self.equations(source, target));
                        continue;
                    };
                    // The user already wrote the first table of the condition.
                    for (left, right) in [(source, target), (target, source)] {
                        if left.0.eq_ignore_ascii_case(written) {
                            let length = self.dialect.identifier(left.0).len() + ".".len();
                            conditions.push(self.equations(left, right).split_off(length));
                        }
                    }
                }
            }
        }
        for (order, condition) in conditions.into_iter().enumerate() {
            self.add(Found {
                order,
                ..Found::new(condition, CandidateKind::Condition, group)
            });
        }
    }
}

/// Splits the text before its last name. The name keeps its quotation marks.
fn split_name(text: &str) -> (&str, &str) {
    let mark = match text.chars().last() {
        Some(']') => Some('['),
        Some(mark @ ('"' | '`')) => Some(mark),
        _ => None,
    };
    let start = match mark {
        Some(mark) => text[..text.len() - 1].rfind(mark).unwrap_or(text.len()),
        None => text
            .trim_end_matches(|c: char| c.is_alphanumeric() || c == '_' || c == '$')
            .len(),
    };
    text.split_at(start)
}

/// Returns how well a name fits the typed text.
fn fit(name: &str, typed: &str) -> Option<Fit> {
    let (name, typed) = (name.as_bytes(), typed.as_bytes());
    if typed.is_empty() {
        return Some(Fit::Start);
    }
    let mut parts = name.windows(typed.len()).enumerate();
    let mut best = None;
    while let Some((start, _)) = parts.find(|(_, part)| part.eq_ignore_ascii_case(typed)) {
        if start == 0 {
            let is_complete = name.len() == typed.len();
            return Some(if is_complete {
                Fit::Complete
            } else {
                Fit::Start
            });
        }
        let (before, first) = (name[start - 1], name[start]);
        let is_word = before.is_ascii_punctuation()
            || before == b' '
            || before.is_ascii_lowercase() && first.is_ascii_uppercase();
        if is_word {
            return Some(Fit::Word);
        }
        best = Some(Fit::Inside);
    }
    best
}
