//! The connection to a SQLite file.

use std::{fmt, ops::ControlFlow, path::Path, sync::Arc, thread, time::Duration};

use rusqlite::{
    Batch, OpenFlags, Statement, fallible_iterator::FallibleIterator as _, types::ValueRef,
};
use secrecy::SecretString;
use tokio_util::sync::CancellationToken;

use crate::{
    Access, Column, Engine, Error, Kind, ServerError, ServerInfo, Target, Value,
    connection::Connector,
    link::{Link, Sink, Work},
};

/// The number of steps of a statement between two checks for a cancellation. A
/// check follows after less than a millisecond.
const STEPS_PER_CHECK: i32 = 10_000;
/// The time that a statement waits for the lock of another process.
const BUSY_LIMIT: Duration = Duration::from_secs(5);
/// The time between two attempts to get the lock.
const BUSY_PAUSE: Duration = Duration::from_millis(10);
/// The indentation of a step below another step in a plan.
const PLAN_INDENT: &str = "  ";

/// An open SQLite file.
pub(crate) struct SqliteLink {
    connection: rusqlite::Connection,
}

impl fmt::Debug for SqliteLink {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.debug_struct("SqliteLink").finish_non_exhaustive()
    }
}

impl Link for SqliteLink {
    const ENGINE: Engine = Engine::Sqlite;
    // A setting protects the file, so no transaction of Yorozu is necessary.
    const GUARDS_OPEN_TRANSACTION: bool = true;

    async fn connect(
        connector: &Arc<Connector>,
        _password: Option<&SecretString>,
        _token: &CancellationToken,
    ) -> Result<Self, Error> {
        let Target::Sqlite(file) = &connector.profile.target else {
            return Err(Error::Closed);
        };
        open(file).map_err(|error| {
            connector.unreachable(match convert(error, "") {
                Error::Server(error) => error.message,
                error => error.to_string(),
            })
        })
    }

    fn info(&self) -> ServerInfo {
        ServerInfo {
            product: "SQLite".to_owned(),
            version: rusqlite::version().to_owned(),
            database: Some("main".to_owned()),
        }
    }

    async fn run(
        &mut self,
        work: &Work<'_>,
        sink: &mut Sink<'_, '_>,
        token: &CancellationToken,
    ) -> Result<(), Error> {
        self.watch(token)
            .and_then(|()| {
                // SQLite then rejects every change of a file.
                self.connection
                    .pragma_update(None, "query_only", work.is_read_only)
            })
            .map_err(|error| convert(error, ""))?;
        let result = execute(&self.connection, work, sink).await;
        match result {
            Err(Error::Server(error)) if token.is_cancelled() && is_interrupted(&error) => {
                Err(Error::Canceled)
            }
            result => result,
        }
    }

    async fn explain(
        &mut self,
        work: &Work<'_>,
        token: &CancellationToken,
    ) -> Result<String, Error> {
        // SQLite calls no function for a plan. It would reject the plan of a change
        // together with the change.
        let text = format!("EXPLAIN QUERY PLAN {}", work.text);
        let answer = self.fetch(&Work::read(&text), token).await?;
        // Each step contains the number of the step above it.
        let mut depths = vec![(Value::Integer(0), 0)];
        let mut lines = Vec::new();
        for row in &answer.rows {
            let [id, parent, _, detail] = row.as_slice() else {
                continue;
            };
            let depth = depths
                .iter()
                .find(|(step, _)| step == parent)
                .map_or(0, |(_, depth)| *depth);
            depths.push((id.clone(), depth + 1));
            lines.push(format!("{}{detail}", PLAN_INDENT.repeat(depth)));
        }
        Ok(lines.join("\n"))
    }

    async fn ping(&mut self) -> Result<(), Error> {
        Ok(())
    }

    fn is_in_transaction(&self) -> bool {
        !self.connection.is_autocommit()
    }

    async fn close(self) {}
}

