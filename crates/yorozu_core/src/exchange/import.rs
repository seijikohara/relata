//! Reads rows from CSV and TSV files.

mod guess;

use std::{
    ops::ControlFlow,
    path::{Path, PathBuf},
};

use super::{
    delimited::{Parser, Record},
    encoding::{TextEncoding, TextReader},
    file_error,
};
use crate::{
    ChangeSet, ColumnDefinition, Control, Engine, Error, Kind, Session, TableStructure, Value,
    session::Transaction, writer::Writer,
};

/// The largest number of rows for [`Import::read_rows`]. [`Session::import`]
/// accepts more rows.
pub const CHANGE_SET_ROWS: usize = 1_000;
/// The largest number of problems that a check returns.
const MAX_PROBLEMS: usize = 100;
/// The largest number of rows of an INSERT statement. SQL Server accepts 1,000.
const BATCH_ROWS: usize = 500;
/// The size at which an INSERT statement ends. MySQL 5.7 accepts 4 MB.
const BATCH_BYTES: usize = 1024 * 1024;

/// The character between two values of a file.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum Delimiter {
    /// The character `,`.
    #[default]
    Comma,
    /// The tab character.
    Tab,
    /// The character `;`, as Excel writes it in several countries.
    Semicolon,
    /// The character `|`.
    Pipe,
}

impl Delimiter {
    /// All delimiters.
    pub const ALL: [Self; 4] = [Self::Comma, Self::Tab, Self::Semicolon, Self::Pipe];

    fn byte(self) -> u8 {
        match self {
            Self::Comma => b',',
            Self::Tab => b'\t',
            Self::Semicolon => b';',
            Self::Pipe => b'|',
        }
    }
}

/// How to read a file. [`Self::guess`] finds the values.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ImportOptions {
    /// The encoding of the text.
    pub encoding: TextEncoding,
    /// The character between two values.
    pub delimiter: Delimiter,
    /// Whether the first line contains the names of the columns.
    pub has_header: bool,
}

/// The first rows of a file.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ImportPreview {
    /// The rows with the texts of the file. `None` stands for NULL.
    pub rows: Vec<Vec<Option<String>>>,
    /// Whether the file has more rows.
    pub has_more: bool,
}

/// The result of [`Import::check`].
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ImportCheck {
    /// The number of rows in the file, with the rows that have a problem.
    pub rows: u64,
    /// The first 100 problems in the order of the file.
    pub problems: Vec<ImportProblem>,
    /// The number of all problems.
    pub problem_count: u64,
}

/// Why a row does not fit the table.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
#[error("Line {line}{}: {reason}", column.as_ref().map_or(String::new(), |name| format!(", column {name}")))]
pub struct ImportProblem {
    /// The line in the file, starting at 1.
    pub line: u64,
    /// The name of the column in the table. `None` stands for the complete line.
    pub column: Option<String>,
    /// The explanation for the user.
    pub reason: String,
}

/// The import of a file into a table.
///
/// 1. [`ImportOptions::guess`] finds out how to read the file.
/// 2. [`Self::new`] assigns the columns of the file to the columns of the table.
///    [`Self::assign`] changes the assignment, and [`Self::preview`] returns the
///    first rows.
/// 3. [`Self::check`] finds the values that do not fit the table.
/// 4. [`Self::read_rows`] reads a small file for a set of changes, so the user can
///    check and edit the rows. [`Session::import`] writes a file of any size.
///
/// # Missing values
///
/// Nothing between two delimiters stands for NULL, and `""` stands for an empty
/// text. If the column does not accept NULL, the database chooses the default
/// value. A text column without a default value receives an empty text. In all
/// columns with other types, `""` is also NULL.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Import {
    engine: Engine,
    table: TableStructure,
    path: PathBuf,
    options: ImportOptions,
    columns: Vec<String>,
    /// The position in the table for each column of the file.
    targets: Vec<Option<usize>>,
}

/// The values of a row by the positions of their columns in the table.
type Cells = Vec<(usize, Value)>;

/// The rows of a small file. [`Import::read_rows`] returns them.
#[derive(Clone, Debug)]
pub struct ImportedRows {
    table: TableStructure,
    rows: Vec<Cells>,
}

