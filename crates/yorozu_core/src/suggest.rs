//! Suggests names, conditions, functions, and keywords while the user types.

mod catalog;
mod search;

use std::ops::Range;

use yorozu_sql::complete;

pub use catalog::Catalog;
use search::{Detail, Found, Search};

/// The largest number of candidates in an answer.
const MAX_CANDIDATES: usize = 200;

/// The answer of [`Catalog::suggest`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Suggestions {
    /// The text that a candidate replaces, in bytes. The range can reach behind
    /// the cursor, because it contains the complete word.
    pub range: Range<usize>,
    /// The candidates, the best first. The list has at most 200 items.
    pub candidates: Vec<Candidate>,
}

/// A text that can replace the word at the cursor.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Candidate {
    /// The text for the list, such as a name without quotation marks.
    pub label: String,
    /// The text for the statement. A name has quotation marks if it needs them.
    pub insert: String,
    /// The kind.
    pub kind: CandidateKind,
    /// More information. It is the type and the table of a column, or the schema
    /// of a table. After `JOIN`, it can be the condition for the table. The text
    /// can be empty.
    pub detail: String,
}

/// The kind of a [`Candidate`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum CandidateKind {
    /// The complete condition of a join, from a foreign key.
    Condition,
    /// A column.
    Column,
    /// A table or a view.
    Table,
    /// A table of a `WITH` clause.
    CommonTable,
    /// A schema.
    Schema,
    /// A function of the database product. The text has no parentheses.
    Function,
    /// A keyword in upper case.
    Keyword,
}

impl Catalog {
    /// Suggests texts for the position in the script, in bytes. The function
    /// never waits for the server.
    ///
    /// - A name fits if it contains the typed text, in any case. Names that start
    ///   with the text come first.
    /// - The tables with a foreign key to or from a table of the statement come
    ///   before the other tables.
    /// - After `ON`, the conditions of the foreign keys come first.
    /// - A column has the name of its table if several tables have the column.
    pub fn suggest(&self, text: &str, offset: usize) -> Suggestions {
        let completion = complete(self.engine.dialect(), text, offset);
        // The range is not valid in the middle of a character.
        let before = text.get(..completion.range.start).unwrap_or_default();
        let found = Search::new(self, &completion).run(before);
        let candidates = self.finish(found);
        Suggestions {
            range: completion.range,
            candidates,
        }
    }

    /// Sorts the best candidates, and writes their texts.
    fn finish(&self, mut found: Vec<Found<'_>>) -> Vec<Candidate> {
        let compare = |a: &Found<'_>, b: &Found<'_>| {
            let key = |item: &Found<'_>| (item.fit, item.group, item.order);
            key(a).cmp(&key(b)).then_with(|| a.name.cmp(&b.name))
        };
        if found.len() > MAX_CANDIDATES {
            found.select_nth_unstable_by(MAX_CANDIDATES, compare);
            found.truncate(MAX_CANDIDATES);
        }
        found.sort_by(compare);
        let dialect = self.engine.dialect();
        let candidates = found.into_iter().map(|item| {
            let is_name = !matches!(
                item.kind,
                CandidateKind::Condition | CandidateKind::Function | CandidateKind::Keyword
            );
            let (mut label, mut insert) = (String::new(), String::new());
            if let Some(qualifier) = item.qualifier {
                label = format!("{qualifier}.");
                insert = format!("{}.", dialect.identifier(qualifier));
            }
            if is_name {
                insert.push_str(&dialect.identifier(&item.name));
            } else {
                insert.push_str(&item.name);
            }
            label.push_str(&item.name);
            Candidate {
                label,
                insert,
                kind: item.kind,
                detail: match item.detail {
                    Detail::Nothing => String::new(),
                    Detail::Text(text) => text.into_owned(),
                    Detail::Column("", table) => table.to_owned(),
                    Detail::Column(type_name, "") => type_name.to_owned(),
                    Detail::Column(type_name, table) => format!("{type_name}, {table}"),
                },
            }
        });
        candidates.collect()
    }
}

#[cfg(test)]
mod tests;
