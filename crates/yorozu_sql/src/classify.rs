//! Decides whether a statement changes data.

use crate::{
    Dialect, TokenKind,
    code::{Code, for_each_statement},
};

/// What a statement does. The order is from the least to the most serious kind.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum StatementKind {
    /// Reads data, or changes a setting of the session.
    Read,
    /// Starts or ends a transaction, or sets its options.
    Transaction,
    /// Can change data. The text does not show the effect, as in `CALL`.
    Unknown,
    /// Changes data, locks rows, or writes a file.
    Write,
    /// Changes the definition of an object, or a permission.
    Definition,
}

impl StatementKind {
    /// Reports whether the statement can change data or a definition.
    #[must_use]
    pub fn may_write(self) -> bool {
        self >= Self::Unknown
    }
}

/// The words that start a query.
const QUERIES: [&str; 4] = ["SELECT", "WITH", "VALUES", "TABLE"];
/// The words that start a statement that changes data.
const WRITES: [&str; 5] = ["INSERT", "UPDATE", "DELETE", "REPLACE", "MERGE"];
/// More words that start a statement that changes data, a file, or statistics.
const OTHER_WRITES: [&str; 10] = [
    "TRUNCATE", "LOAD", "IMPORT", "REFRESH", "VACUUM", "REINDEX", "CLUSTER", "OPTIMIZE", "REPAIR",
    "LOCK",
];
/// The words that start a statement that changes a definition or a permission.
const DEFINITIONS: [&str; 9] = [
    "CREATE", "ALTER", "DROP", "RENAME", "COMMENT", "GRANT", "REVOKE", "DENY", "REASSIGN",
];
/// The words that start a statement after which an object can have another name, or a table
/// no rows.
const NAME_CHANGES: [&str; 5] = ["CREATE", "ALTER", "DROP", "RENAME", "TRUNCATE"];
/// The reserved words of SQL Server among [`NAME_CHANGES`].
const SQL_SERVER_NAME_CHANGES: [&str; 4] = ["CREATE", "ALTER", "DROP", "TRUNCATE"];
/// The reserved words of SQL Server for a statement with an unclear effect.
const SQL_SERVER_UNKNOWN: [&str; 16] = [
    "EXEC",
    "EXECUTE",
    "BULK",
    "BACKUP",
    "RESTORE",
    "KILL",
    "SHUTDOWN",
    "DBCC",
    "RECONFIGURE",
    "WRITETEXT",
    "UPDATETEXT",
    "OPENROWSET",
    "OPENQUERY",
    "OPENDATASOURCE",
    "TRIGGER",
    "REVERT",
];
/// The words that start a statement of SQL Server without an effect of its own.
const SQL_SERVER_CONTROL: [&str; 15] = [
    "BEGIN",
    "IF",
    "WHILE",
    "DECLARE",
    "PRINT",
    "RETURN",
    "THROW",
    "RAISERROR",
    "GOTO",
    "OPEN",
    "FETCH",
    "CLOSE",
    "DEALLOCATE",
    "BREAK",
    "CONTINUE",
];
/// The options in the parentheses of `EXPLAIN` in PostgreSQL.
const EXPLAIN_OPTIONS: [&str; 13] = [
    "ANALYZE",
    "ANALYSE",
    "VERBOSE",
    "COSTS",
    "SETTINGS",
    "GENERIC_PLAN",
    "BUFFERS",
    "SERIALIZE",
    "WAL",
    "TIMING",
    "SUMMARY",
    "MEMORY",
    "FORMAT",
];
/// The functions that change data, a session of another user, or the server.
const WRITING_FUNCTIONS: [&str; 27] = [
    "nextval",
    "setval",
    "set_config",
    "pg_terminate_backend",
    "pg_cancel_backend",
    "pg_reload_conf",
    "pg_rotate_logfile",
    "pg_switch_wal",
    "pg_create_restore_point",
    "pg_promote",
    "pg_notify",
    "pg_drop_replication_slot",
    "pg_create_logical_replication_slot",
    "pg_create_physical_replication_slot",
    "pg_logical_slot_get_changes",
    "pg_replication_slot_advance",
    "pg_logical_emit_message",
    "pg_file_write",
    "lowrite",
    "dblink",
    "dblink_exec",
    "dblink_send_query",
    "load_extension",
    "writefile",
    "sys_exec",
    "sys_eval",
    "fts3_tokenizer",
];
/// The starts of the names of more functions that change data.
const WRITING_FUNCTION_PREFIXES: [&str; 2] = ["lo_", "pg_stat_reset"];
/// The pragmas of SQLite that read with an argument in parentheses.
const READING_PRAGMAS: [&str; 10] = [
    "table_info",
    "table_xinfo",
    "table_list",
    "index_list",
    "index_info",
    "index_xinfo",
    "foreign_key_list",
    "foreign_key_check",
    "integrity_check",
    "quick_check",
];
/// The pragmas of SQLite that write without an argument.
const WRITING_PRAGMAS: [&str; 3] = ["incremental_vacuum", "optimize", "wal_checkpoint"];
/// Parts of the settings that change other sessions, or that allow writing.
const SENSITIVE_SETTINGS: [&str; 4] = ["read_only", "global", "persist", "password"];

