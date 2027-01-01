//! Writes the statements that change the rows of a table.

use crate::{ColumnDefinition, Engine, Kind, TableStructure, Value, value::write_hex};

/// The name of the column that numbers the rows of [`Writer::select`].
const NUMBER: &str = "yorozu_row";
/// The types of MySQL whose bytes have a comparison.
const MYSQL_BYTES: [&str; 6] = [
    "blob",
    "tinyblob",
    "mediumblob",
    "longblob",
    "binary",
    "varbinary",
];
/// The types of SQL Server whose bytes have a comparison.
const SQL_SERVER_BYTES: [&str; 3] = ["binary", "varbinary", "timestamp"];

/// The values of a row by the positions of their columns.
pub(crate) type Cells<'a> = Vec<(usize, &'a Value)>;

/// Writes the statements for the rows of one table. A position counts the
/// columns of [`TableStructure::columns`].
#[derive(Clone, Copy, Debug)]
pub(crate) struct Writer<'a> {
    pub engine: Engine,
    pub table: &'a TableStructure,
}

impl<'a> Writer<'a> {
    fn name(&self) -> String {
        self.engine.quote_table(&self.table.name)
    }

    fn column(&self, index: usize) -> String {
        self.engine.quote(&self.table.columns[index].name)
    }

    /// Returns the addition to `INSERT` and `UPDATE` that stops a statement
    /// instead of a rule of the table that deletes another row.
    ///
    /// Only a table with such rules needs the addition, because the addition also
    /// replaces the rules in the statements of the triggers.
    fn stops_at_conflict(&self) -> &'static str {
        if self.table.has_conflict_rules {
            " OR ABORT"
        } else {
            ""
        }
    }

    fn columns(&self, indexes: impl IntoIterator<Item = usize>) -> String {
        let names: Vec<String> = indexes
            .into_iter()
            .map(|index| self.column(index))
            .collect();
        names.join(", ")
    }

    /// Returns whether the values of a column come only from the database.
    pub fn is_generated(&self, column: &ColumnDefinition) -> bool {
        column.generated.is_some()
            || (self.engine == Engine::SqlServer && column.type_name == "timestamp")
    }

    /// Returns the positions of the columns that accept a value.
    pub fn stored(&self) -> impl Iterator<Item = usize> + use<'a> {
        let writer = *self;
        let columns = self.table.columns.iter().enumerate();
        columns
            .filter(move |(_, column)| !writer.is_generated(column))
            .map(|(index, _)| index)
    }

    /// Returns the values of a complete row that a statement can write.
    pub fn stored_cells<'b>(&self, row: &'b [Value]) -> Cells<'b> {
        self.stored().map(|index| (index, &row[index])).collect()
    }

    /// Writes the statement that adds a row. The database chooses the values of
    /// the other columns.
    pub fn insert(&self, cells: &Cells<'_>) -> String {
        self.insert_row(cells, "")
    }

    fn insert_row(&self, cells: &Cells<'_>, output: &str) -> String {
        if cells.is_empty() {
            let values = match self.engine {
                Engine::MySql => "() VALUES ()",
                _ => "DEFAULT VALUES",
            };
            let option = self.stops_at_conflict();
            return format!("INSERT{option} INTO {}{output} {values}", self.name());
        }
        let columns: Vec<usize> = cells.iter().map(|(index, _)| *index).collect();
        let row = self.tuple(cells.iter().map(|(_, value)| *value));
        self.insert_tuples(&columns, &[row], output)
    }

    /// Writes the statement that adds a row and returns the values of these
    /// columns. Returns `None` if the database cannot return them.
    pub fn insert_returning(&self, cells: &Cells<'_>, wanted: &[usize]) -> Option<String> {
        let names = self.columns(wanted.iter().copied());
        match self.engine {
            Engine::MySql => None,
            Engine::PostgreSql | Engine::Sqlite => {
                Some(format!("{} RETURNING {names}", self.insert(cells)))
            }
            Engine::SqlServer if self.has_identity(cells.iter().map(|(index, _)| *index)) => None,
            Engine::SqlServer => {
                // Only this form works for a table with triggers.
                let (types, values): (Vec<String>, Vec<String>) = wanted
                    .iter()
                    .map(|index| {
                        let name = self.column(*index);
                        let type_name = &self.table.columns[*index].type_name;
                        (format!("{name} {type_name}"), format!("INSERTED.{name}"))
                    })
                    .unzip();
                let output = format!(" OUTPUT {} INTO @added", values.join(", "));
                Some(format!(
                    "DECLARE @added TABLE ({}); {}; SELECT {names} FROM @added",
                    types.join(", "),
                    self.insert_row(cells, &output)
                ))
            }
        }
    }

    /// Returns whether one of the columns is an identity column.
    fn has_identity(&self, mut columns: impl Iterator<Item = usize>) -> bool {
        columns.any(|index| {
            let column = &self.table.columns[index];
            // A column of the pseudo-type `serial` has a default.
            column.is_auto_increment && column.default.is_none()
        })
    }

    /// Writes the statement that adds rows. Each row is the result of
    /// [`Self::tuple`].
    pub fn insert_rows(&self, columns: &[usize], rows: &[String]) -> String {
        self.insert_tuples(columns, rows, "")
    }

    /// Writes the start of a statement that adds rows, up to `VALUES`.
    pub fn insert_into(&self, columns: &[usize], output: &str) -> String {
        let has_identity = self.has_identity(columns.iter().copied());
        // PostgreSQL rejects a value for GENERATED ALWAYS otherwise.
        let option = if self.engine == Engine::PostgreSql && has_identity {
            " OVERRIDING SYSTEM VALUE"
        } else {
            ""
        };
        format!(
            "INSERT{} INTO {} ({}){option}{output} VALUES",
            self.stops_at_conflict(),
            self.name(),
            self.columns(columns.iter().copied())
        )
    }

    /// Returns the statements before and after the rows if SQL Server otherwise
    /// rejects a value for an identity column. The setting belongs to the
    /// session, and a session can have it for only one table.
    pub fn identity_setting(&self, columns: &[usize]) -> Option<[String; 2]> {
        let is_needed =
            self.engine == Engine::SqlServer && self.has_identity(columns.iter().copied());
        let name = self.name();
        is_needed.then(|| ["ON", "OFF"].map(|state| format!("SET IDENTITY_INSERT {name} {state}")))
    }

    fn insert_tuples(&self, columns: &[usize], rows: &[String], output: &str) -> String {
        let insert = format!("{} {}", self.insert_into(columns, output), rows.join(", "));
        let Some([on, off]) = self.identity_setting(columns) else {
            return insert;
        };
        // SQL Server resets the number of rows with the setting, so the last
        // statement restores the number.
        format!(
            "{on}; {insert}; DECLARE @rows bigint = ROWCOUNT_BIG(); {off}; \
             SELECT TOP (@rows) 1 AS added FROM {}",
            self.name()
        )
    }

    /// Writes the values of a row in parentheses.
    pub fn tuple<'b>(&self, values: impl IntoIterator<Item = &'b Value>) -> String {
        let values: Vec<String> = values
            .into_iter()
            .map(|value| self.engine.literal(value))
            .collect();
        format!("({})", values.join(", "))
    }

    /// Writes the statement that changes the columns of a row.
    pub fn update(&self, cells: &Cells<'_>, condition: &str) -> String {
        let values: Vec<String> = cells
            .iter()
            .map(|(index, value)| {
                format!("{} = {}", self.column(*index), self.engine.literal(value))
            })
            .collect();
        let (option, values) = (self.stops_at_conflict(), values.join(", "));
        format!(
            "UPDATE{option} {} SET {values} WHERE {condition}",
            self.name()
        )
    }

    /// Writes the statement that removes a row.
    pub fn delete(&self, condition: &str) -> String {
        format!("DELETE FROM {} WHERE {condition}", self.name())
    }

    /// Writes the condition for a row. The database can use an index to find the
    /// key. The other values must be exactly the same, also in their case.
    pub fn condition(&self, key: &Cells<'_>, others: &Cells<'_>) -> String {
        let key_parts = key.iter().map(|(index, value)| {
            let name = self.column(*index);
            format!("{name} = {}", self.engine.literal(value))
        });
        let other_parts = others
            .iter()
            .filter(|(index, _)| !key.iter().any(|(other, _)| other == index))
            .map(|(index, value)| self.is_same(&self.table.columns[*index], value));
        let parts: Vec<String> = key_parts.chain(other_parts).collect();
        parts.join(" AND ")
    }

    /// Writes the condition that a column contains exactly this value.
    ///
    /// The operator `=` alone is not enough. The collation of a text can ignore
    /// the case and the spaces at the end, and some types have no comparison.
    fn is_same(&self, column: &ColumnDefinition, value: &Value) -> String {
        let name = self.engine.quote(&column.name);
        if value.is_null() {
            return format!("{name} IS NULL");
        }
        let literal = self.engine.literal(value);
        let base_type = column.type_name.split(['(', ' ']).next().unwrap_or("");
        match (self.engine, value) {
            (Engine::MySql, Value::Text(_)) => {
                format!("CAST(CONVERT({name} USING utf8mb4) AS BINARY) = CAST({literal} AS BINARY)")
            }
            (Engine::MySql, Value::Bytes(bytes)) if !MYSQL_BYTES.contains(&base_type) => {
                format!("HEX({name}) = '{}'", write_hex(bytes).to_uppercase())
            }
            (Engine::PostgreSql, _)
                if matches!(column.kind, Kind::Json | Kind::Array | Kind::Other) =>
            {
                format!("{name}::text = {literal}::{}::text", column.type_name)
            }
            (Engine::Sqlite, Value::Text(_) | Value::DateTime(_) | Value::Json(_)) => {
                format!("{name} = {literal} COLLATE BINARY")
            }
            (Engine::SqlServer, Value::Text(_)) => format!(
                "CAST(CAST({name} AS nvarchar(max)) AS varbinary(max)) = \
                 CAST({literal} AS varbinary(max))"
            ),
            (Engine::SqlServer, Value::Bytes(_)) if !SQL_SERVER_BYTES.contains(&base_type) => {
                format!("CAST({name} AS varbinary(max)) = {literal}")
            }
            _ => format!("{name} = {literal}"),
        }
    }

    /// Writes a query for one row of each condition. The first column of the
    /// result is the position of the condition, and all columns of the table
    /// follow.
    ///
    /// With a lock, no other user can change the rows until the transaction
    /// ends.
    pub fn select(&self, conditions: &[String], has_lock: bool) -> String {
        let columns = self.columns(0..self.table.columns.len());
        let name = self.name();
        // SQLite already has a lock for the whole file.
        let (open, hint, close) = match self.engine {
            Engine::MySql if has_lock => ("(", "", " FOR UPDATE)"),
            // PostgreSQL accepts a lock only inside of the parts of a union.
            Engine::PostgreSql if has_lock => ("SELECT * FROM (", "", " FOR UPDATE) AS locked"),
            Engine::SqlServer if has_lock => ("", " WITH (UPDLOCK)", ""),
            _ => ("", "", ""),
        };
        let queries: Vec<String> = conditions
            .iter()
            .enumerate()
            .map(|(number, condition)| {
                format!(
                    "{open}SELECT {number} AS {NUMBER}, {columns} FROM {name}{hint} \
                     WHERE {condition}{close}"
                )
            })
            .collect();
        queries.join(" UNION ALL ")
    }
}
