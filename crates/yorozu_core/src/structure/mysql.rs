//! The structure of MySQL, MariaDB, and Aurora MySQL.

use super::{Catalog, Object, RelationKind, RoutineKind, TableName};
use crate::{Engine, Kind, ServerInfo};

/// The first version of MySQL with indexes on expressions.
const FIRST_WITH_EXPRESSIONS: [u16; 3] = [8, 0, 13];

pub(super) struct MySql {
    is_mariadb: bool,
    has_expressions: bool,
}

impl MySql {
    pub fn new(info: &ServerInfo) -> Self {
        let is_mariadb = info.product == "MariaDB";
        Self {
            is_mariadb,
            has_expressions: !is_mariadb && version(&info.version) >= FIRST_WITH_EXPRESSIONS,
        }
    }
}

/// Reads the numbers of a version such as `8.0.36-log`.
fn version(text: &str) -> [u16; 3] {
    let mut numbers = text.split(['.', '-']).map(|part| part.parse().unwrap_or(0));
    [(); 3].map(|()| numbers.next().unwrap_or(0))
}

fn literal(text: &str) -> String {
    Engine::MySql.text(text)
}

/// Returns a condition for an optional table.
fn and_table(column: &str, table: Option<&str>) -> String {
    table.map_or_else(String::new, |table| {
        format!(" AND {column} = {}", literal(table))
    })
}

impl Catalog for MySql {
    fn databases(&self) -> String {
        "SELECT SCHEMA_NAME FROM information_schema.SCHEMATA ORDER BY SCHEMA_NAME".to_owned()
    }

    fn schemas(&self) -> String {
        "SELECT SCHEMA_NAME, \
         SCHEMA_NAME IN ('information_schema', 'mysql', 'performance_schema', 'sys') \
         FROM information_schema.SCHEMATA ORDER BY SCHEMA_NAME"
            .to_owned()
    }

    fn relations(&self, schema: &str, table: Option<&str>) -> String {
        format!(
            "SELECT TABLE_NAME, IF(TABLE_TYPE LIKE '%VIEW', 'view', 'table'), \
             IF(TABLE_TYPE LIKE '%VIEW', NULL, TABLE_COMMENT), TABLE_ROWS, \
             DATA_LENGTH + INDEX_LENGTH \
             FROM information_schema.TABLES \
             WHERE TABLE_SCHEMA = {}{} AND TABLE_TYPE <> 'SEQUENCE' ORDER BY TABLE_NAME",
            literal(schema),
            and_table("TABLE_NAME", table),
        )
    }

    fn routines(&self, schema: &str) -> Option<String> {
        let schema = literal(schema);
        Some(format!(
            "SELECT r.ROUTINE_NAME, LOWER(r.ROUTINE_TYPE), \
             (SELECT GROUP_CONCAT(CONCAT_WS(' ', IF(r.ROUTINE_TYPE = 'FUNCTION', NULL, \
             p.PARAMETER_MODE), p.PARAMETER_NAME, p.DTD_IDENTIFIER) \
             ORDER BY p.ORDINAL_POSITION SEPARATOR ', ') \
             FROM information_schema.PARAMETERS AS p WHERE p.SPECIFIC_SCHEMA = {schema} \
             AND p.SPECIFIC_NAME = r.SPECIFIC_NAME AND p.ROUTINE_TYPE = r.ROUTINE_TYPE \
             AND p.ORDINAL_POSITION > 0), \
             r.DTD_IDENTIFIER \
             FROM information_schema.ROUTINES AS r WHERE r.ROUTINE_SCHEMA = {schema} \
             AND r.ROUTINE_TYPE IN ('FUNCTION', 'PROCEDURE') \
             ORDER BY r.ROUTINE_NAME, r.ROUTINE_TYPE"
        ))
    }

    fn triggers(&self, schema: &str, table: Option<&str>) -> String {
        format!(
            "SELECT TRIGGER_NAME, EVENT_OBJECT_TABLE, ACTION_TIMING, EVENT_MANIPULATION \
             FROM information_schema.TRIGGERS WHERE EVENT_OBJECT_SCHEMA = {}{} \
             ORDER BY EVENT_OBJECT_TABLE, TRIGGER_NAME",
            literal(schema),
            and_table("EVENT_OBJECT_TABLE", table),
        )
    }

    fn columns(&self, schema: &str, table: Option<&str>) -> String {
        let default = if self.is_mariadb {
            // MariaDB returns an expression.
            "NULLIF(COLUMN_DEFAULT, 'NULL')"
        } else {
            // MySQL returns a text without quotation marks.
            "CASE WHEN EXTRA LIKE '%DEFAULT_GENERATED%' OR COLUMN_DEFAULT IS NULL \
             OR COLUMN_DEFAULT LIKE 'CURRENT_TIMESTAMP%' OR DATA_TYPE IN ('tinyint', 'smallint', \
             'mediumint', 'int', 'bigint', 'decimal', 'float', 'double', 'bit', 'year') \
             THEN COLUMN_DEFAULT ELSE CONCAT('''', REPLACE(REPLACE(COLUMN_DEFAULT, \
             CHAR(92 USING utf8mb4), REPEAT(CHAR(92 USING utf8mb4), 2)), '''', ''''''), '''') END"
        };
        format!(
            "SELECT TABLE_NAME, COLUMN_NAME, COLUMN_TYPE, DATA_TYPE, IS_NULLABLE = 'YES', \
             CONCAT_WS(' ', {default}, IF(EXTRA LIKE '%on update%', \
             UPPER(SUBSTRING(EXTRA, LOCATE('on update', EXTRA))), NULL)), \
             IF(EXTRA LIKE '%VIRTUAL%' OR EXTRA LIKE '%STORED%' OR EXTRA LIKE '%PERSISTENT%', \
             IFNULL(GENERATION_EXPRESSION, ''), NULL), \
             EXTRA LIKE '%auto_increment%', COLUMN_COMMENT \
             FROM information_schema.COLUMNS WHERE TABLE_SCHEMA = {}{} \
             ORDER BY TABLE_NAME, ORDINAL_POSITION",
            literal(schema),
            and_table("TABLE_NAME", table),
        )
    }

