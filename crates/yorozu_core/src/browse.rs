//! Reads the rows of a table in pages.

use std::time::Duration;

use crate::{
    Column, ColumnDefinition, Control, DEFAULT_LIMIT, Engine, Error, Kind, Row, Session,
    TableStructure, Value,
};

/// The character that turns a wildcard of LIKE into a normal character. The
/// meaning of the backslash depends on the settings of MySQL.
const ESCAPE: char = '!';
/// The size of the largest value that marks the end of a page. MySQL sorts only
/// by the first 1024 bytes of a text.
const LONGEST_KEY: usize = 1000;

/// The order of a column.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum Direction {
    /// The smallest value is the first one.
    #[default]
    Ascending,
    /// The largest value is the first one.
    Descending,
}

/// The rows, their order, and the size of a page.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TableQuery {
    /// The rows.
    pub filter: Filter,
    /// The names of the columns that sort the rows. The primary key sorts the
    /// rows with the same values.
    pub order: Vec<(String, Direction)>,
    /// The number of rows of a page.
    pub page_size: usize,
}

impl Default for TableQuery {
    fn default() -> Self {
        Self {
            filter: Filter::default(),
            order: Vec::new(),
            page_size: DEFAULT_LIMIT,
        }
    }
}

/// A selection of rows. A row must meet all conditions.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Filter {
    /// The conditions for single columns.
    pub conditions: Vec<Condition>,
    /// A condition in SQL, without the word WHERE. It must be one expression. See
    /// [`yorozu_sql::check_expression`].
    pub sql: Option<String>,
}

/// A condition for a column.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Condition {
    /// The name of the column.
    pub column: String,
    /// The condition.
    pub test: Test,
}

/// A test of a value.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Test {
    /// Compares with a value. Only `Equal` and `NotEqual` support
    /// [`Value::Null`]. `NotEqual` does not find the rows with NULL otherwise.
    Compare(Comparison, Value),
    /// The text contains another text. The collation of the column decides
    /// whether the case matters. PostgreSQL and SQLite ignore the case.
    Contains(String),
    /// The text starts with another text.
    StartsWith(String),
    /// The text ends with another text.
    EndsWith(String),
    /// The value is NULL.
    IsNull,
    /// The value is not NULL.
    IsNotNull,
}

/// A comparison of two values.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Comparison {
    /// `=`
    Equal,
    /// `<>`
    NotEqual,
    /// `<`
    Less,
    /// `<=`
    LessOrEqual,
    /// `>`
    Greater,
    /// `>=`
    GreaterOrEqual,
}

impl Comparison {
    /// Returns the operator in SQL.
    pub fn operator(self) -> &'static str {
        match self {
            Self::Equal => "=",
            Self::NotEqual => "<>",
            Self::Less => "<",
            Self::LessOrEqual => "<=",
            Self::Greater => ">",
            Self::GreaterOrEqual => ">=",
        }
    }
}

/// The start of a page. It is valid for the same table, the same filter, and
/// the same order.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Position {
    /// The number of rows before the page.
    offset: u64,
    /// The values of the last row before the page, in the order of the columns
    /// that sort the rows. New and deleted rows do not move such a position.
    after: Option<Vec<Value>>,
}

/// A part of the rows of a table.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Page {
    /// The columns in the order of the table.
    pub columns: Vec<Column>,
    /// The rows.
    pub rows: Vec<Row>,
    /// The start of the next page, or `None` if this page is the last one.
    pub next: Option<Position>,
    /// The time that the server and the network needed.
    pub elapsed: Duration,
    /// The statement of this page.
    pub statement: String,
}

/// All functions block until the server answers, so call them outside the main
/// thread.
impl Session {
    /// Reads a page of the rows. The first page has no position.
    ///
    /// The primary key finds the start of the next page. The server then does
    /// not read the rows before the page again. The server skips the rows
    /// before the page if the table has no primary key.
    ///
    /// # Errors
    ///
    /// Returns an error if a column does not exist, if the server rejects the
    /// filter, or if `control` canceled the operation.
    pub fn table_page(
        &self,
        table: &TableStructure,
        query: &TableQuery,
        position: Option<&Position>,
        control: &Control,
    ) -> Result<Page, Error> {
        let reader = Reader {
            engine: self.engine(),
            table,
        };
        let keys = reader.keys(&query.order)?;
        let statement = reader.page(query, &keys, position)?;
        let (mut answer, elapsed) = self.read(statement.clone(), control)?;
        let has_more = answer.rows.len() > query.page_size;
        answer.rows.truncate(query.page_size);
        let next = answer.rows.last().filter(|_| has_more).map(|last| {
            let offset = position.map_or(0, |position| position.offset);
            Position {
                offset: offset + answer.rows.len() as u64,
                after: reader.after(&keys, last),
            }
        });
        Ok(Page {
            columns: answer.columns,
            rows: answer.rows,
            next,
            elapsed,
            statement,
        })
    }

