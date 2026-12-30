//! Finds statements that can remove or change much more than the user wants.

use std::ops::Range;

use crate::{
    Dialect, TokenKind,
    code::{Code, for_each_statement},
    condition::is_always_true,
};

/// Why a statement is dangerous.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum DangerKind {
    /// An `UPDATE` or `DELETE` has no `WHERE` clause.
    MissingWhere,
    /// The `WHERE` clause of an `UPDATE` or `DELETE` matches every row.
    AlwaysTrueWhere,
    /// The statement removes an object, such as a table.
    Drop,
    /// The statement removes a column with its values.
    DropColumn,
    /// The statement removes all rows of a table or partition.
    Truncate,
}

/// A dangerous part of a statement.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Danger {
    /// Why the part is dangerous.
    pub kind: DangerKind,
    /// The position of the word that causes the danger, in bytes.
    pub range: Range<usize>,
    /// An explanation for the user, in one or two sentences.
    pub reason: String,
}

/// The words between `UPDATE` or `DELETE` and the name of the table.
const TABLE_MODIFIERS: [&str; 10] = [
    "FROM",
    "ONLY",
    "LOW_PRIORITY",
    "QUICK",
    "IGNORE",
    "OR",
    "ROLLBACK",
    "ABORT",
    "FAIL",
    "REPLACE",
];
/// The words that end the condition of a `WHERE` clause.
const AFTER_CONDITION: [&str; 5] = ["ORDER", "LIMIT", "RETURNING", "OPTION", "OFFSET"];
/// The words that start the next statement in SQL Server without a separator.
const NEXT_STATEMENTS: [&str; 24] = [
    "SELECT",
    "INSERT",
    "UPDATE",
    "DELETE",
    "MERGE",
    "WITH",
    "TRUNCATE",
    "CREATE",
    "ALTER",
    "DROP",
    "EXEC",
    "EXECUTE",
    "DECLARE",
    "IF",
    "ELSE",
    "WHILE",
    "BEGIN",
    "END",
    "COMMIT",
    "ROLLBACK",
    "PRINT",
    "RETURN",
    "THROW",
    "RAISERROR",
];
/// The words after `DROP` in `ALTER TABLE` that remove no data.
const DROPS_WITHOUT_DATA: [&str; 13] = [
    "CONSTRAINT",
    "INDEX",
    "KEY",
    "PRIMARY",
    "FOREIGN",
    "CHECK",
    "DEFAULT",
    "NOT",
    "EXPRESSION",
    "IDENTITY",
    "PERIOD",
    "SYSTEM",
    "STATISTICS",
];

/// Lists the dangerous parts of the text in the order of their positions.
///
/// The body of a procedure and a statement after `EXPLAIN` do not run, so they
/// cause no danger.
#[must_use]
pub fn find_dangers(dialect: Dialect, text: &str) -> Vec<Danger> {
    let mut dangers: Vec<Danger> = Vec::new();
    for_each_statement(dialect, text, |code| {
        for index in 0..code.len() {
            let danger = danger_at(code, index);
            dangers.extend(danger.filter(|danger| !dangers.contains(danger)));
        }
    });
    dangers.sort_by_key(|danger| danger.range.start);
    dangers
}

fn danger_at(code: &Code, index: usize) -> Option<Danger> {
    let words = ["UPDATE", "DELETE", "DROP", "TRUNCATE"];
    if !code.is_any(index, &words) || !runs(code, index) {
        return None;
    }
    let (kind, reason) = if code.is_any(index, &["UPDATE", "DELETE"]) {
        if !code.starts_statement(index) || code.is(index + 1, "STATISTICS") {
            return None;
        }
        unlimited_change(code, index)?
    } else if code.is(0, "ALTER") && index > 0 && !starts_after_alter(code, index) {
        dropped_part(code, index)?
    } else if !code.starts_statement(index) {
        return None;
    } else if code.is(index, "DROP") {
        dropped_object(code, index)
    } else {
        let name = object_name(code, index + 1 + usize::from(code.is(index + 1, "TABLE")));
        let reason = format!(
            "TRUNCATE removes all rows of {}.",
            or_else(&name, "the table")
        );
        (DangerKind::Truncate, reason)
    };
    Some(Danger {
        kind,
        range: code.tokens[index].range.clone(),
        reason,
    })
}

/// Reports whether the server runs the word at the index as a part of a statement.
fn runs(code: &Code, index: usize) -> bool {
    if code.is_any(0, &["EXPLAIN", "DESCRIBE", "DESC"]) {
        return (1..index).any(|index| {
            code.is_any(index, &["ANALYZE", "ANALYSE"])
                && !code.is_any(index + 1, &["FALSE", "OFF"])
        });
    }
    let defines = code.is(0, "CREATE")
        || code.dialect == Dialect::SqlServer
            && code.is(0, "ALTER")
            && code.is_any(1, &["PROCEDURE", "PROC", "FUNCTION", "TRIGGER"]);
    !defines
}

/// Reports whether a `DROP` or `TRUNCATE` after `ALTER` is the next statement. SQL
/// Server needs no separator between the two statements.
fn starts_after_alter(code: &Code, index: usize) -> bool {
    code.dialect == Dialect::SqlServer
        && code.is_any(index + 1, &["TABLE", "DATABASE", "SCHEMA", "VIEW"])
}