impl SqliteLink {
    /// Ends the next statement if the token is canceled.
    fn watch(&mut self, token: &CancellationToken) -> rusqlite::Result<()> {
        let is_canceled = {
            let token = token.clone();
            move || token.is_cancelled()
        };
        self.connection
            .progress_handler(STEPS_PER_CHECK, Some(is_canceled))?;
        let token = token.clone();
        self.connection.busy_handler(Some(move |attempts: i32| {
            let waited = BUSY_PAUSE * attempts.unsigned_abs();
            if waited >= BUSY_LIMIT || token.is_cancelled() {
                return false;
            }
            thread::sleep(BUSY_PAUSE);
            true
        }))
    }
}

/// Opens an existing file.
fn open(file: &Path) -> rusqlite::Result<SqliteLink> {
    let flags = OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_NO_MUTEX;
    let connection = rusqlite::Connection::open_with_flags(file, flags)?;
    // SQLite reads the file for the first time here.
    connection.query_row("SELECT count(*) FROM sqlite_schema", [], |_| Ok(()))?;
    Ok(SqliteLink { connection })
}

async fn execute(
    connection: &rusqlite::Connection,
    work: &Work<'_>,
    sink: &mut Sink<'_, '_>,
) -> Result<(), Error> {
    let failed = |error| convert(error, work.text);
    let mut batch = Batch::new(connection, work.text);
    let Some(mut statement) = batch.next().map_err(failed)? else {
        // The text contains only comments.
        return Ok(());
    };
    if !matches!(batch.next(), Ok(None)) {
        return Err(Error::NotPossible(
            "The text contains more than one statement. Run them one after the other.".to_owned(),
        ));
    }
    if statement.parameter_count() > 0 {
        return Err(Error::NotPossible(
            "The statement contains a placeholder such as “?” or “:name”. Replace it with a value."
                .to_owned(),
        ));
    }
    if work.is_read_only && !statement.readonly() {
        return Err(Error::Protected);
    }
    if statement.column_count() == 0 {
        statement.raw_execute().map_err(failed)?;
    } else if let ControlFlow::Break(()) = rows(&mut statement, work, sink).await? {
        return Ok(());
    }
    if changes_rows(work.text) && !statement.readonly() {
        sink.affected(connection.changes()).await;
    }
    Ok(())
}

/// Passes the rows to the sink. Returns whether the user needs no more rows.
async fn rows(
    statement: &mut Statement<'_>,
    work: &Work<'_>,
    sink: &mut Sink<'_, '_>,
) -> Result<ControlFlow<()>, Error> {
    let failed = |error| convert(error, work.text);
    let columns: Vec<Column> = statement
        .columns()
        .map(|column| {
            let type_name = column.decl_type().unwrap_or_default();
            Column {
                name: column.name().to_owned(),
                type_name: type_name.to_owned(),
                kind: kind(type_name),
            }
        })
        .collect();
    let kinds: Vec<Kind> = columns.iter().map(|column| column.kind).collect();
    sink.columns(columns).await;
    let mut needs_rows = true;
    let mut rows = statement.raw_query();
    while let Some(row) = rows.next().map_err(failed)? {
        if !needs_rows {
            continue;
        }
        let row = kinds
            .iter()
            .enumerate()
            .map(|(index, kind)| Ok(decode(row.get_ref(index)?, *kind)))
            .collect::<rusqlite::Result<_>>()
            .map_err(failed)?;
        if let ControlFlow::Break(()) = sink.row(row).await {
            if work.access == Access::Read {
                return Ok(ControlFlow::Break(()));
            }
            // The statement must reach its end to change all rows.
            needs_rows = false;
        }
    }
    Ok(ControlFlow::Continue(()))
}

/// Returns the kind of a column from its declaration. SQLite accepts every name
/// as a type, so this function follows the rules of SQLite for common names.
pub(crate) fn kind(type_name: &str) -> Kind {
    let name = type_name.to_ascii_uppercase();
    let has = |part: &&str| name.contains(part);
    if name.is_empty() {
        Kind::Other
    } else if ["BOOL"].iter().any(has) {
        Kind::Bool
    } else if ["INT"].iter().any(has) {
        Kind::Integer
    } else if ["CHAR", "CLOB", "TEXT", "UUID"].iter().any(has) {
        Kind::Text
    } else if ["BLOB"].iter().any(has) {
        Kind::Bytes
    } else if ["REAL", "FLOA", "DOUB"].iter().any(has) {
        Kind::Double
    } else if ["DEC", "NUMERIC", "MONEY"].iter().any(has) {
        Kind::Decimal
    } else if ["DATE", "TIME"].iter().any(has) {
        Kind::DateTime
    } else if ["JSON"].iter().any(has) {
        Kind::Json
    } else {
        Kind::Other
    }
}