impl ImportedRows {
    /// Adds the rows to the changes, and returns their number. One step of
    /// [`ChangeSet::undo`] removes them.
    ///
    /// # Errors
    ///
    /// Returns [`Error::NotPossible`] if the changes belong to another table, or if
    /// the structure of the table changed.
    pub fn add_to(self, changes: &mut ChangeSet) -> Result<usize, Error> {
        if *changes.table() != self.table {
            return Err(Error::NotPossible(
                "The changes belong to another table. Start the import again.".to_owned(),
            ));
        }
        let count = self.rows.len();
        changes.together(|changes| {
            for cells in self.rows {
                changes.insert(cells);
            }
        });
        Ok(count)
    }
}

/// All functions read the file, so call them outside the main thread.
impl Import {
    /// Reads the names of the columns, and assigns them to the table.
    ///
    /// The names match in any case, and without spaces, hyphens, and underscores.
    /// A file without names has the same order as the table.
    ///
    /// # Errors
    ///
    /// Returns [`Error::File`] if the file is not readable or empty.
    pub fn new(
        engine: Engine,
        table: &TableStructure,
        path: &Path,
        options: ImportOptions,
    ) -> Result<Self, Error> {
        let mut first = None;
        read_records(path, options, &mut |record| {
            first = Some(record);
            Ok(ControlFlow::Break(()))
        })?;
        let Some(first) = first else {
            return Err(file_error(path, "The file has no rows."));
        };
        let names = first.fields.into_iter().enumerate();
        let columns: Vec<String> = names
            .map(|(index, name)| {
                let name = name.filter(|_| options.has_header);
                name.unwrap_or_else(|| format!("Column {}", index + 1))
            })
            .collect();
        let writer = Writer { engine, table };
        let targets = if options.has_header {
            guess::match_columns(&columns, writer)
        } else {
            let stored = writer.stored().map(Some);
            let targets = stored.chain(std::iter::repeat(None));
            targets.take(columns.len()).collect()
        };
        Ok(Self {
            engine,
            table: table.clone(),
            path: path.to_owned(),
            options,
            columns,
            targets,
        })
    }

    /// Returns the names of the columns in the file.
    pub fn columns(&self) -> &[String] {
        &self.columns
    }

    /// Returns the position in the table for each column of the file. The import
    /// ignores a column without a position.
    pub fn targets(&self) -> &[Option<usize>] {
        &self.targets
    }

    /// Assigns a column of the file to a column of the table. Another column of
    /// the file loses the same position. The import ignores the positions that
    /// do not exist, and the columns that the database calculates.
    pub fn assign(&mut self, column: usize, target: Option<usize>) {
        let writer = Writer {
            engine: self.engine,
            table: &self.table,
        };
        let is_valid = target.is_none_or(|target| writer.stored().any(|index| index == target));
        if !is_valid || column >= self.targets.len() {
            return;
        }
        for item in &mut self.targets {
            if *item == target {
                *item = None;
            }
        }
        self.targets[column] = target;
    }

    /// Returns the first rows.
    ///
    /// # Errors
    ///
    /// Returns [`Error::File`] if the file is not readable.
    pub fn preview(&self, limit: usize) -> Result<ImportPreview, Error> {
        let mut preview = ImportPreview {
            rows: Vec::new(),
            has_more: false,
        };
        self.records(&mut |record| {
            if preview.rows.len() == limit {
                preview.has_more = true;
                return Ok(ControlFlow::Break(()));
            }
            preview.rows.push(record.fields);
            Ok(ControlFlow::Continue(()))
        })?;
        Ok(preview)
    }

    /// Checks all values without the database. `on_progress` receives the number
    /// of rows until now.
    ///
    /// The server can still reject a row, for example because of a duplicate key
    /// or a long text.
    ///
    /// # Errors
    ///
    /// Returns [`Error::File`] if the file is not readable, or
    /// [`Error::Canceled`].
    pub fn check(
        &self,
        control: &Control,
        on_progress: &mut dyn FnMut(u64),
    ) -> Result<ImportCheck, Error> {
        let mut check = ImportCheck::default();
        self.rows(control, &mut |_, cells| {
            check.rows += 1;
            if let Err(problems) = cells {
                check.problem_count += problems.len() as u64;
                let free = MAX_PROBLEMS - check.problems.len();
                check.problems.extend(problems.into_iter().take(free));
            }
            if check.rows.is_multiple_of(BATCH_ROWS as u64) {
                on_progress(check.rows);
            }
            Ok(())
        })?;
        on_progress(check.rows);
        Ok(check)
    }

