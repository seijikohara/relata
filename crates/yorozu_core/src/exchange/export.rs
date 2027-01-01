//! Writes rows into files.

use std::{
    collections::HashSet,
    fs::{self, Permissions},
    io::{self, BufWriter, Write},
    os::unix::fs::PermissionsExt as _,
    path::{Path, PathBuf},
};

use serde::de::IgnoredAny;

use super::{delimited::write_field, file_error};
use crate::{
    Access, Column, ColumnDefinition, Control, Cursor, Engine, Error, Event, Kind, RelationKind,
    Row, Session, Statement, TableName, TableQuery, TableStructure, Value, browse::all_rows, flush,
    worker::Origin, writer::Writer,
};

/// The number of rows that an export reads at once.
const BATCH_ROWS: usize = 10_000;
/// The number of rows of an INSERT statement.
const INSERT_ROWS: usize = 100;
/// The permissions of a new file. The system removes the permissions that the
/// user does not want by default.
const FILE_MODE: u32 = 0o666;

/// The format of a file. The documentation of [`Exporter`] describes the values.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Format {
    /// Values with commas, and a line with the names of the columns.
    Csv,
    /// Values with tabs, and a line with the names of the columns.
    Tsv,
    /// An array with one object for each row.
    Json,
    /// A table in Markdown.
    Markdown,
    /// INSERT statements for a table.
    Insert(InsertTarget),
}

/// The table of the INSERT statements in a file.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct InsertTarget {
    engine: Engine,
    name: TableName,
    /// The columns, if the table exists.
    columns: Vec<ColumnDefinition>,
}

impl InsertTarget {
    /// Writes statements for a table that the caller names. The statements
    /// contain all columns of the result.
    pub fn new(engine: Engine, name: TableName) -> Self {
        Self {
            engine,
            name,
            columns: Vec::new(),
        }
    }

    /// Writes statements for an existing table. The statements omit the columns
    /// that the database calculates, and accept the values of identity columns.
    pub fn of_table(engine: Engine, table: &TableStructure) -> Self {
        Self {
            engine,
            name: table.name.clone(),
            columns: table.columns.clone(),
        }
    }

    /// Returns a table with the columns of a result.
    fn table(&self, columns: &[Column]) -> TableStructure {
        let columns = columns.iter().map(|column| {
            let mut known = self.columns.iter();
            let known = known.find(|known| known.name == column.name);
            known.cloned().unwrap_or_else(|| ColumnDefinition {
                name: column.name.clone(),
                type_name: column.type_name.clone(),
                kind: column.kind,
                is_nullable: true,
                default: None,
                generated: None,
                is_auto_increment: false,
                comment: None,
            })
        });
        TableStructure {
            name: self.name.clone(),
            kind: RelationKind::Table,
            comment: None,
            columns: columns.collect(),
            primary_key: Vec::new(),
            indexes: Vec::new(),
            foreign_keys: Vec::new(),
            referenced_by: Vec::new(),
            distant_references: Vec::new(),
            triggers: Vec::new(),
            has_conflict_rules: false,
        }
    }
}

/// Writes rows in a [`Format`]. Use it with a `Vec<u8>` to copy rows.
///
/// | Format | NULL | Empty text | Bytes |
/// | --- | --- | --- | --- |
/// | CSV, TSV | Nothing between the delimiters | `""` | `0x00ff` |
/// | JSON | `null` | `""` | `"0x00ff"` |
/// | Markdown | `NULL` | An empty cell | `0x00ff` |
/// | INSERT | `NULL` | `''` | A literal of the database |
///
/// - CSV and TSV put a value in quotation marks if it is an empty text, if it
///   starts or ends with a space, or if it contains the delimiter, a quotation
///   mark, or a line break. A quotation mark inside becomes two. A line ends
///   with a line feed.
/// - JSON is an array with one object for each row. Numbers stay exact, and a
///   reader can lose digits of long numbers. The special numbers `NaN` and
///   `Infinity` are texts. A second column with the same name gets a number,
///   such as `id_2`.
/// - Markdown writes a line break as `<br>`, and puts a backslash before the
///   characters `|`, `<`, and `\`.
/// - INSERT writes statements with up to 100 rows.
///
/// All files are in UTF-8.
#[derive(Debug)]
pub struct Exporter<W> {
    output: W,
    count: u64,
    body: Body,
}

