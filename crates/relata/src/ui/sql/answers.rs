//! What a server answered to the statements of an editor.

use std::{sync::Arc, time::Duration};

use gpui_kit::{AppContext as _, Context, Entity, SharedString, Window};
use relata_core::{Column, Cursor, Error, Event, Kind, Notice, Row, ServerError, Statement, Value};
use relata_sql::{Dialect, StatementKind, classify};

use super::SqlTab;
use crate::{
    format,
    ui::{
        exchange::read_only_menu,
        grid::{Grid, GridColumn, GridRow},
    },
};

/// The part of a statement that identifies it in the list.
const EXCERPT_LENGTH: usize = 120;

/// The rows of a statement.
pub(super) struct Answer {
    /// The beginning of the statement.
    pub statement: SharedString,
    pub source: Statement,
    pub columns: Arc<[Column]>,
    pub grid: Entity<Grid>,
    pub count: usize,
    pub elapsed: Duration,
    /// The open result on the server, if it has more rows.
    pub rest: Option<Cursor>,
    pub is_reading: bool,
    /// Why the server returns no more rows.
    pub problem: Option<SharedString>,
}

/// The importance of a message.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Tone {
    Good,
    Plain,
    Warning,
    Bad,
}

/// A line in the list of the messages.
#[derive(Clone, Debug)]
pub(super) struct LogLine {
    pub tone: Tone,
    pub title: SharedString,
    /// The statement, or more information about the title.
    pub detail: SharedString,
    pub elapsed: Option<Duration>,
    /// The position of an error in the script, in bytes.
    pub position: Option<usize>,
    /// A long text in the font for code, such as a plan.
    pub text: Option<SharedString>,
}

/// The rows of one result. A statement can have more than one result.
#[derive(Debug, Default)]
pub(super) struct Table {
    /// The columns, or `None` for more rows of an earlier result.
    pub columns: Option<Arc<[Column]>>,
    pub rows: Vec<Row>,
}

/// The events of a statement.
#[derive(Debug, Default)]
pub(super) struct Collected {
    pub tables: Vec<Table>,
    pub affected: Vec<u64>,
    pub notices: Vec<Notice>,
}

impl Collected {
    pub fn add(&mut self, event: Event) {
        match event {
            Event::Columns(columns) => self.tables.push(Table {
                columns: Some(columns),
                rows: Vec::new(),
            }),
            Event::Rows(rows) => match self.tables.last_mut() {
                Some(table) => table.rows.extend(rows),
                None => self.tables.push(Table {
                    columns: None,
                    rows,
                }),
            },
            Event::Affected(count) => self.affected.push(count),
            Event::Notice(notice) => self.notices.push(notice),
            // The cursor of the outcome tells the same.
            Event::Truncated => {}
        }
    }

    /// Returns the number of rows for the history.
    pub fn row_count(&self) -> Option<u64> {
        let returned: usize = self.tables.iter().map(|table| table.rows.len()).sum();
        if self.tables.is_empty() {
            (!self.affected.is_empty()).then(|| self.affected.iter().sum())
        } else {
            Some(returned as u64)
        }
    }

    /// Describes the effect of a statement without rows.
    pub fn effect(&self, dialect: Dialect, statement: &str) -> String {
        let count: u64 = self.affected.iter().sum();
        if classify(dialect, statement) != StatementKind::Write && count == 0 {
            "Done".to_owned()
        } else {
            format!("{} changed", format::count(count as usize, "row"))
        }
    }
}

impl LogLine {
    pub fn new(tone: Tone, title: impl Into<SharedString>) -> Self {
        Self {
            tone,
            title: title.into(),
            detail: SharedString::default(),
            elapsed: None,
            position: None,
            text: None,
        }
    }

    pub fn detail(mut self, detail: impl Into<SharedString>) -> Self {
        self.detail = detail.into();
        self
    }

    pub fn elapsed(mut self, elapsed: Duration) -> Self {
        self.elapsed = Some(elapsed);
        self
    }

    pub fn of_notice(notice: &Notice) -> Self {
        let tone = if notice.is_warning {
            Tone::Warning
        } else {
            Tone::Plain
        };
        Self::new(tone, notice.text.clone())
    }

    /// Describes an error. `start` is the position of the statement in the
    /// script.
    pub fn of_error(error: &Error, statement: &str, start: usize) -> Self {
        let position = match error {
            Error::Server(error) => position(error, statement).map(|offset| start + offset),
            _ => None,
        };
        Self {
            position,
            ..Self::new(Tone::Bad, error.to_string()).detail(excerpt(statement))
        }
    }
}

