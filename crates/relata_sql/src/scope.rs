//! Finds the tables that a position in a statement can use.

use std::ops::Range;

use crate::{TokenKind, code::Code};

/// A table in a statement.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TableReference {
    /// The names before the table, such as the database and the schema, without
    /// quotation marks.
    pub qualifiers: Vec<String>,
    /// The name without quotation marks. A query in parentheses has an empty name.
    pub name: String,
    /// The other name that the statement gives to the table.
    pub alias: Option<String>,
    /// The columns that the statement shows, for a query in parentheses or in a
    /// `WITH` clause. The list omits the columns of `*`. `None` stands for a table
    /// of the database.
    pub columns: Option<Vec<String>>,
}

impl TableReference {
    /// Returns the name that a column of the table can have before the period.
    #[must_use]
    pub fn visible_name(&self) -> &str {
        self.alias.as_deref().unwrap_or(&self.name)
    }

    /// Reports whether the names before a column refer to the table.
    pub(crate) fn matches(&self, qualifiers: &[String]) -> bool {
        let Some((name, outer)) = qualifiers.split_last() else {
            return true;
        };
        self.visible_name().eq_ignore_ascii_case(name)
            && (outer.is_empty()
                || self.alias.is_none()
                    && outer.len() <= self.qualifiers.len()
                    && outer
                        .iter()
                        .rev()
                        .zip(self.qualifiers.iter().rev())
                        .all(|(a, b)| a.eq_ignore_ascii_case(b)))
    }
}

/// The words before the name of a table.
pub(crate) const BEFORE_TABLE: [&str; 8] = [
    "FROM",
    "JOIN",
    "INTO",
    "UPDATE",
    "TABLE",
    "REFERENCES",
    "STRAIGHT_JOIN",
    "APPLY",
];
/// The words between one of [`BEFORE_TABLE`] and the name.
pub(crate) const TABLE_OPTIONS: [&str; 7] = [
    "ONLY",
    "LATERAL",
    "IF",
    "NOT",
    "EXISTS",
    "IGNORE",
    "LOW_PRIORITY",
];
/// The words that can follow a missing name, and that some dialects do not reserve.
const NOT_NAMES: [&str; 14] = [
    "SET", "VALUES", "LEFT", "RIGHT", "FULL", "INNER", "CROSS", "NATURAL", "OUTER", "OFFSET",
    "WINDOW", "WITH", "FOR", "LIMIT",
];
/// The words that start another query in the same parentheses.
const QUERY_STARTS: [&str; 8] = [
    "SELECT",
    "UNION",
    "INTERSECT",
    "EXCEPT",
    "INSERT",
    "UPDATE",
    "DELETE",
    "MERGE",
];

/// The tables at a position.
pub(crate) struct Scope {
    pub tables: Vec<TableReference>,
    pub common_tables: Vec<TableReference>,
}

/// Finds the tables for the position before the token at the index. The query
/// around the position comes first, and the outer queries follow.
pub(crate) fn scope_at(code: &Code, index: usize) -> Scope {
    let mut scope = Scope {
        tables: Vec::new(),
        common_tables: Vec::new(),
    };
    let mut position = index;
    let mut is_visible = true;
    loop {
        let open = enclosing_parenthesis(code, position);
        let region = open.map_or(0..code.len(), |open| {
            let end = code.after_parentheses(open);
            let is_closed = code.is_operator(end - 1, ")") && end - 1 > open;
            open + 1..end - usize::from(is_closed)
        });
        scope
            .common_tables
            .extend(common_tables(code, &region, index));
        if is_visible {
            let query = query_around(code, &region, position);
            scope.tables.extend(tables_in(code, query));
        }
        let Some(open) = open else {
            break;
        };
        // A query in "FROM" or "WITH" does not see the tables around it.
        let before = open.checked_sub(1);
        is_visible &= !before.is_some_and(|before| {
            code.is_any(before, &["FROM", "JOIN", "AS", "MATERIALIZED"])
                && code.is_any(open + 1, &["SELECT", "WITH"])
        });
        position = open;
    }
    for table in &mut scope.tables {
        let common = scope.common_tables.iter().find(|common| {
            table.qualifiers.is_empty() && common.name.eq_ignore_ascii_case(&table.name)
        });
        if let Some(common) = common.filter(|_| table.columns.is_none()) {
            table.columns.clone_from(&common.columns);
        }
    }
    scope
}