#[derive(Debug)]
enum Body {
    Delimited(u8),
    /// The names as JSON texts.
    Json(Vec<String>),
    Markdown,
    Insert {
        engine: Engine,
        table: Box<TableStructure>,
        /// The positions of the columns that the statements contain.
        columns: Vec<usize>,
        /// The rows of the next statement.
        rows: Vec<String>,
    },
}

impl<W: Write> Exporter<W> {
    /// Writes the start of a file.
    ///
    /// # Errors
    ///
    /// Returns an error if the output does not accept the text.
    pub fn new(format: &Format, columns: &[Column], mut output: W) -> io::Result<Self> {
        let names = columns.iter().map(|column| column.name.as_str());
        let body = match format {
            Format::Csv | Format::Tsv => {
                let delimiter = if *format == Format::Csv { b',' } else { b'\t' };
                let mut line = String::new();
                write_line(&mut line, delimiter, names.map(Some));
                output.write_all(line.as_bytes())?;
                Body::Delimited(delimiter)
            }
            Format::Json => {
                output.write_all(b"[")?;
                let names = unique(names).into_iter().map(json_text);
                Body::Json(names.collect())
            }
            Format::Markdown => {
                let mut line = String::from("|");
                names.for_each(|name| write_cell(&mut line, name));
                line.push_str("\n|");
                for column in columns {
                    let is_number = matches!(
                        column.kind,
                        Kind::Integer | Kind::Decimal | Kind::Float | Kind::Double
                    );
                    line.push_str(if is_number { " ---: |" } else { " --- |" });
                }
                line.push('\n');
                output.write_all(line.as_bytes())?;
                Body::Markdown
            }
            Format::Insert(target) => {
                let engine = target.engine;
                let table = Box::new(target.table(columns));
                let writer = Writer {
                    engine,
                    table: &table,
                };
                let columns: Vec<usize> = writer.stored().collect();
                if let Some([on, _]) = writer.identity_setting(&columns) {
                    writeln!(output, "{on};")?;
                }
                Body::Insert {
                    engine,
                    table,
                    columns,
                    rows: Vec::new(),
                }
            }
        };
        Ok(Self {
            output,
            count: 0,
            body,
        })
    }

    /// Writes the next rows.
    ///
    /// # Errors
    ///
    /// Returns an error if the output does not accept the text.
    pub fn write(&mut self, rows: &[Row]) -> io::Result<()> {
        let mut line = String::new();
        for row in rows {
            line.clear();
            match &mut self.body {
                Body::Delimited(delimiter) => {
                    let texts: Vec<Option<String>> = row.iter().map(field).collect();
                    write_line(&mut line, *delimiter, texts.iter().map(Option::as_deref));
                }
                Body::Json(names) => {
                    line.push_str(if self.count == 0 { "\n  {" } else { ",\n  {" });
                    for (index, (name, value)) in names.iter().zip(row).enumerate() {
                        let separator = if index == 0 { "" } else { ", " };
                        line.push_str(&format!("{separator}{name}: {}", json(value)));
                    }
                    line.push('}');
                }
                Body::Markdown => {
                    line.push('|');
                    for value in row {
                        write_cell(&mut line, &value.to_string());
                    }
                    line.push('\n');
                }
                Body::Insert {
                    engine,
                    table,
                    columns,
                    rows,
                } => {
                    let writer = Writer {
                        engine: *engine,
                        table,
                    };
                    rows.push(writer.tuple(columns.iter().map(|index| &row[*index])));
                    if rows.len() == INSERT_ROWS {
                        write_insert(&mut line, writer, columns, rows);
                    }
                }
            }
            self.output.write_all(line.as_bytes())?;
            self.count += 1;
        }
        Ok(())
    }

    /// Returns the number of rows until now.
    pub fn count(&self) -> u64 {
        self.count
    }

    /// Writes the end of the file, and returns the output.
    ///
    /// # Errors
    ///
    /// Returns an error if the output does not accept the text.
    pub fn finish(mut self) -> io::Result<W> {
        match &mut self.body {
            Body::Delimited(_) | Body::Markdown => {}
            Body::Json(_) => {
                let end: &[u8] = if self.count == 0 { b"]\n" } else { b"\n]\n" };
                self.output.write_all(end)?;
            }
            Body::Insert {
                engine,
                table,
                columns,
                rows,
            } => {
                let writer = Writer {
                    engine: *engine,
                    table,
                };
                let mut line = String::new();
                if !rows.is_empty() {
                    write_insert(&mut line, writer, columns, rows);
                }
                if let Some([_, off]) = writer.identity_setting(columns) {
                    line.push_str(&format!("{off};\n"));
                }
                self.output.write_all(line.as_bytes())?;
            }
        }
        self.output.flush()?;
        Ok(self.output)
    }
}

