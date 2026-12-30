//! Finds out how to read a file.

use std::{collections::HashSet, ops::ControlFlow, path::Path};

use super::{Delimiter, ImportOptions, TextEncoding, read_records};
use crate::{Error, Kind, TableStructure, Value, compare::match_items, writer::Writer};

/// The number of records that show the delimiter.
const SAMPLE_RECORDS: usize = 50;

type Fields = Vec<Option<String>>;

impl ImportOptions {
    /// Finds the options for a file. The user can change them, because a short
    /// file is not always clear.
    ///
    /// - The delimiter is the character that gives the same number of values in
    ///   most of the first 50 rows.
    /// - The first line is a header if it contains the name of a column of the
    ///   table. It is also a header if all its values are different texts, and
    ///   none of them is a number or a date.
    ///
    /// The function reads the complete file, so call it outside the main thread.
    ///
    /// # Errors
    ///
    /// Returns [`Error::File`] if the file is not readable.
    pub fn guess(path: &Path, table: &TableStructure) -> Result<Self, Error> {
        let mut options = Self {
            encoding: TextEncoding::guess(path)?,
            delimiter: Delimiter::default(),
            has_header: true,
        };
        let mut best = (0, 0);
        let mut first = Fields::new();
        for delimiter in Delimiter::ALL {
            let sample = sample(
                path,
                Self {
                    delimiter,
                    ..options
                },
            )?;
            let Some(record) = sample.first() else {
                break;
            };
            let count = record.len();
            let same = sample.iter().filter(|other| other.len() == count).count();
            // One value for each row means that the character is absent. A comma
            // is also common inside of values, so the other characters win.
            if delimiter == Delimiter::Comma || count > 1 && (same, count) >= best {
                best = if count > 1 { (same, count) } else { best };
                options.delimiter = delimiter;
                first.clone_from(record);
            }
        }
        options.has_header = is_header(&first, table);
        Ok(options)
    }
}

/// Reads the first records. A wrong delimiter can lead to an open quotation mark,
/// which is not an error here.
fn sample(path: &Path, options: ImportOptions) -> Result<Vec<Fields>, Error> {
    let mut sample = Vec::new();
    let result = read_records(path, options, &mut |record| {
        if record.fields != [None] {
            sample.push(record.fields);
        }
        Ok(if sample.len() == SAMPLE_RECORDS {
            ControlFlow::Break(())
        } else {
            ControlFlow::Continue(())
        })
    });
    match result {
        Err(_) if !sample.is_empty() => Ok(sample),
        result => result.map(|()| sample),
    }
}

fn is_header(fields: &Fields, table: &TableStructure) -> bool {
    let texts: Vec<&str> = fields.iter().flatten().map(String::as_str).collect();
    let names: HashSet<String> = table.columns.iter().map(|item| plain(&item.name)).collect();
    if texts.iter().any(|text| names.contains(&plain(text))) {
        return true;
    }
    let is_value = |text: &&str| {
        let mut kinds = [Kind::Decimal, Kind::DateTime].into_iter();
        text.trim().is_empty() || kinds.any(|kind| Value::parse(kind, text).is_ok())
    };
    let different: HashSet<&&str> = texts.iter().collect();
    texts.len() == fields.len() && different.len() == texts.len() && !texts.iter().any(is_value)
}

/// Returns the position in the table for each name of a file. Each column of the
/// table belongs to only one name.
pub(super) fn match_columns(names: &[String], writer: Writer<'_>) -> Vec<Option<usize>> {
    let positions: Vec<usize> = writer.stored().collect();
    let columns = positions.iter().map(|index| &writer.table.columns[*index]);
    let columns: Vec<String> = columns.map(|column| column.name.clone()).collect();
    let mut matches = vec![None; names.len()];
    match_items(&mut matches, names, &columns, |name| Some(name.clone()));
    match_items(&mut matches, names, &columns, |name| Some(plain(name)));
    let matches = matches.into_iter();
    matches
        .map(|index| index.map(|index| positions[index]))
        .collect()
}

/// Returns a name in lower case without the characters between its words.
fn plain(name: &str) -> String {
    let characters = name.chars().filter(|c| !matches!(c, ' ' | '-' | '_'));
    characters.flat_map(char::to_lowercase).collect()
}