    /// Reads all rows for [`ImportedRows::add_to`]. The function blocks.
    ///
    /// # Errors
    ///
    /// Returns [`Error::InvalidRow`] if a value does not fit the table. Returns
    /// [`Error::NotPossible`] if the file has more than [`CHANGE_SET_ROWS`] rows.
    pub fn read_rows(&self, control: &Control) -> Result<ImportedRows, Error> {
        let mut rows = Vec::new();
        self.valid_rows(control, &mut |_, cells| {
            if rows.len() == CHANGE_SET_ROWS {
                return Err(Error::NotPossible(format!(
                    "The file has more than {CHANGE_SET_ROWS} rows. Import the file directly."
                )));
            }
            rows.push(cells);
            Ok(())
        })?;
        Ok(ImportedRows {
            table: self.table.clone(),
            rows,
        })
    }

    /// Reads the records without the names of the columns.
    fn records(
        &self,
        on_record: &mut dyn FnMut(Record) -> Result<ControlFlow<()>, Error>,
    ) -> Result<(), Error> {
        let mut is_header = self.options.has_header;
        read_records(&self.path, self.options, &mut |record| {
            // An empty line has one empty field.
            let is_empty = record.fields == [None] && self.columns.len() > 1;
            if std::mem::take(&mut is_header) || is_empty {
                return Ok(ControlFlow::Continue(()));
            }
            on_record(record)
        })
    }

    /// Reads the line and the values of each row.
    fn rows(
        &self,
        control: &Control,
        on_row: &mut dyn FnMut(u64, Result<Cells, Vec<ImportProblem>>) -> Result<(), Error>,
    ) -> Result<(), Error> {
        if self.targets.iter().all(Option::is_none) {
            return Err(Error::NotPossible(
                "No column of the file has a column in the table. Choose at least one.".to_owned(),
            ));
        }
        self.records(&mut |record| {
            if control.is_canceled() {
                return Err(Error::Canceled);
            }
            let line = record.line;
            on_row(line, self.cells(record))?;
            Ok(ControlFlow::Continue(()))
        })
    }

    /// Reads the rows until the first problem.
    fn valid_rows(
        &self,
        control: &Control,
        on_row: &mut dyn FnMut(u64, Cells) -> Result<(), Error>,
    ) -> Result<(), Error> {
        self.rows(control, &mut |line, cells| match cells {
            Ok(cells) => on_row(line, cells),
            Err(problems) => problems
                .into_iter()
                .next()
                .map_or(Ok(()), |problem| Err(Error::InvalidRow(problem))),
        })
    }

    /// Converts a record. The result omits the columns whose value the database
    /// chooses.
    fn cells(&self, record: Record) -> Result<Cells, Vec<ImportProblem>> {
        let (actual, expected) = (record.fields.len(), self.columns.len());
        if actual != expected {
            return Err(vec![ImportProblem {
                line: record.line,
                column: None,
                reason: format!("The line has {actual} values instead of {expected}."),
            }]);
        }
        let mut cells = Cells::new();
        let mut problems = Vec::new();
        for (field, target) in record.fields.into_iter().zip(&self.targets) {
            let Some(target) = *target else {
                continue;
            };
            let column = &self.table.columns[target];
            match value(column, field.as_deref()) {
                Ok(Some(value)) => cells.push((target, value)),
                Ok(None) => {}
                Err(reason) => problems.push(ImportProblem {
                    line: record.line,
                    column: Some(column.name.clone()),
                    reason,
                }),
            }
        }
        if problems.is_empty() {
            Ok(cells)
        } else {
            Err(problems)
        }
    }
}

/// Converts a field. Returns `None` if the database chooses the value.
fn value(column: &ColumnDefinition, field: Option<&str>) -> Result<Option<Value>, String> {
    let is_text = matches!(column.kind, Kind::Text | Kind::Array | Kind::Other);
    if let Some(text) = field.filter(|text| is_text || !text.is_empty()) {
        return match column.parse(text) {
            Ok(value) => Ok(Some(value)),
            Err(invalid) => Err(invalid.to_string()),
        };
    }
    if column.is_auto_increment {
        Ok(None)
    } else if column.is_nullable {
        Ok(Some(Value::Null))
    } else if column.default.is_some() {
        Ok(None)
    } else if column.kind == Kind::Text {
        Ok(Some(Value::Text(String::new())))
    } else {
        Err("The value is missing, and the column does not accept NULL.".to_owned())
    }
}