/// Reads a value. The type in the file has priority over the declared kind.
fn decode(value: ValueRef<'_>, kind: Kind) -> Value {
    match value {
        ValueRef::Null => Value::Null,
        ValueRef::Integer(value @ 0..=1) if kind == Kind::Bool => Value::Bool(value == 1),
        ValueRef::Integer(value) => Value::Integer(value.into()),
        ValueRef::Real(value) => Value::Double(value),
        ValueRef::Blob(bytes) => Value::Bytes(bytes.to_vec()),
        ValueRef::Text(bytes) => match str::from_utf8(bytes) {
            Ok(text) if kind == Kind::DateTime => Value::DateTime(text.to_owned()),
            Ok(text) if kind == Kind::Json => Value::Json(text.to_owned()),
            Ok(text) => Value::Text(text.to_owned()),
            // SQLite does not check texts.
            Err(_) => Value::Bytes(bytes.to_vec()),
        },
    }
}

/// Returns whether the statement can change rows. SQLite returns the number of
/// the last such statement for all other statements.
fn changes_rows(text: &str) -> bool {
    let mut rest = text.trim_start();
    loop {
        let comment_end = if rest.starts_with("--") {
            rest.find('\n')
        } else if rest.starts_with("/*") {
            rest.find("*/").map(|end| end + 2)
        } else {
            break;
        };
        rest = comment_end.map_or("", |end| rest[end..].trim_start());
    }
    let word: String = rest
        .chars()
        .take_while(char::is_ascii_alphabetic)
        .collect::<String>()
        .to_ascii_uppercase();
    ["INSERT", "REPLACE", "UPDATE", "DELETE", "WITH"].contains(&word.as_str())
}

fn is_interrupted(error: &ServerError) -> bool {
    [rusqlite::ffi::SQLITE_INTERRUPT, rusqlite::ffi::SQLITE_BUSY]
        .iter()
        .any(|code| error.code == code.to_string())
}

fn convert(error: rusqlite::Error, text: &str) -> Error {
    let (code, message, position) = match error {
        rusqlite::Error::SqliteFailure(error, message) => (
            error.extended_code,
            message.unwrap_or_else(|| error.to_string()),
            None,
        ),
        rusqlite::Error::SqlInputError {
            error, msg, offset, ..
        } => {
            let position = usize::try_from(offset)
                .ok()
                .and_then(|offset| text.get(..offset))
                .map(|before| before.chars().count());
            (error.extended_code, msg, position)
        }
        error => return Error::NotPossible(error.to_string()),
    };
    Error::Server(ServerError {
        code: code.to_string(),
        message,
        position,
        ..ServerError::default()
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_declared_type_has_a_kind() {
        assert_eq!(kind("BIGINT UNSIGNED"), Kind::Integer);
        assert_eq!(kind("varchar(20)"), Kind::Text);
        assert_eq!(kind("decimal(10, 2)"), Kind::Decimal);
        assert_eq!(kind("TIMESTAMP"), Kind::DateTime);
        assert_eq!(kind("Boolean"), Kind::Bool);
        assert_eq!(kind(""), Kind::Other);
    }

    #[test]
    fn the_stored_type_has_priority() {
        assert_eq!(decode(ValueRef::Integer(1), Kind::Bool), Value::Bool(true));
        assert_eq!(decode(ValueRef::Integer(2), Kind::Bool), Value::Integer(2));
        let text = ValueRef::Text(b"none");
        assert_eq!(decode(text, Kind::Integer), Value::Text("none".to_owned()));
        let bytes = ValueRef::Text(&[0xff]);
        assert_eq!(decode(bytes, Kind::Text), Value::Bytes(vec![0xff]));
    }

    #[test]
    fn a_comment_does_not_hide_a_change() {
        assert!(changes_rows("-- a\n /* b */ update t SET a = 1"));
        assert!(!changes_rows("CREATE TABLE t (a)"));
        assert!(!changes_rows("-- update"));
    }
}
