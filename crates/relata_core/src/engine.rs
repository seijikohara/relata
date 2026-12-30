//! The kinds of databases, and the syntax that differs between them.

use serde::{Deserialize, Serialize};

use crate::{TableName, Value, array, value::write_hex};

/// The form of a date in a value.
const ISO_DATE: &str = "YYYY-MM-DD";
/// The shortest form of a time that can follow the date.
const ISO_TIME: &str = "HH:MM:SS";

/// The kind of a database.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum Engine {
    /// MySQL, MariaDB, and Aurora MySQL.
    MySql,
    /// PostgreSQL and Aurora PostgreSQL.
    PostgreSql,
    /// A SQLite file.
    Sqlite,
    /// Microsoft SQL Server.
    SqlServer,
}

impl Engine {
    /// Returns the name for the screen.
    pub fn name(self) -> &'static str {
        match self {
            Self::MySql => "MySQL",
            Self::PostgreSql => "PostgreSQL",
            Self::Sqlite => "SQLite",
            Self::SqlServer => "SQL Server",
        }
    }

    /// Returns the port that a new installation uses. SQLite has no port.
    pub fn default_port(self) -> Option<u16> {
        match self {
            Self::MySql => Some(3306),
            Self::PostgreSql => Some(5432),
            Self::Sqlite => None,
            Self::SqlServer => Some(1433),
        }
    }

    /// Writes the name of a column or of another object with quotation marks.
    pub fn quote(self, name: &str) -> String {
        match self {
            Self::MySql => format!("`{}`", name.replace('`', "``")),
            Self::PostgreSql | Self::Sqlite => format!("\"{}\"", name.replace('"', "\"\"")),
            Self::SqlServer => format!("[{}]", name.replace(']', "]]")),
        }
    }

    /// Writes the name of a table together with its schema.
    pub fn quote_table(self, table: &TableName) -> String {
        format!("{}.{}", self.quote(&table.schema), self.quote(&table.name))
    }

    /// Writes a value so that the server reads the same value.
    ///
    /// The text is safe for every setting of the server, for example
    /// `NO_BACKSLASH_ESCAPES` in MySQL.
    pub fn literal(self, value: &Value) -> String {
        match value {
            Value::Null => "NULL".to_owned(),
            Value::Bool(value) => match (self, value) {
                (Self::SqlServer | Self::Sqlite, true) => "1".to_owned(),
                (Self::SqlServer | Self::Sqlite, false) => "0".to_owned(),
                (Self::MySql | Self::PostgreSql, true) => "TRUE".to_owned(),
                (Self::MySql | Self::PostgreSql, false) => "FALSE".to_owned(),
            },
            Value::Integer(value) => value.to_string(),
            Value::Decimal(text) => {
                // PostgreSQL has the special values NaN and Infinity.
                if text.ends_with(|digit: char| digit.is_ascii_digit() || digit == '.') {
                    text.clone()
                } else {
                    format!("{}::numeric", self.text(text))
                }
            }
            // A server compares a single-precision column in double precision.
            Value::Float(value) => self.number(f64::from(*value)),
            Value::Double(value) => self.number(*value),
            Value::Text(text) | Value::Uuid(text) => self.text(text),
            Value::DateTime(text) if self == Self::SqlServer => self.text(&iso_time(text)),
            Value::DateTime(text) => self.text(text),
            Value::Json(text) => match self {
                // MySQL compares a document only with another document.
                Self::MySql => format!("CAST({} AS JSON)", self.text(text)),
                _ => self.text(text),
            },
            Value::Bytes(bytes) => match self {
                Self::PostgreSql => format!("E'\\\\x{}'::bytea", write_hex(bytes)),
                Self::SqlServer => format!("0x{}", write_hex(bytes)),
                Self::MySql | Self::Sqlite => format!("x'{}'", write_hex(bytes)),
            },
            Value::Array(elements) => self.text(&array::write(elements)),
        }
    }

    /// Returns the statement that starts a transaction for changes.
    pub(crate) fn begin(self) -> &'static str {
        match self {
            Self::MySql => "START TRANSACTION",
            Self::PostgreSql => "BEGIN",
            // Another process cannot change the file between the statements.
            Self::Sqlite => "BEGIN IMMEDIATE",
            Self::SqlServer => "BEGIN TRANSACTION",
        }
    }

    pub(crate) fn commit(self) -> &'static str {
        match self {
            Self::SqlServer => "COMMIT TRANSACTION",
            _ => "COMMIT",
        }
    }

    pub(crate) fn rollback(self) -> &'static str {
        match self {
            Self::SqlServer => "ROLLBACK TRANSACTION",
            _ => "ROLLBACK",
        }
    }

    fn number(self, value: f64) -> String {
        if value.is_finite() {
            // The exponent makes the literal a floating-point number.
            return format!("{value:e}");
        }
        match self {
            // SQLite reads a number out of the range as infinity. It has no NaN.
            Self::Sqlite if value.is_nan() => "NULL".to_owned(),
            Self::Sqlite if value > 0.0 => "9e999".to_owned(),
            Self::Sqlite => "-9e999".to_owned(),
            _ => format!("{}::float8", self.text(&Value::Double(value).to_string())),
        }
    }

    /// Writes a text with quotation marks.
    pub(crate) fn text(self, text: &str) -> String {
        let quoted = format!("'{}'", text.replace('\'', "''"));
        match self {
            // The meaning of a backslash depends on a setting of the server.
            Self::MySql if text.contains(['\\', '\0']) => {
                format!("_utf8mb4 x'{}'", write_hex(text.as_bytes()))
            }
            Self::MySql => quoted,
            Self::PostgreSql if text.contains('\\') => {
                format!("E{}", quoted.replace('\\', "\\\\"))
            }
            Self::PostgreSql => quoted,
            // SQLite ends a statement at the character NUL.
            Self::Sqlite if text.contains('\0') => {
                format!("CAST(x'{}' AS TEXT)", write_hex(text.as_bytes()))
            }
            Self::Sqlite => quoted,
            // SQL Server removes a backslash together with the line break
            // after it, so another literal must start between them.
            Self::SqlServer if text.contains("\\\n") || text.contains("\\\r") => {
                let parts = quoted
                    .replace("\\\n", "\\' + N'\n")
                    .replace("\\\r", "\\' + N'\r");
                format!("(N{parts})")
            }
            Self::SqlServer => format!("N{quoted}"),
        }
    }
}