/// Returns the index of the parenthesis that is open before the index.
pub(crate) fn enclosing_parenthesis(code: &Code, index: usize) -> Option<usize> {
    let mut closed = 0_usize;
    (0..index).rev().find(|&index| {
        if code.is_operator(index, ")") {
            closed += 1;
        } else if code.is_operator(index, "(") {
            if closed == 0 {
                return true;
            }
            closed -= 1;
        }
        false
    })
}

/// Returns the part of the region that belongs to the query at the index. `UNION`
/// divides a region into several queries.
pub(crate) fn query_around(code: &Code, region: &Range<usize>, index: usize) -> Range<usize> {
    let Some(&depth) = code.depths.get(region.start) else {
        return region.clone();
    };
    let starts = |&next: &usize| {
        code.depths[next] == depth
            && code.is_any(next, &QUERY_STARTS)
            && !(next > 0 && code.is_any(next - 1, &["FOR", "KEY", "DO", "ON"]))
    };
    let start = (region.start..index.min(region.end)).rev().find(starts);
    let end = (index.max(region.start)..region.end).find(starts);
    start.unwrap_or(region.start)..end.unwrap_or(region.end)
}

/// Lists the tables of a query, without the tables of the queries inside it.
fn tables_in(code: &Code, query: Range<usize>) -> Vec<TableReference> {
    let mut tables = Vec::new();
    let Some(&depth) = code.depths.get(query.start) else {
        return tables;
    };
    let mut is_in_from = false;
    for index in query.clone() {
        if code.depths[index] != depth {
            continue;
        }
        let is_table = code.is_any(index, &BEFORE_TABLE)
            // "IS DISTINCT FROM" compares two values.
            && !(index > 0 && code.is_any(index - 1, &["DISTINCT", "FOR", "KEY", "DO", "ON"]))
            || code.is(index, "USING") && !code.is_operator(index + 1, "(")
            || code.is(index, "ON") && code.is(query.start, "CREATE")
            || is_in_from && code.is_operator(index, ",");
        if code.is_any(index, &["FROM", "USING"]) {
            is_in_from = is_table;
        } else if code.is_any(
            index,
            &["WHERE", "GROUP", "ORDER", "HAVING", "SET", "LIMIT"],
        ) {
            is_in_from = false;
        }
        if is_table {
            tables.extend(table_at(code, index + 1, query.end));
        }
    }
    tables
}

/// Reads the tables whose text starts at the index.
fn table_at(code: &Code, mut index: usize, end: usize) -> Vec<TableReference> {
    while code.is_any(index, &TABLE_OPTIONS) {
        index += 1;
    }
    let mut table = TableReference {
        qualifiers: Vec::new(),
        name: String::new(),
        alias: None,
        columns: None,
    };
    if code.is_operator(index, "(") {
        let after = code.after_parentheses(index);
        let inside = index + 1..after.saturating_sub(1).max(index + 1);
        if !code.is_any(index + 1, &["SELECT", "WITH", "VALUES"]) {
            // "FROM (a JOIN b ON c)" has no name for the result.
            let mut tables = table_at(code, index + 1, inside.end);
            tables.extend(tables_in(code, inside));
            return tables;
        }
        table.columns = Some(output_columns(code, inside));
        index = after;
    } else {
        let mut names = Vec::new();
        while index < end && is_name(code, index) {
            names.push(name_at(code, index));
            index += 1;
            if !code.is_operator(index, ".") {
                break;
            }
            index += 1;
        }
        let Some(name) = names.pop() else {
            return Vec::new();
        };
        table.name = name;
        table.qualifiers = names;
        // A function gives a table too, as in "generate_series(1, 2) AS a".
        if code.is_operator(index, "(") {
            index = code.after_parentheses(index);
        }
    }
    let has_as = code.is(index, "AS");
    let alias = index + usize::from(has_as);
    let is_alias = if has_as {
        is_name(code, alias)
    } else {
        matches!(
            code.kind(alias),
            Some(TokenKind::Identifier | TokenKind::QuotedIdentifier)
        )
    };
    if alias < end && is_alias {
        table.alias = Some(name_at(code, alias));
        if code.is_operator(alias + 1, "(") {
            table.columns = Some(names_in_parentheses(code, alias + 1));
        }
    }
    vec![table]
}