    /// Counts the rows that meet the conditions. The function can need much
    /// time for a large table. [`Relation::estimated_rows`] is available at
    /// once.
    ///
    /// [`Relation::estimated_rows`]: crate::Relation::estimated_rows
    ///
    /// # Errors
    ///
    /// See [`Self::table_page`].
    pub fn count_rows(
        &self,
        table: &TableStructure,
        filter: &Filter,
        control: &Control,
    ) -> Result<u64, Error> {
        let reader = Reader {
            engine: self.engine(),
            table,
        };
        let count = match reader.engine {
            Engine::SqlServer => "COUNT_BIG(*)",
            _ => "COUNT(*)",
        };
        let statement = format!(
            "SELECT {count} FROM {}{}",
            reader.engine.quote_table(&table.name),
            reader.condition(filter, None)?
        );
        let (answer, _) = self.read(statement, control)?;
        match answer.rows.first().and_then(|row| row.first()) {
            Some(Value::Integer(count)) => Ok(u64::try_from(*count).unwrap_or(0)),
            _ => Ok(0),
        }
    }
}

/// Writes the statement that reads all rows of a query. The size of a page does
/// not matter.
pub(crate) fn all_rows(
    engine: Engine,
    table: &TableStructure,
    query: &TableQuery,
) -> Result<String, Error> {
    let reader = Reader { engine, table };
    let columns = table.columns.iter();
    let columns: Vec<String> = columns.map(|column| engine.quote(&column.name)).collect();
    Ok(format!(
        "SELECT {} FROM {}{}{}",
        columns.join(", "),
        engine.quote_table(&table.name),
        reader.condition(&query.filter, None)?,
        reader.order(&reader.keys(&query.order)?)
    ))
}

/// A column that sorts the rows.
struct Key<'a> {
    column: &'a ColumnDefinition,
    /// The position of the column in a row.
    index: usize,
    direction: Direction,
}

/// Writes the statements for a table.
struct Reader<'a> {
    engine: Engine,
    table: &'a TableStructure,
}

impl<'a> Reader<'a> {
    fn column(&self, name: &str) -> Result<(usize, &'a ColumnDefinition), Error> {
        self.table
            .columns
            .iter()
            .enumerate()
            .find(|(_, column)| column.name == name)
            .ok_or_else(|| {
                Error::NotPossible(format!(
                    "The table {} has no column {name}. Read the structure of the table again.",
                    self.table.name
                ))
            })
    }