/// Returns the byte of the statement at which the server found an error.
fn position(error: &ServerError, statement: &str) -> Option<usize> {
    if let Some(position) = error.position {
        let byte = statement.char_indices().nth(position);
        return Some(byte.map_or(statement.len(), |(byte, _)| byte));
    }
    // Without a line break, the line tells nothing.
    let line = error.line.filter(|_| statement.contains('\n'))?;
    let start = statement
        .split_inclusive('\n')
        .take(line)
        .map(str::len)
        .sum();
    Some(start)
}

/// Returns the kind of a column. SQLite does not know the type of an
/// expression, so its values decide.
fn kind_of(column: &Column, index: usize, rows: &[Row]) -> Kind {
    let mut values = rows
        .iter()
        .map(|row| &row[index])
        .filter(|value| !matches!(value, Value::Null))
        .peekable();
    let has_numbers = values.peek().is_some()
        && values.all(|value| matches!(value, Value::Integer(_) | Value::Double(_)));
    if column.kind == Kind::Other && has_numbers {
        Kind::Double
    } else {
        column.kind
    }
}

/// Returns the beginning of a statement in one line.
pub(super) fn excerpt(statement: &str) -> String {
    let mut excerpt = String::new();
    for word in statement.split_whitespace() {
        if excerpt.len() + word.len() > EXCERPT_LENGTH {
            excerpt.push('…');
            break;
        }
        if !excerpt.is_empty() {
            excerpt.push(' ');
        }
        excerpt.push_str(word);
    }
    excerpt
}

impl Answer {
    pub fn new(
        source: Statement,
        columns: Arc<[Column]>,
        rows: Vec<Row>,
        elapsed: Duration,
        window: &mut Window,
        cx: &mut Context<SqlTab>,
    ) -> Self {
        let shown = columns
            .iter()
            .enumerate()
            .map(|(index, column)| GridColumn {
                kind: kind_of(column, index, &rows),
                ..GridColumn::of_result(column)
            })
            .collect();
        let count = rows.len();
        let grid = cx.new(|cx| {
            let mut grid = Grid::new("Result", window, cx);
            let rows = rows.into_iter().map(GridRow::new).collect();
            grid.set_content(shown, rows, false, cx);
            grid.set_menu(read_only_menu(cx.weak_entity()), cx);
            grid
        });
        Self {
            statement: excerpt(&source.text).into(),
            source,
            columns,
            grid,
            count,
            elapsed,
            rest: None,
            is_reading: false,
            problem: None,
        }
    }

    pub fn add(&mut self, rows: Vec<Row>, cx: &mut Context<SqlTab>) {
        self.count += rows.len();
        self.grid.update(cx, |grid, cx| {
            grid.add_rows(rows.into_iter().map(GridRow::new), cx);
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn error(position: Option<usize>, line: Option<usize>) -> Error {
        Error::Server(ServerError {
            code: String::new(),
            message: "no".to_owned(),
            detail: None,
            position,
            line,
        })
    }

    #[test]
    fn an_error_has_a_position_in_the_script() {
        let at = |position, line, statement| {
            LogLine::of_error(&error(position, line), statement, 10).position
        };
        assert_eq!(at(Some(2), None, "あいう"), Some(16));
        assert_eq!(at(Some(9), None, "SELECT"), Some(16));
        assert_eq!(at(None, Some(1), "SELECT 1,\nx"), Some(20));
        assert_eq!(at(None, Some(0), "SELECT x"), None);
        assert_eq!(at(None, None, "SELECT x"), None);
    }

    #[test]
    fn an_excerpt_has_one_line() {
        assert_eq!(excerpt("SELECT 1,\n    2"), "SELECT 1, 2");
        assert!(excerpt(&"word ".repeat(100)).ends_with("word…"));
    }

    #[test]
    fn a_statement_without_rows_has_an_effect() {
        let mut collected = Collected::default();
        collected.add(Event::Affected(2));
        let effect = |collected: &Collected, sql| collected.effect(Dialect::Sqlite, sql);
        assert_eq!(effect(&collected, "UPDATE t SET a = 1"), "2 rows changed");
        assert_eq!(collected.row_count(), Some(2));
        let none = Collected::default();
        assert_eq!(effect(&none, "DELETE FROM t WHERE a = 1"), "0 rows changed");
        assert_eq!(effect(&none, "CREATE TABLE t (a)"), "Done");
        assert_eq!(none.row_count(), None);
    }
}