/// Lists the tables of the `WITH` clause at the start of the region. A query sees
/// only the tables before it, unless the clause is recursive.
fn common_tables(code: &Code, region: &Range<usize>, position: usize) -> Vec<TableReference> {
    let mut tables = Vec::new();
    // "INSERT INTO t WITH a AS (…) SELECT" has the clause in the middle.
    let depth = code.depths.get(region.start).copied().unwrap_or(0);
    let Some(with) = region
        .clone()
        .find(|&index| code.depths[index] == depth && code.is(index, "WITH"))
    else {
        return tables;
    };
    let is_recursive = code.is(with + 1, "RECURSIVE");
    let mut index = with + 1 + usize::from(is_recursive);
    while index < region.end && is_name(code, index) {
        let name = name_at(code, index);
        index += 1;
        let mut columns = None;
        if code.is_operator(index, "(") {
            columns = Some(names_in_parentheses(code, index));
            index = code.after_parentheses(index);
        }
        while code.is_any(index, &["AS", "NOT", "MATERIALIZED"]) {
            index += 1;
        }
        if !code.is_operator(index, "(") {
            break;
        }
        let after = code.after_parentheses(index);
        if after <= position || is_recursive {
            let inside = index + 1..after.saturating_sub(1).max(index + 1);
            tables.push(TableReference {
                qualifiers: Vec::new(),
                name,
                alias: None,
                columns: columns.or_else(|| Some(output_columns(code, inside))),
            });
        }
        index = after + 1;
        if !code.is_operator(after, ",") {
            break;
        }
    }
    tables
}

/// Lists the names of the columns that a query returns, if the text shows them.
fn output_columns(code: &Code, query: Range<usize>) -> Vec<String> {
    let Some(select) = code.find(query.clone(), &["SELECT", "RETURNING"]) else {
        return Vec::new();
    };
    let ends = [
        "FROM",
        "UNION",
        "INTERSECT",
        "EXCEPT",
        "WHERE",
        "ORDER",
        "LIMIT",
        "INTO",
    ];
    let end = code.find(select..query.end, &ends).unwrap_or(query.end);
    let depth = code.depths[select];
    let is_item_end =
        |index: usize| index == end || code.depths[index] == depth && code.is_operator(index, ",");
    (select + 1..=end)
        .filter(|&index| is_item_end(index) && index > select + 1)
        .map(|index| index - 1)
        .filter(|&last| {
            // The last word is a name after a period, "AS", or a value.
            is_name(code, last)
                && !code.is(last, "END")
                && !["-", "+", "*", "/", "="].contains(&code.word(last - 1))
        })
        .map(|last| name_at(code, last))
        .collect()
}

fn names_in_parentheses(code: &Code, open: usize) -> Vec<String> {
    let inside = open + 1..code.after_parentheses(open);
    let names = inside.filter(|&index| {
        is_name(code, index)
            && (code.is_operator(index - 1, "(") || code.is_operator(index - 1, ","))
    });
    names.map(|index| name_at(code, index)).collect()
}

/// Reports whether the token can be the name of a table or column.
pub(crate) fn is_name(code: &Code, index: usize) -> bool {
    match code.kind(index) {
        Some(TokenKind::Identifier | TokenKind::QuotedIdentifier) => true,
        Some(TokenKind::Keyword) => {
            !code.dialect.is_reserved(code.word(index)) && !code.is_any(index, &NOT_NAMES)
        }
        _ => false,
    }
}

pub(crate) fn name_at(code: &Code, index: usize) -> String {
    code.dialect.unquote_identifier(code.word(index))
}