/// Writes a date and a time in the only form that SQL Server understands in all
/// languages. The other form can exchange the day and the month.
fn iso_time(text: &str) -> String {
    match text.split_once(' ') {
        Some((date, time)) if date.len() == ISO_DATE.len() && time.len() >= ISO_TIME.len() => {
            format!("{date}T{}", time.replace(' ', ""))
        }
        _ => text.to_owned(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ALL: [Engine; 4] = [
        Engine::MySql,
        Engine::PostgreSql,
        Engine::Sqlite,
        Engine::SqlServer,
    ];

    #[test]
    fn a_name_cannot_leave_its_quotation_marks() {
        assert_eq!(Engine::MySql.quote("a`b"), "`a``b`");
        assert_eq!(Engine::PostgreSql.quote("a\"b"), "\"a\"\"b\"");
        assert_eq!(Engine::SqlServer.quote("a]b"), "[a]]b]");
    }

    #[test]
    fn a_text_cannot_leave_its_quotation_marks() {
        let text = |text: &str| Value::Text(text.to_owned());
        for engine in ALL {
            let literal = engine.literal(&text("it's"));
            assert!(literal.ends_with("'it''s'"), "{literal}");
        }
        assert_eq!(Engine::MySql.literal(&text("\\'")), "_utf8mb4 x'5c27'");
        assert_eq!(Engine::PostgreSql.literal(&text("\\'")), "E'\\\\'''");
        assert_eq!(
            Engine::Sqlite.literal(&text("a\0")),
            "CAST(x'6100' AS TEXT)"
        );
        assert_eq!(
            Engine::SqlServer.literal(&text("a\\\nb")),
            "(N'a\\' + N'\nb')"
        );
    }

    #[test]
    fn bytes_do_not_depend_on_the_settings() {
        let bytes = Value::Bytes(vec![0, 0xff]);
        assert_eq!(Engine::MySql.literal(&bytes), "x'00ff'");
        assert_eq!(Engine::PostgreSql.literal(&bytes), r"E'\\x00ff'::bytea");
        assert_eq!(Engine::SqlServer.literal(&bytes), "0x00ff");
    }

    #[test]
    fn a_time_does_not_depend_on_the_language() {
        let literal = |text: &str| Engine::SqlServer.literal(&Value::DateTime(text.to_owned()));
        assert_eq!(literal("2026-12-31"), "N'2026-12-31'");
        assert_eq!(literal("08:15:00.123"), "N'08:15:00.123'");
        assert_eq!(literal("2026-12-31 08:15:00"), "N'2026-12-31T08:15:00'");
        assert_eq!(
            literal("2026-12-31 08:15:00.1234567 +09:00"),
            "N'2026-12-31T08:15:00.1234567+09:00'"
        );
    }

    #[test]
    fn a_number_keeps_its_value() {
        for engine in ALL {
            assert_eq!(engine.literal(&Value::Integer(-1)), "-1");
            assert_eq!(engine.literal(&Value::Decimal("1.10".to_owned())), "1.10");
            assert_eq!(engine.literal(&Value::Double(0.1)), "1e-1");
            // The nearest single-precision number to 0.1.
            assert_eq!(engine.literal(&Value::Float(0.1)), "1.0000000149011612e-1");
        }
        assert_eq!(
            Engine::PostgreSql.literal(&Value::Decimal("NaN".to_owned())),
            "'NaN'::numeric"
        );
        assert_eq!(
            Engine::PostgreSql.literal(&Value::Double(f64::NEG_INFINITY)),
            "'-Infinity'::float8"
        );
    }
}