/// Checks the `WHERE` clause of the `UPDATE` or `DELETE` at the index.
fn unlimited_change(code: &Code, index: usize) -> Option<(DangerKind, String)> {
    let depth = code.depths[index];
    let is_sql_server = code.dialect == Dialect::SqlServer;
    // The number of open "CASE" expressions. Their "ELSE" and "END" end no statement.
    let mut cases = 0_usize;
    let end = (index + 1..code.len())
        .find(|&next| {
            cases += usize::from(code.is(next, "CASE"));
            if cases > 0 {
                cases -= usize::from(code.is(next, "END"));
                return false;
            }
            code.depths[next] < depth
                || is_sql_server
                    && code.depths[next] == depth
                    && code.is_any(next, &NEXT_STATEMENTS)
                    // "WITH (TABLOCK)" is a hint.
                    && !code.is_operator(next + 1, "(")
        })
        .unwrap_or(code.len());
    let verb = code.word(index).to_ascii_uppercase();
    let change = if verb == "UPDATE" {
        "changes"
    } else {
        "removes"
    };
    let name = changed_table(code, index);
    let rows = format!("{change} every row of {}", or_else(&name, "the table"));
    let Some(clause) = code.find(index..end, &["WHERE"]) else {
        let reason = format!("{verb} has no WHERE clause. The statement {rows}.");
        return Some((DangerKind::MissingWhere, reason));
    };
    let condition_end = (clause + 1..end)
        .find(|&next| code.depths[next] == depth && code.is_any(next, &AFTER_CONDITION))
        .unwrap_or(end);
    is_always_true(code, clause + 1..condition_end).then(|| {
        let reason = format!("The WHERE clause of {verb} is always true. The statement {rows}.");
        (DangerKind::AlwaysTrueWhere, reason)
    })
}

/// Returns the name of the table that an `UPDATE` or `DELETE` changes.
fn changed_table(code: &Code, index: usize) -> String {
    let mut next = index + 1;
    loop {
        if code.is(next, "TOP") && code.is_operator(next + 1, "(") {
            next = code.after_parentheses(next + 1);
        } else if code.is_any(next, &TABLE_MODIFIERS) {
            next += 1;
        } else {
            return object_name(code, next);
        }
    }
}

/// Explains a `DROP` that starts a statement.
fn dropped_object(code: &Code, index: usize) -> (DangerKind, String) {
    let mut name = index + 1;
    let mut object = Vec::new();
    // "DROP MATERIALIZED VIEW" and "DROP FOREIGN TABLE" have two words.
    while code.kind(name + 1).is_some()
        && !code.is(name, "IF")
        && !code.is_operator(name + 1, ".")
        && !code.is_operator(name + 1, ",")
        && object.len() < 2
        && code.dialect.is_keyword(code.word(name))
    {
        object.push(code.word(name).to_ascii_uppercase());
        name += 1;
    }
    if code.is(name, "IF") {
        name += 2;
    }
    let object = object.join(" ");
    let name = object_name(code, name);
    let content = match object.as_str() {
        "TABLE" | "FOREIGN TABLE" => " and all of its rows",
        "DATABASE" | "SCHEMA" => " and all of its content",
        _ => "",
    };
    let target = [object.to_lowercase().as_str(), name.as_str()].join(" ");
    let target = or_else(target.trim(), "object").to_owned();
    let reason = format!("DROP removes the {target}{content}.");
    (DangerKind::Drop, reason)
}

/// Explains a `DROP` or `TRUNCATE` inside `ALTER`.
fn dropped_part(code: &Code, index: usize) -> Option<(DangerKind, String)> {
    let next = index + 1;
    if !code.is(1, "TABLE") && !code.is(2, "TABLE") || code.depths[index] > 0 {
        return None;
    }
    if code.is(next, "PARTITION") {
        let name = object_name(code, next + 1);
        let partition = format!("the partition {name}");
        return Some(if code.is(index, "DROP") {
            let reason = format!("DROP removes {} and all of its rows.", partition.trim());
            (DangerKind::Drop, reason)
        } else {
            let reason = format!("TRUNCATE removes all rows of {}.", partition.trim());
            (DangerKind::Truncate, reason)
        });
    }
    // "DROP a" removes a constraint in SQL Server, and a column in other dialects.
    let is_column = code.is(next, "COLUMN")
        || code.dialect != Dialect::SqlServer && !code.is_any(next, &DROPS_WITHOUT_DATA);
    if !code.is(index, "DROP") || !is_column {
        return None;
    }
    let mut name = next + usize::from(code.is(next, "COLUMN"));
    if code.is(name, "IF") {
        name += 2;
    }
    let column = object_name(code, name);
    let target = format!("the column {column}");
    let reason = format!("DROP removes {} and all of its values.", target.trim());
    Some((DangerKind::DropColumn, reason))
}

/// Returns the name at the index with its qualifiers, as in the text.
fn object_name(code: &Code, index: usize) -> String {
    let is_name = |index| {
        let kind = code.kind(index);
        matches!(
            kind,
            Some(TokenKind::Identifier | TokenKind::QuotedIdentifier | TokenKind::Parameter)
        ) || kind == Some(TokenKind::Keyword) && !code.dialect.is_reserved(code.word(index))
    };
    let mut name = String::new();
    let mut next = index;
    while is_name(next) {
        name.push_str(code.word(next));
        if !code.is_operator(next + 1, ".") && !code.is_operator(next + 1, "..") {
            break;
        }
        name.push_str(code.word(next + 1));
        next += 2;
    }
    name
}

fn or_else<'a>(name: &'a str, other: &'a str) -> &'a str {
    if name.is_empty() { other } else { name }
}

#[cfg(test)]
#[path = "danger_tests.rs"]
mod tests;