/// Decides what the text does. Text with several statements has the most serious
/// kind. Text without a statement is [`StatementKind::Unknown`].
///
/// The text does not show whether a function that a user created changes data. Run
/// the statement in a transaction that is read-only to stop such a function.
#[must_use]
pub fn classify(dialect: Dialect, text: &str) -> StatementKind {
    let mut most_serious = None;
    for_each_statement(dialect, text, |code| {
        most_serious = most_serious.max(Some(classify_from(code, 0)));
    });
    most_serious.unwrap_or(StatementKind::Unknown)
}

/// Decides whether the text can add, rename, or remove an object such as a table. An app then
/// reads the names in the database again.
///
/// `TRUNCATE` counts too, because an app can show the number of rows next to the name. The
/// function does not find a change in a procedure, and no table of `SELECT INTO`.
#[must_use]
pub fn changes_names(dialect: Dialect, text: &str) -> bool {
    let mut changes = false;
    for_each_statement(dialect, text, |code| {
        // SQL Server needs no separator between two statements, and has "IF" before one.
        let has_later_change =
            || (1..code.len()).any(|index| code.is_any(index, &SQL_SERVER_NAME_CHANGES));
        changes |=
            code.is_any(0, &NAME_CHANGES) || dialect == Dialect::SqlServer && has_later_change();
    });
    changes
}

/// Decides what the statement does that starts at the index.
fn classify_from(code: &Code, start: usize) -> StatementKind {
    use StatementKind::{Definition, Read, Transaction, Unknown, Write};
    // A query can start with parentheses.
    let first = (start..code.len())
        .find(|&index| !code.is_operator(index, "("))
        .unwrap_or(start);
    let is_sql_server = code.dialect == Dialect::SqlServer;
    let own = if code.is_any(first, &QUERIES) {
        Read
    } else if code.is_any(first, &WRITES) {
        Write
    } else if code.is_any(first, &DEFINITIONS) {
        Definition
    } else if code.is_any(first, &["EXPLAIN", "DESCRIBE", "DESC", "ANALYZE"]) && !is_sql_server {
        return classify_plan(code, first);
    } else if code.is_any(first, &OTHER_WRITES) {
        Write
    } else if is_transaction(code, first) {
        let is_plain = code
            .find(first..code.len(), &["WRITE", "PREPARED"])
            .is_none();
        if is_plain { Transaction } else { Unknown }
    } else if code.is(first, "SET") {
        let setting = classify_setting(code, first);
        let next = code.after_switches(first);
        if first < next && next < code.len() {
            return setting.max(classify_from(code, next));
        }
        setting
    } else if code.is(first, "PRAGMA") {
        return classify_pragma(code, first);
    } else if code.is(first, "COPY") {
        let to = code.find(first..code.len(), &["TO"]);
        if to.is_some_and(|to| code.is(to + 1, "STDOUT")) {
            Read
        } else {
            Write
        }
    } else if code.is_any(first, &["USE", "SHOW", "FETCH", "MOVE", "CLOSE"])
        || code.is(first, "DECLARE") && code.dialect == Dialect::Postgres
        || is_sql_server && code.is_any(first, &SQL_SERVER_CONTROL)
            // "BEGIN DIALOG" sends a message to another service.
            && !code.is_any(first + 1, &["DIALOG", "CONVERSATION"])
        || code.is(first, "WAITFOR") && code.is_any(first + 1, &["DELAY", "TIME"])
    {
        Read
    } else {
        Unknown
    };
    own.max(most_serious_inside(code, first))
}

/// Finds the most serious effect in the clauses of a statement.
fn most_serious_inside(code: &Code, first: usize) -> StatementKind {
    let kinds = (first + 1..code.len()).map(|index| classify_clause(code, index));
    kinds.max().unwrap_or(StatementKind::Read)
}

/// Decides what the clause does that starts at the index.
fn classify_clause(code: &Code, index: usize) -> StatementKind {
    use StatementKind::{Definition, Read, Transaction, Unknown, Write};
    let is_sql_server = code.dialect == Dialect::SqlServer;
    let is_name = matches!(
        code.kind(index),
        Some(TokenKind::Keyword | TokenKind::Identifier | TokenKind::QuotedIdentifier)
    );
    if !is_name {
        return Read;
    }
    if code.is_operator(index + 1, "(") && is_writing_function(code.word(index)) {
        return Write;
    }
    if code.is_any(index, &WRITES) && code.starts_statement(index) {
        return Write;
    }
    if code.is(index, "INTO") {
        // MySQL and "FETCH" of SQL Server store the values in variables.
        let is_variable = code.kind(index + 1) == Some(TokenKind::Parameter);
        return if is_variable { Read } else { Write };
    }
    let locks = code.is(index, "FOR")
        && (code.is_any(index + 1, &["UPDATE", "SHARE"])
            || code.is(index + 1, "KEY") && code.is(index + 2, "SHARE")
            || code.is(index + 1, "NO") && code.is(index + 2, "KEY"))
        || code.is(index, "LOCK") && code.is(index + 1, "IN");
    let takes_value = code.is(index, "NEXT") && code.is(index + 1, "VALUE");
    if locks || takes_value {
        return Write;
    }
    if !is_sql_server {
        return Read;
    }
    if code.is_any(index, &["TRUNCATE", "UPDLOCK", "XLOCK", "TABLOCKX"]) {
        Write
    } else if code.is_any(index, &DEFINITIONS[..3])
        || code.is_any(index, &["GRANT", "REVOKE", "DENY"])
    {
        Definition
    } else if code.is_any(index, &SQL_SERVER_UNKNOWN) {
        Unknown
    } else if is_transaction(code, index) {
        Transaction
    } else {
        Read
    }
}