/// Writes a statement, and removes its rows from the list.
fn write_insert(line: &mut String, writer: Writer<'_>, columns: &[usize], rows: &mut Vec<String>) {
    line.push_str(&writer.insert_into(columns, ""));
    line.push('\n');
    line.push_str(&rows.join(",\n"));
    line.push_str(";\n");
    rows.clear();
}

/// Returns the text of a value in CSV and TSV.
fn field(value: &Value) -> Option<String> {
    (!value.is_null()).then(|| value.to_string())
}

fn write_line<'a>(line: &mut String, delimiter: u8, fields: impl Iterator<Item = Option<&'a str>>) {
    for (index, field) in fields.enumerate() {
        if index > 0 {
            line.push(char::from(delimiter));
        }
        write_field(line, delimiter, field);
    }
    line.push('\n');
}

fn write_cell(line: &mut String, text: &str) {
    line.push(' ');
    let text = text.replace("\r\n", "\n");
    for character in text.chars() {
        match character {
            '\n' | '\r' => line.push_str("<br>"),
            '|' | '<' | '\\' => line.extend(['\\', character]),
            _ => line.push(character),
        }
    }
    line.push_str(" |");
}

/// Writes a value as JSON.
fn json(value: &Value) -> String {
    let is_json = |text: &str| serde_json::from_str::<IgnoredAny>(text).is_ok();
    let text = value.to_string();
    match value {
        Value::Null => "null".to_owned(),
        Value::Bool(_) | Value::Integer(_) => text,
        // The special numbers are no JSON.
        Value::Decimal(_) | Value::Float(_) | Value::Double(_) | Value::Json(_)
            if is_json(&text) =>
        {
            text
        }
        Value::Array(elements) => {
            let elements: Vec<String> = elements.iter().map(json).collect();
            format!("[{}]", elements.join(", "))
        }
        _ => json_text(text),
    }
}

fn json_text(text: String) -> String {
    serde_json::Value::String(text).to_string()
}

/// Adds a number to each name that already exists.
fn unique<'a>(names: impl Iterator<Item = &'a str>) -> Vec<String> {
    let mut used = HashSet::new();
    let unique = names.map(|name| {
        let numbers = (2..).map(|number| format!("{name}_{number}"));
        let mut names = std::iter::once(name.to_owned()).chain(numbers);
        // The list of names has no end.
        let name = names.find(|name| !used.contains(name)).unwrap_or_default();
        used.insert(name.clone());
        name
    });
    unique.collect()
}

/// All functions block until the file is complete, so call them outside the main
/// thread.
impl Session {
    /// Writes all rows of a statement into a file, and returns their number.
    ///
    /// The function reads the rows in parts, so the result can be larger than
    /// the memory. It writes another file in the same folder, and replaces the
    /// file at the end. An old file stays the same after an error or a
    /// cancellation. `on_progress` receives the number of rows until now.
    ///
    /// # Errors
    ///
    /// Returns [`Error::File`] if the system cannot write the file. Returns
    /// [`Error::NotPossible`] if the statement changes something, or if it has
    /// no result or several results. See [`Self::run`] for the other errors.
    pub fn export(
        &self,
        statement: &Statement,
        format: &Format,
        path: &Path,
        control: &Control,
        on_progress: &mut dyn FnMut(u64),
    ) -> Result<u64, Error> {
        self.export_from(Origin::User, statement, format, path, control, on_progress)
    }