/// Reads all records of a file. The function stops if `on_record` returns
/// [`ControlFlow::Break`].
fn read_records(
    path: &Path,
    options: ImportOptions,
    on_record: &mut dyn FnMut(Record) -> Result<ControlFlow<()>, Error>,
) -> Result<(), Error> {
    let mut text = TextReader::open(path, options.encoding)?;
    let mut parser = Parser::new(options.delimiter.byte());
    let mut records = Vec::new();
    while let Some(part) = text.next_part()? {
        parser.read(part, &mut records);
        for record in records.drain(..) {
            if on_record(record)?.is_break() {
                return Ok(());
            }
        }
    }
    parser.finish(&mut records).map_err(|line| {
        let reason = format!("Line {line} has an opening quotation mark without a closing one.");
        file_error(path, reason)
    })?;
    for record in records {
        if on_record(record)?.is_break() {
            break;
        }
    }
    Ok(())
}

impl Session {
    /// Writes all rows of a file into the table in one transaction, and returns
    /// their number. `on_progress` receives the number of rows until now.
    ///
    /// The function reads the file in parts, so the file can be larger than the
    /// memory. After an error or a cancellation, the table stays the same.
    ///
    /// # Errors
    ///
    /// Returns [`Error::InvalidRow`] if a value does not fit the table. If the
    /// server rejects a statement, the error contains the lines of its rows. See
    /// [`Self::apply`] for the other errors.
    pub fn import(
        &self,
        import: &Import,
        control: &Control,
        on_progress: &mut dyn FnMut(u64),
    ) -> Result<u64, Error> {
        let writer = Writer {
            engine: self.engine(),
            table: &import.table,
        };
        self.transaction(control, |transaction| {
            let mut batch = Batch::default();
            let mut count = 0;
            import.valid_rows(control, &mut |line, cells| {
                if !batch.accepts(&cells) {
                    count += batch.send(writer, transaction)?;
                    on_progress(count);
                }
                batch.add(writer, line, &cells);
                Ok(())
            })?;
            count += batch.send(writer, transaction)?;
            on_progress(count);
            Ok(count)
        })
    }
}

/// The rows of the next statement.
#[derive(Default)]
struct Batch {
    /// The columns of all rows.
    columns: Vec<usize>,
    /// The values as SQL.
    rows: Vec<String>,
    bytes: usize,
    first_line: u64,
    last_line: u64,
}

impl Batch {
    /// Returns whether the statement can contain another row.
    fn accepts(&self, cells: &Cells) -> bool {
        // A statement without columns can add only one row.
        self.rows.is_empty()
            || self.rows.len() < BATCH_ROWS
                && self.bytes < BATCH_BYTES
                && !cells.is_empty()
                && cells.iter().map(|(column, _)| column).eq(&self.columns)
    }

    fn add(&mut self, writer: Writer<'_>, line: u64, cells: &Cells) {
        if self.rows.is_empty() {
            self.columns = cells.iter().map(|(column, _)| *column).collect();
            self.first_line = line;
        }
        let row = writer.tuple(cells.iter().map(|(_, value)| value));
        self.last_line = line;
        self.bytes += row.len();
        self.rows.push(row);
    }

    /// Writes the rows, and returns their number.
    fn send(
        &mut self,
        writer: Writer<'_>,
        transaction: &mut Transaction<'_>,
    ) -> Result<u64, Error> {
        let batch = std::mem::take(self);
        let count = batch.rows.len() as u64;
        if count == 0 {
            return Ok(0);
        }
        let text = if batch.columns.is_empty() {
            writer.insert(&Vec::new())
        } else {
            writer.insert_rows(&batch.columns, &batch.rows)
        };
        let result = transaction.change_returning(text, Some(count));
        result.map_err(|error| batch.explain(error))?;
        Ok(count)
    }

    /// Adds the lines of the rows to an error of the server.
    fn explain(&self, error: Error) -> Error {
        let Error::Server(mut error) = error else {
            return error;
        };
        let lines = format!(
            "The error is in the lines {} to {} of the file. Yorozu discarded all rows.",
            self.first_line, self.last_line
        );
        error.detail = Some(match error.detail {
            Some(detail) => format!("{detail}\n{lines}"),
            None => lines,
        });
        // The position belongs to a statement that the user does not see.
        error.position = None;
        error.line = None;
        Error::Server(error)
    }
}