fn is_writing_function(name: &str) -> bool {
    let name = name.trim_matches(['"', '`', '[', ']']).to_ascii_lowercase();
    WRITING_FUNCTIONS.contains(&name.as_str())
        || WRITING_FUNCTION_PREFIXES
            .iter()
            .any(|prefix| name.starts_with(prefix))
}

/// Reports whether a statement about a transaction starts at the index.
fn is_transaction(code: &Code, index: usize) -> bool {
    let next = index + 1;
    if code.dialect == Dialect::SqlServer {
        return code.is_any(index, &["COMMIT", "ROLLBACK", "SAVE"])
            || code.is_any(index, &["BEGIN", "SET"])
                && code.is_any(next, &["TRAN", "TRANSACTION", "DISTRIBUTED"]);
    }
    let is_set = code.is(index, "SET")
        && (code.is(next, "TRANSACTION")
            || code.is_any(next, &["SESSION", "LOCAL"])
                && code.find(next..code.len(), &["TRANSACTION"]).is_some());
    is_set
        || code.is_any(
            index,
            &["COMMIT", "ROLLBACK", "SAVEPOINT", "RELEASE", "END", "ABORT"],
        )
        || code.is(index, "BEGIN") && !code.is(next, "NOT")
        || code.is(index, "START") && code.is(next, "TRANSACTION")
}

/// Decides what `SET` does. Most settings change only the own session.
fn classify_setting(code: &Code, first: usize) -> StatementKind {
    let is_sensitive = (first + 1..code.len()).any(|index| {
        let word = code.word(index).to_ascii_lowercase();
        SENSITIVE_SETTINGS.iter().any(|part| word.contains(part))
            || code.is_any(index, &["WRITE", "IDENTITY_INSERT"])
            // MariaDB runs the statement in "SET STATEMENT max_statement_time=1 FOR DELETE".
            || code.is(first + 1, "STATEMENT")
    });
    if is_sensitive {
        StatementKind::Unknown
    } else {
        StatementKind::Read
    }
}

/// Decides what `EXPLAIN` does. The server runs the statement only for `ANALYZE`.
fn classify_plan(code: &Code, first: usize) -> StatementKind {
    let runs = |index| {
        code.is_any(index, &["ANALYZE", "ANALYSE"])
            && !code.is_any(index + 1, &["FALSE", "OFF"])
            && code.word(index + 1) != "0"
    };
    if code.is(first, "ANALYZE") {
        // MariaDB runs a statement after ANALYZE. Other statements write statistics.
        let mut inner = first + 1;
        if code.is(inner, "FORMAT") {
            inner += 3;
        }
        let is_statement = code.is_any(inner, &WRITES) || code.is_any(inner, &["SELECT", "WITH"]);
        return if code.dialect == Dialect::MySql && is_statement {
            classify_from(code, inner)
        } else {
            StatementKind::Write
        };
    }
    let mut inner = first + 1;
    let mut is_run = false;
    loop {
        if code.is_operator(inner, "(") && code.is_any(inner + 1, &EXPLAIN_OPTIONS) {
            let end = code.after_parentheses(inner);
            is_run |= (inner..end).any(runs);
            inner = end;
        } else if code.is(inner, "FORMAT") && code.is_operator(inner + 1, "=") {
            inner += 3;
        } else if code.is_any(
            inner,
            &["ANALYZE", "ANALYSE", "VERBOSE", "EXTENDED", "PARTITIONS"],
        ) {
            is_run |= runs(inner);
            inner += 1;
        } else {
            break;
        }
    }
    if is_run && code.dialect != Dialect::Sqlite {
        classify_from(code, inner)
    } else {
        StatementKind::Read
    }
}

/// Decides what `PRAGMA` does. A pragma with a value changes a setting, and some
/// settings change the file.
fn classify_pragma(code: &Code, first: usize) -> StatementKind {
    // The name of a database can come before the name of the pragma.
    let name = if code.is_operator(first + 2, ".") {
        first + 3
    } else {
        first + 1
    };
    let is_in = |names: &[&str]| code.is_any(name, names);
    if is_in(&WRITING_PRAGMAS) {
        StatementKind::Write
    } else if code.len() == name + 1 || is_in(&READING_PRAGMAS) && code.is_operator(name + 1, "(") {
        StatementKind::Read
    } else {
        StatementKind::Unknown
    }
}

#[cfg(test)]
#[path = "classify_tests.rs"]
mod tests;