    fn kind(&self, type_id: &str) -> Kind {
        match type_id {
            "tinyint" | "smallint" | "mediumint" | "int" | "bigint" | "year" | "bit" => {
                Kind::Integer
            }
            "decimal" => Kind::Decimal,
            "float" => Kind::Float,
            "double" => Kind::Double,
            "date" | "time" | "datetime" | "timestamp" => Kind::DateTime,
            "json" => Kind::Json,
            "char" | "varchar" | "tinytext" | "text" | "mediumtext" | "longtext" | "enum"
            | "set" => Kind::Text,
            // MariaDB sends these types as texts.
            "uuid" | "inet4" | "inet6" => Kind::Text,
            // The types for bytes, for shapes, and for vectors.
            _ => Kind::Bytes,
        }
    }

    fn primary_key(&self, table: &TableName) -> String {
        format!(
            "SELECT COLUMN_NAME FROM information_schema.STATISTICS \
             WHERE TABLE_SCHEMA = {} AND TABLE_NAME = {} AND INDEX_NAME = 'PRIMARY' \
             ORDER BY SEQ_IN_INDEX",
            literal(&table.schema),
            literal(&table.name),
        )
    }

    fn indexes(&self, table: &TableName) -> String {
        let column = if self.has_expressions {
            "IFNULL(COLUMN_NAME, CONCAT('(', EXPRESSION, ')'))"
        } else {
            "COLUMN_NAME"
        };
        format!(
            "SELECT INDEX_NAME, CONCAT({column}, IFNULL(CONCAT('(', SUB_PART, ')'), ''), \
             IF(COLLATION = 'D', ' DESC', '')), NON_UNIQUE = 0, INDEX_NAME = 'PRIMARY', \
             INDEX_TYPE, NULL FROM information_schema.STATISTICS \
             WHERE TABLE_SCHEMA = {} AND TABLE_NAME = {} \
             ORDER BY INDEX_NAME <> 'PRIMARY', INDEX_NAME, SEQ_IN_INDEX",
            literal(&table.schema),
            literal(&table.name),
        )
    }

    fn foreign_keys(&self, schema: &str, tables: &[&str]) -> String {
        let names: Vec<String> = tables.iter().map(|table| literal(table)).collect();
        let condition = |prefix: &str| {
            let tables = match names.as_slice() {
                [] => String::new(),
                names => format!(" AND k.{prefix}TABLE_NAME IN ({})", names.join(", ")),
            };
            format!("k.{prefix}TABLE_SCHEMA = {}{tables}", literal(schema))
        };
        let (source, target) = (condition(""), condition("REFERENCED_"));
        format!(
            "SELECT {source}, {target}, \
             CONCAT_WS('.', k.TABLE_SCHEMA, k.TABLE_NAME, k.CONSTRAINT_NAME), k.CONSTRAINT_NAME, \
             k.TABLE_SCHEMA, k.TABLE_NAME, k.COLUMN_NAME, k.REFERENCED_TABLE_SCHEMA, \
             k.REFERENCED_TABLE_NAME, k.REFERENCED_COLUMN_NAME, r.UPDATE_RULE, r.DELETE_RULE \
             FROM information_schema.KEY_COLUMN_USAGE AS k \
             JOIN information_schema.REFERENTIAL_CONSTRAINTS AS r \
             ON r.CONSTRAINT_SCHEMA = k.CONSTRAINT_SCHEMA \
             AND r.CONSTRAINT_NAME = k.CONSTRAINT_NAME AND r.TABLE_NAME = k.TABLE_NAME \
             WHERE k.REFERENCED_TABLE_NAME IS NOT NULL AND ({source} OR {target}) \
             ORDER BY k.TABLE_SCHEMA, k.TABLE_NAME, k.CONSTRAINT_NAME, k.ORDINAL_POSITION"
        )
    }

    fn create(&self, object: &Object<'_>) -> String {
        let (kind, schema, name) = match object {
            Object::Relation(table, RelationKind::Table) => ("TABLE", &table.schema, &table.name),
            Object::Relation(table, _) => ("VIEW", &table.schema, &table.name),
            Object::Routine(routine) => {
                let kind = match routine.kind {
                    RoutineKind::Function => "FUNCTION",
                    RoutineKind::Procedure => "PROCEDURE",
                };
                (kind, &routine.schema, &routine.name)
            }
            Object::Trigger(trigger) => ("TRIGGER", &trigger.table.schema, &trigger.name),
        };
        let engine = Engine::MySql;
        format!(
            "SHOW CREATE {kind} {}.{}",
            engine.quote(schema),
            engine.quote(name)
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_version_has_three_numbers() {
        assert_eq!(version("8.0.36-log"), [8, 0, 36]);
        assert_eq!(version("26.10.0"), [26, 10, 0]);
        assert_eq!(version("5.7"), [5, 7, 0]);
    }
}