    fn export_from(
        &self,
        origin: Origin,
        statement: &Statement,
        format: &Format,
        path: &Path,
        control: &Control,
        on_progress: &mut dyn FnMut(u64),
    ) -> Result<u64, Error> {
        if statement.access == Access::Write {
            return Err(Error::NotPossible(
                "Only the result of a statement that reads can go into a file.".to_owned(),
            ));
        }
        let failed = |error: io::Error| file_error(path, error);
        let (target, output) = create(path).map_err(failed)?;
        let mut state = ExportState {
            format,
            output: Some(output),
            exporter: None,
            failure: None,
        };
        let mut rest: Option<Cursor> = None;
        loop {
            let on_event = &mut |event| state.receive(event);
            let outcome = match rest.take() {
                None => self.run_from(origin, statement, BATCH_ROWS, control, on_event),
                Some(cursor) => cursor.more(BATCH_ROWS, control, on_event),
            };
            let outcome = outcome.map_err(|error| match error {
                // The cancellation closed the result during the pause.
                Error::ResultClosed if control.is_canceled() => Error::Canceled,
                error => error,
            })?;
            if let Some(failure) = state.failure.take() {
                return Err(match failure {
                    Failure::Output(error) => failed(error),
                    Failure::SecondResult => Error::NotPossible(
                        "The statement has more than one result. Choose one statement with one \
                         result."
                            .to_owned(),
                    ),
                });
            }
            on_progress(state.exporter.as_ref().map_or(0, Exporter::count));
            rest = outcome.rest;
            if rest.is_none() {
                break;
            }
        }
        let Some(exporter) = state.exporter else {
            return Err(Error::NotPossible(
                "The statement has no result, so there is nothing to write.".to_owned(),
            ));
        };
        let count = exporter.count();
        let file = complete(exporter).map_err(failed)?;
        // The last moment for a cancellation.
        if control.is_canceled() {
            return Err(Error::Canceled);
        }
        file.persist(&target).map_err(|error| failed(error.error))?;
        Ok(count)
    }

    /// Writes the rows of a table into a file. The filter and the order of the
    /// query apply, but the size of a page does not. See [`Self::export`].
    ///
    /// # Errors
    ///
    /// See [`Self::export`] and [`Self::table_page`].
    pub fn export_table(
        &self,
        table: &TableStructure,
        query: &TableQuery,
        format: &Format,
        path: &Path,
        control: &Control,
        on_progress: &mut dyn FnMut(u64),
    ) -> Result<u64, Error> {
        let statement = Statement::read(all_rows(self.engine(), table, query)?);
        self.export_from(Origin::App, &statement, format, path, control, on_progress)
    }
}

/// Writes rows that the caller already has into a file, and returns their
/// number. An old file stays the same after an error.
///
/// # Errors
///
/// Returns [`Error::File`] if the system cannot write the file.
pub fn export_rows(
    columns: &[Column],
    rows: &[Row],
    format: &Format,
    path: &Path,
) -> Result<u64, Error> {
    let write = || {
        let (target, output) = create(path)?;
        let mut exporter = Exporter::new(format, columns, output)?;
        exporter.write(rows)?;
        let count = exporter.count();
        complete(exporter)?.persist(target)?;
        Ok(count)
    };
    write().map_err(|error: io::Error| file_error(path, error))
}

type Output = BufWriter<tempfile::NamedTempFile>;

/// Creates a temporary file in the folder of the final file. Returns the path
/// that the file replaces at the end.
fn create(path: &Path) -> io::Result<(PathBuf, Output)> {
    // The new file replaces the target of a symbolic link, not the link.
    let target = fs::canonicalize(path).unwrap_or_else(|_| path.to_owned());
    let folder = target
        .parent()
        .filter(|folder| !folder.as_os_str().is_empty());
    let file = tempfile::Builder::new()
        .prefix(".yorozu-")
        .permissions(Permissions::from_mode(FILE_MODE))
        .tempfile_in(folder.unwrap_or(Path::new(".")))?;
    Ok((target, BufWriter::new(file)))
}

/// Writes the end of a file, and waits for the disk.
fn complete(exporter: Exporter<Output>) -> io::Result<tempfile::NamedTempFile> {
    let output = exporter.finish()?;
    let file = output.into_inner().map_err(|error| error.into_error())?;
    flush(file.as_file())?;
    Ok(file)
}

/// Writes the events of a statement. An event cannot return an error, so the
/// state keeps the first one.
struct ExportState<'a> {
    format: &'a Format,
    /// The file before the first result.
    output: Option<Output>,
    exporter: Option<Exporter<Output>>,
    failure: Option<Failure>,
}

enum Failure {
    Output(io::Error),
    SecondResult,
}

impl ExportState<'_> {
    fn receive(&mut self, event: Event) {
        if self.failure.is_some() {
            return;
        }
        let result = match event {
            Event::Columns(columns) => match self.output.take() {
                Some(output) => Exporter::new(self.format, &columns, output)
                    .map(|exporter| self.exporter = Some(exporter)),
                None => {
                    self.failure = Some(Failure::SecondResult);
                    return;
                }
            },
            Event::Rows(rows) => match &mut self.exporter {
                Some(exporter) => exporter.write(&rows),
                None => Ok(()),
            },
            _ => Ok(()),
        };
        self.failure = result.err().map(Failure::Output);
    }
}