    /// Returns the columns that sort the rows. The primary key makes the order
    /// of two rows certain.
    fn keys(&self, order: &[(String, Direction)]) -> Result<Vec<Key<'a>>, Error> {
        let primary = self.table.primary_key.iter().filter(|name| {
            let is_sorted = order.iter().any(|(column, _)| column == *name);
            !is_sorted
        });
        order
            .iter()
            .map(|(name, direction)| (name, *direction))
            .chain(primary.map(|name| (name, Direction::Ascending)))
            .map(|(name, direction)| {
                let (index, column) = self.column(name)?;
                Ok(Key {
                    column,
                    index,
                    direction,
                })
            })
            .collect()
    }

    fn page(
        &self,
        query: &TableQuery,
        keys: &[Key<'_>],
        position: Option<&Position>,
    ) -> Result<String, Error> {
        let columns: Vec<String> = self
            .table
            .columns
            .iter()
            .map(|column| self.engine.quote(&column.name))
            .collect();
        let after = position
            .and_then(|position| position.after.as_ref())
            .map(|values| self.rest(keys, values));
        let offset = match (&after, position) {
            (None, Some(position)) => position.offset,
            _ => 0,
        };
        let condition = self.condition(&query.filter, after)?;
        // One more row shows whether the table has a next page.
        let count = query.page_size.saturating_add(1);
        let mut order = self.order(keys);
        if self.engine == Engine::SqlServer && order.is_empty() {
            // SQL Server needs an order for the limit.
            " ORDER BY (SELECT NULL)".clone_into(&mut order);
        }
        let limit = match self.engine {
            Engine::SqlServer => format!(" OFFSET {offset} ROWS FETCH NEXT {count} ROWS ONLY"),
            _ if offset > 0 => format!(" LIMIT {count} OFFSET {offset}"),
            _ => format!(" LIMIT {count}"),
        };
        Ok(format!(
            "SELECT {} FROM {}{condition}{order}{limit}",
            columns.join(", "),
            self.engine.quote_table(&self.table.name),
        ))
    }

    /// Returns the ORDER BY clause, or an empty text without keys.
    fn order(&self, keys: &[Key<'_>]) -> String {
        if keys.is_empty() {
            return String::new();
        }
        let order: Vec<String> = keys
            .iter()
            .map(|key| {
                let direction = match key.direction {
                    Direction::Ascending => "",
                    Direction::Descending => " DESC",
                };
                format!("{}{direction}", self.engine.quote(&key.column.name))
            })
            .collect();
        format!(" ORDER BY {}", order.join(", "))
    }

    /// Returns the WHERE clause, or an empty text without conditions.
    fn condition(&self, filter: &Filter, after: Option<String>) -> Result<String, Error> {
        let mut parts = filter
            .conditions
            .iter()
            .map(|condition| self.test(condition))
            .collect::<Result<Vec<_>, _>>()?;
        if let Some(sql) = filter.sql.as_deref().filter(|sql| !sql.trim().is_empty()) {
            yorozu_sql::check_expression(self.engine.dialect(), sql)
                .map_err(|error| Error::NotPossible(error.to_string()))?;
            // The condition can end with a comment.
            parts.push(format!("({sql}\n)"));
        }
        parts.extend(after);
        if parts.is_empty() {
            return Ok(String::new());
        }
        Ok(format!(" WHERE {}", parts.join(" AND ")))
    }

    fn test(&self, condition: &Condition) -> Result<String, Error> {
        let (_, column) = self.column(&condition.column)?;
        let name = self.engine.quote(&column.name);
        Ok(match &condition.test {
            Test::IsNull | Test::Compare(Comparison::Equal, Value::Null) => {
                format!("{name} IS NULL")
            }
            Test::IsNotNull | Test::Compare(Comparison::NotEqual, Value::Null) => {
                format!("{name} IS NOT NULL")
            }
            Test::Compare(comparison, value) => {
                let has_comparison =
                    !matches!(column.type_name.as_str(), "json" | "xml" | "text" | "ntext")
                        || self.engine == Engine::MySql;
                let name = if has_comparison {
                    name
                } else {
                    self.as_text(&name)
                };
                format!(
                    "{name} {} {}",
                    comparison.operator(),
                    self.engine.literal(value)
                )
            }
            Test::Contains(text) => self.like(column, &format!("%{}%", self.escape(text))),
            Test::StartsWith(text) => self.like(column, &format!("{}%", self.escape(text))),
            Test::EndsWith(text) => self.like(column, &format!("%{}", self.escape(text))),
        })
    }

    fn escape(&self, text: &str) -> String {
        let mut escaped = String::with_capacity(text.len());
        for character in text.chars() {
            let is_wildcard = matches!(character, '%' | '_' | ESCAPE)
                || (character == '[' && self.engine == Engine::SqlServer);
            if is_wildcard {
                escaped.push(ESCAPE);
            }
            escaped.push(character);
        }
        escaped
    }

    fn like(&self, column: &ColumnDefinition, pattern: &str) -> String {
        let name = self.engine.quote(&column.name);
        let name = match self.engine {
            Engine::PostgreSql if column.kind != Kind::Text => self.as_text(&name),
            Engine::SqlServer => self.as_text(&name),
            // MySQL and SQLite convert every value.
            _ => name,
        };
        let operator = match self.engine {
            Engine::PostgreSql => "ILIKE",
            _ => "LIKE",
        };
        format!(
            "{name} {operator} {} ESCAPE '{ESCAPE}'",
            self.engine.text(pattern)
        )
    }

    fn as_text(&self, expression: &str) -> String {
        let type_name = match self.engine {
            Engine::SqlServer => "nvarchar(max)",
            _ => "text",
        };
        format!("CAST({expression} AS {type_name})")
    }

    /// Returns the values that identify the end of a page. Returns `None` if
    /// a comparison with these values can skip or repeat rows.
    fn after(&self, keys: &[Key<'_>], row: &Row) -> Option<Vec<Value>> {
        if self.table.primary_key.is_empty() {
            return None;
        }
        keys.iter()
            .map(|key| {
                let value = row.get(key.index)?;
                let size = match value {
                    Value::Text(text) | Value::Json(text) => text.len(),
                    Value::Bytes(bytes) => bytes.len(),
                    _ => 0,
                };
                (size <= LONGEST_KEY && self.is_comparable(key.column)).then(|| value.clone())
            })
            .collect()
    }

    /// Returns whether a comparison with a literal has the same order as ORDER
    /// BY.
    fn is_comparable(&self, column: &ColumnDefinition) -> bool {
        let name = column.type_name.to_ascii_lowercase();
        let starts_with = |types: &[&str]| types.iter().any(|item| name.starts_with(item));
        match self.engine {
            // MySQL sorts these types by an internal number.
            Engine::MySql => !starts_with(&["enum", "set", "json"]),
            // A literal is a Unicode text. Its order differs from the order of
            // these types.
            Engine::SqlServer => !starts_with(&["char", "varchar", "sql_variant"]),
            Engine::PostgreSql | Engine::Sqlite => true,
        }
    }

    /// Returns the condition for the rows after a row with these values.
    fn rest(&self, keys: &[Key<'_>], values: &[Value]) -> String {
        let mut same = Vec::new();
        let mut parts = Vec::new();
        for (key, value) in keys.iter().zip(values) {
            let name = self.engine.quote(&key.column.name);
            if let Some(later) = self.later(key, value) {
                let mut part = same.clone();
                part.push(later);
                parts.push(match part.as_slice() {
                    [single] => single.clone(),
                    part => format!("({})", part.join(" AND ")),
                });
            }
            same.push(if value.is_null() {
                format!("{name} IS NULL")
            } else {
                format!("{name} = {}", self.engine.literal(value))
            });
        }
        let rest = match parts.as_slice() {
            // The row was the last one that is possible.
            [] => "1 = 0".to_owned(),
            [single] => single.clone(),
            parts => format!("({})", parts.join(" OR ")),
        };
        // This condition lets the server use an index for the first column.
        match (keys.first(), values.first()) {
            (Some(key), Some(value))
                if parts.len() > 1 && !value.is_null() && !self.has_nulls_later(key) =>
            {
                let operator = match key.direction {
                    Direction::Ascending => ">=",
                    Direction::Descending => "<=",
                };
                let name = self.engine.quote(&key.column.name);
                format!(
                    "{name} {operator} {} AND {rest}",
                    self.engine.literal(value)
                )
            }
            _ => rest,
        }
    }

    /// Returns whether NULL follows all other values of the column.
    fn has_nulls_later(&self, key: &Key<'_>) -> bool {
        // NULL is the largest value in PostgreSQL, and the smallest one in the
        // other databases.
        let is_last = match self.engine {
            Engine::PostgreSql => key.direction == Direction::Ascending,
            _ => key.direction == Direction::Descending,
        };
        key.column.is_nullable && is_last
    }

    /// Returns the condition for the values after a value. Returns `None` if
    /// there are none.
    fn later(&self, key: &Key<'_>, value: &Value) -> Option<String> {
        let name = self.engine.quote(&key.column.name);
        let has_nulls_later = self.has_nulls_later(key);
        if value.is_null() {
            return (!has_nulls_later).then(|| format!("{name} IS NOT NULL"));
        }
        let operator = match key.direction {
            Direction::Ascending => ">",
            Direction::Descending => "<",
        };
        let later = format!("{name} {operator} {}", self.engine.literal(value));
        Some(if has_nulls_later {
            format!("({later} OR {name} IS NULL)")
        } else {
            later
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{RelationKind, TableName};

    fn table() -> TableStructure {
        let column = |name: &str, type_name: &str, kind, is_nullable| ColumnDefinition {
            name: name.to_owned(),
            type_name: type_name.to_owned(),
            kind,
            is_nullable,
            default: None,
            generated: None,
            is_auto_increment: false,
            comment: None,
        };
        TableStructure {
            name: TableName {
                schema: "s".to_owned(),
                name: "t".to_owned(),
            },
            kind: RelationKind::Table,
            comment: None,
            columns: vec![
                column("id", "int", Kind::Integer, false),
                column("a", "int", Kind::Integer, true),
                column("size", "enum('b','a')", Kind::Text, false),
            ],
            primary_key: vec!["id".to_owned()],
            indexes: Vec::new(),
            foreign_keys: Vec::new(),
            referenced_by: Vec::new(),
            distant_references: Vec::new(),
            triggers: Vec::new(),
            has_conflict_rules: false,
        }
    }

    /// Returns the condition for the rows after a row with these values in the
    /// columns `a` and `id`.
    fn rest(engine: Engine, direction: Direction, a: Value) -> String {
        let table = table();
        let reader = Reader {
            engine,
            table: &table,
        };
        let keys = reader.keys(&[("a".to_owned(), direction)]).unwrap();
        reader
            .rest(&keys, &[a, Value::Integer(7)])
            .replace(['`', '"'], "")
    }

    #[test]
    fn a_page_starts_after_the_last_row() {
        let five = || Value::Integer(5);
        assert_eq!(
            rest(Engine::MySql, Direction::Ascending, five()),
            "a >= 5 AND (a > 5 OR (a = 5 AND id > 7))"
        );
        assert_eq!(
            rest(Engine::MySql, Direction::Descending, five()),
            "((a < 5 OR a IS NULL) OR (a = 5 AND id > 7))"
        );
        assert_eq!(
            rest(Engine::PostgreSql, Direction::Ascending, five()),
            "((a > 5 OR a IS NULL) OR (a = 5 AND id > 7))"
        );
        assert_eq!(
            rest(Engine::PostgreSql, Direction::Descending, five()),
            "a <= 5 AND (a < 5 OR (a = 5 AND id > 7))"
        );
    }

    #[test]
    fn a_page_can_start_after_a_missing_value() {
        assert_eq!(
            rest(Engine::MySql, Direction::Ascending, Value::Null),
            "(a IS NOT NULL OR (a IS NULL AND id > 7))"
        );
        assert_eq!(
            rest(Engine::MySql, Direction::Descending, Value::Null),
            "(a IS NULL AND id > 7)"
        );
    }

    #[test]
    fn an_order_without_a_comparison_has_no_key() {
        let table = table();
        let reader = Reader {
            engine: Engine::MySql,
            table: &table,
        };
        let row = vec![Value::Integer(1), Value::Null, Value::Text("b".to_owned())];
        let keys = reader.keys(&[]).unwrap();
        assert_eq!(reader.after(&keys, &row), Some(vec![Value::Integer(1)]));
        let order = [("size".to_owned(), Direction::Ascending)];
        let keys = reader.keys(&order).unwrap();
        assert_eq!(reader.after(&keys, &row), None);
    }

    #[test]
    fn a_wildcard_in_a_text_has_no_effect() {
        let table = table();
        let reader = |engine| Reader {
            engine,
            table: &table,
        };
        let condition = Condition {
            column: "a".to_owned(),
            test: Test::Contains("50%[!".to_owned()),
        };
        assert_eq!(
            reader(Engine::PostgreSql).test(&condition).unwrap(),
            "CAST(\"a\" AS text) ILIKE '%50!%[!!%' ESCAPE '!'"
        );
        assert_eq!(
            reader(Engine::SqlServer).test(&condition).unwrap(),
            "CAST([a] AS nvarchar(max)) LIKE N'%50!%![!!%' ESCAPE '!'"
        );
    }

    #[test]
    fn a_comment_cannot_hide_the_rest_of_the_statement() {
        let table = table();
        let reader = Reader {
            engine: Engine::MySql,
            table: &table,
        };
        let filter = Filter {
            sql: Some("a = 1 -- one".to_owned()),
            ..Filter::default()
        };
        assert_eq!(
            reader
                .condition(&filter, Some("id > 1".to_owned()))
                .unwrap(),
            " WHERE (a = 1 -- one\n) AND id > 1"
        );
    }

    #[test]
    fn a_condition_cannot_leave_its_parentheses() {
        let table = table();
        for engine in [
            Engine::MySql,
            Engine::PostgreSql,
            Engine::Sqlite,
            Engine::SqlServer,
        ] {
            for sql in [
                "1=1); DELETE FROM t; --",
                "1=1) DELETE FROM t WHERE (1=1",
                "a = 'b",
            ] {
                let query = TableQuery {
                    filter: Filter {
                        sql: Some(sql.to_owned()),
                        ..Filter::default()
                    },
                    ..TableQuery::default()
                };
                let result = all_rows(engine, &table, &query);
                assert!(matches!(result, Err(Error::NotPossible(_))), "{result:?}");
            }
        }
    }

    #[test]
    fn an_unknown_column_is_an_error() {
        let table = table();
        let reader = Reader {
            engine: Engine::MySql,
            table: &table,
        };
        let order = [("b".to_owned(), Direction::Ascending)];
        assert!(matches!(reader.keys(&order), Err(Error::NotPossible(_))));
    }
}
