//! The structure of Microsoft SQL Server.

use super::{Catalog, Object, RelationKind, TableName};
use crate::{Engine, Kind};

/// The size of a page in bytes.
const PAGE_SIZE: u32 = 8192;
/// The first number of the schemas that belong to the roles of the server.
const FIRST_ROLE_SCHEMA: u32 = 16_384;

pub(super) struct SqlServer;

fn literal(text: &str) -> String {
    Engine::SqlServer.text(text)
}

/// Returns a condition for an optional table.
fn and_table(table: Option<&str>) -> String {
    table.map_or_else(String::new, |table| {
        format!(" AND o.name = {}", literal(table))
    })
}

/// Returns an expression for the identifier of an object.
fn object_id(schema: &str, name: &str) -> String {
    let engine = Engine::SqlServer;
    let name = format!("{}.{}", engine.quote(schema), engine.quote(name));
    format!("OBJECT_ID({})", literal(&name))
}

/// Returns an expression for a type with its length. `c` is the alias of the
/// column or of the parameter.
fn type_name(schema: &str) -> String {
    format!(
        "CASE WHEN {schema}.is_user_defined = 1 \
         THEN QUOTENAME(SCHEMA_NAME({schema}.schema_id)) + N'.' + QUOTENAME({schema}.name) \
         ELSE {schema}.name + CASE \
         WHEN {schema}.name IN (N'varchar', N'char', N'varbinary', N'binary') \
         THEN N'(' + CASE c.max_length WHEN -1 THEN N'max' \
         ELSE CAST(c.max_length AS nvarchar(10)) END + N')' \
         WHEN {schema}.name IN (N'nvarchar', N'nchar') \
         THEN N'(' + CASE c.max_length WHEN -1 THEN N'max' \
         ELSE CAST(c.max_length / 2 AS nvarchar(10)) END + N')' \
         WHEN {schema}.name IN (N'decimal', N'numeric') \
         THEN N'(' + CAST(c.precision AS nvarchar(10)) + N',' \
         + CAST(c.scale AS nvarchar(10)) + N')' \
         WHEN {schema}.name IN (N'time', N'datetime2', N'datetimeoffset') \
         THEN N'(' + CAST(c.scale AS nvarchar(10)) + N')' ELSE N'' END END"
    )
}

/// Returns a query that joins texts with a separator. SQL Server 2016 has no
/// function for this task.
fn joined(separator: &str, select: &str) -> String {
    format!(
        "STUFF((SELECT {separator} + {select} FOR XML PATH(N''), TYPE).value(N'.', \
         N'nvarchar(max)'), 1, LEN({separator} + N'.') - 1, N'')"
    )
}

impl Catalog for SqlServer {
    fn databases(&self) -> String {
        "SELECT name FROM sys.databases WHERE HAS_DBACCESS(name) = 1 ORDER BY name".to_owned()
    }

    fn schemas(&self) -> String {
        format!(
            "SELECT name, CASE WHEN schema_id >= {FIRST_ROLE_SCHEMA} \
             OR name IN (N'sys', N'INFORMATION_SCHEMA', N'guest') THEN 1 ELSE 0 END \
             FROM sys.schemas ORDER BY name"
        )
    }

    fn relations(&self, schema: &str, table: Option<&str>) -> String {
        format!(
            "SELECT o.name, CASE o.type WHEN 'V' THEN 'view' ELSE 'table' END, \
             CAST(e.value AS nvarchar(max)), \
             (SELECT SUM(p.rows) FROM sys.partitions AS p \
             WHERE p.object_id = o.object_id AND p.index_id IN (0, 1)), \
             (SELECT SUM(a.total_pages) * {PAGE_SIZE} FROM sys.partitions AS p \
             JOIN sys.allocation_units AS a \
             ON a.container_id = CASE a.type WHEN 2 THEN p.partition_id ELSE p.hobt_id END \
             WHERE p.object_id = o.object_id) \
             FROM sys.all_objects AS o \
             LEFT JOIN sys.extended_properties AS e ON e.class = 1 AND e.major_id = o.object_id \
             AND e.minor_id = 0 AND e.name = N'MS_Description' \
             WHERE SCHEMA_NAME(o.schema_id) = {}{} AND o.type IN ('U', 'V') ORDER BY o.name",
            literal(schema),
            and_table(table),
        )
    }

    fn routines(&self, schema: &str) -> Option<String> {
        let type_name = type_name("t");
        let arguments = joined(
            "N', '",
            &format!(
                "c.name + N' ' + {type_name} + CASE c.is_output WHEN 1 THEN N' OUTPUT' \
                 ELSE N'' END FROM sys.all_parameters AS c \
                 JOIN sys.types AS t ON t.user_type_id = c.user_type_id \
                 WHERE c.object_id = o.object_id AND c.parameter_id > 0 ORDER BY c.parameter_id"
            ),
        );
        Some(format!(
            "SELECT o.name, CASE o.type WHEN 'P' THEN 'procedure' ELSE 'function' END, \
             {arguments}, CASE WHEN o.type IN ('IF', 'TF') THEN N'table' ELSE \
             (SELECT {type_name} FROM sys.all_parameters AS c \
             JOIN sys.types AS t ON t.user_type_id = c.user_type_id \
             WHERE c.object_id = o.object_id AND c.parameter_id = 0) END \
             FROM sys.all_objects AS o WHERE SCHEMA_NAME(o.schema_id) = {} \
             AND o.type IN ('P', 'FN', 'IF', 'TF') ORDER BY o.name",
            literal(schema)
        ))
    }

    fn triggers(&self, schema: &str, table: Option<&str>) -> String {
        format!(
            "SELECT t.name, o.name, CASE t.is_instead_of_trigger WHEN 1 THEN 'INSTEAD OF' \
             ELSE 'AFTER' END, e.type_desc FROM sys.triggers AS t \
             JOIN sys.trigger_events AS e ON e.object_id = t.object_id \
             JOIN sys.all_objects AS o ON o.object_id = t.parent_id \
             WHERE SCHEMA_NAME(o.schema_id) = {}{} ORDER BY o.name, t.name, e.type",
            literal(schema),
            and_table(table),
        )
    }

    fn columns(&self, schema: &str, table: Option<&str>) -> String {
        format!(
            "SELECT o.name, c.name, {}, COALESCE(TYPE_NAME(c.system_type_id), t.name), \
             c.is_nullable, d.definition, g.definition, c.is_identity, \
             CAST(e.value AS nvarchar(max)) FROM sys.all_columns AS c \
             JOIN sys.all_objects AS o ON o.object_id = c.object_id \
             JOIN sys.types AS t ON t.user_type_id = c.user_type_id \
             LEFT JOIN sys.default_constraints AS d ON d.object_id = c.default_object_id \
             LEFT JOIN sys.computed_columns AS g \
             ON g.object_id = c.object_id AND g.column_id = c.column_id \
             LEFT JOIN sys.extended_properties AS e ON e.class = 1 AND e.major_id = c.object_id \
             AND e.minor_id = c.column_id AND e.name = N'MS_Description' \
             WHERE SCHEMA_NAME(o.schema_id) = {}{} AND o.type IN ('U', 'V') \
             ORDER BY o.name, c.column_id",
            type_name("t"),
            literal(schema),
            and_table(table),
        )
    }

    fn kind(&self, type_id: &str) -> Kind {
        match type_id {
            "bit" => Kind::Bool,
            "tinyint" | "smallint" | "int" | "bigint" => Kind::Integer,
            "decimal" | "numeric" | "money" | "smallmoney" => Kind::Decimal,
            "real" => Kind::Float,
            "float" => Kind::Double,
            "date" | "time" | "datetime" | "smalldatetime" | "datetime2" | "datetimeoffset" => {
                Kind::DateTime
            }
            "uniqueidentifier" => Kind::Uuid,
            "char" | "varchar" | "text" | "nchar" | "nvarchar" | "ntext" | "xml" => Kind::Text,
            "sql_variant" => Kind::Other,
            // The types for bytes, for versions, and for shapes.
            _ => Kind::Bytes,
        }
    }

    fn primary_key(&self, table: &TableName) -> String {
        format!(
            "SELECT c.name FROM sys.indexes AS i JOIN sys.index_columns AS k \
             ON k.object_id = i.object_id AND k.index_id = i.index_id \
             JOIN sys.all_columns AS c ON c.object_id = k.object_id AND c.column_id = k.column_id \
             WHERE i.object_id = {} AND i.is_primary_key = 1 AND k.is_included_column = 0 \
             ORDER BY k.key_ordinal",
            object_id(&table.schema, &table.name)
        )
    }

    fn indexes(&self, table: &TableName) -> String {
        format!(
            "SELECT i.name, c.name + CASE k.is_descending_key WHEN 1 THEN N' DESC' ELSE N'' END, \
             i.is_unique, i.is_primary_key, i.type_desc, i.filter_definition \
             FROM sys.indexes AS i JOIN sys.index_columns AS k \
             ON k.object_id = i.object_id AND k.index_id = i.index_id \
             JOIN sys.all_columns AS c ON c.object_id = k.object_id AND c.column_id = k.column_id \
             WHERE i.object_id = {} AND i.name IS NOT NULL AND k.is_included_column = 0 \
             ORDER BY i.is_primary_key DESC, i.name, k.key_ordinal, k.index_column_id",
            object_id(&table.schema, &table.name)
        )
    }

    fn foreign_keys(&self, schema: &str, tables: &[&str]) -> String {
        let ids: Vec<String> = tables
            .iter()
            .map(|table| object_id(schema, table))
            .collect();
        let condition = |id: &str| match ids.as_slice() {
            [] => format!("OBJECT_SCHEMA_NAME(f.{id}) = {}", literal(schema)),
            ids => format!("f.{id} IN ({})", ids.join(", ")),
        };
        let (source, target) = (
            condition("parent_object_id"),
            condition("referenced_object_id"),
        );
        format!(
            "SELECT CASE WHEN {source} THEN 1 ELSE 0 END, \
             CASE WHEN {target} THEN 1 ELSE 0 END, f.object_id, f.name, \
             OBJECT_SCHEMA_NAME(f.parent_object_id), OBJECT_NAME(f.parent_object_id), \
             COL_NAME(k.parent_object_id, k.parent_column_id), \
             OBJECT_SCHEMA_NAME(f.referenced_object_id), OBJECT_NAME(f.referenced_object_id), \
             COL_NAME(k.referenced_object_id, k.referenced_column_id), \
             REPLACE(f.update_referential_action_desc, '_', ' '), \
             REPLACE(f.delete_referential_action_desc, '_', ' ') \
             FROM sys.foreign_keys AS f \
             JOIN sys.foreign_key_columns AS k ON k.constraint_object_id = f.object_id \
             WHERE {source} OR {target} \
             ORDER BY f.object_id, k.constraint_column_id"
        )
    }

    fn create(&self, object: &Object<'_>) -> String {
        let id = match object {
            Object::Relation(table, RelationKind::Table) => return create_table(table),
            Object::Relation(table, _) => object_id(&table.schema, &table.name),
            Object::Routine(routine) => object_id(&routine.schema, &routine.name),
            Object::Trigger(trigger) => object_id(&trigger.table.schema, &trigger.name),
        };
        format!("SELECT OBJECT_DEFINITION({id})")
    }
}

/// Returns a query that writes the statement of a table.
fn create_table(table: &TableName) -> String {
    let id = object_id(&table.schema, &table.name);
    let name = Engine::SqlServer.quote_table(table);
    let key_columns = joined(
        "N', '",
        "QUOTENAME(c.name) + CASE k.is_descending_key WHEN 1 THEN N' DESC' ELSE N'' END \
         FROM sys.index_columns AS k JOIN sys.columns AS c \
         ON c.object_id = k.object_id AND c.column_id = k.column_id \
         WHERE k.object_id = i.object_id AND k.index_id = i.index_id \
         AND k.is_included_column = 0 ORDER BY k.key_ordinal, k.index_column_id",
    );
    let included_columns = joined(
        "N', '",
        "QUOTENAME(c.name) FROM sys.index_columns AS k JOIN sys.columns AS c \
         ON c.object_id = k.object_id AND c.column_id = k.column_id \
         WHERE k.object_id = i.object_id AND k.index_id = i.index_id \
         AND k.is_included_column = 1 ORDER BY k.index_column_id",
    );
    let columns = format!(
        "SELECT 0 AS section, c.column_id AS position, QUOTENAME(c.name) + \
         CASE WHEN g.definition IS NOT NULL THEN N' AS ' + g.definition + \
         CASE g.is_persisted WHEN 1 THEN N' PERSISTED' ELSE N'' END ELSE N' ' + {} + \
         CASE WHEN c.collation_name <> CAST(DATABASEPROPERTYEX(DB_NAME(), 'Collation') \
         AS nvarchar(128)) THEN N' COLLATE ' + c.collation_name ELSE N'' END + \
         CASE WHEN n.column_id IS NULL THEN N'' ELSE N' IDENTITY(' \
         + CAST(n.seed_value AS nvarchar(40)) + N',' \
         + CAST(n.increment_value AS nvarchar(40)) + N')' END + \
         CASE c.is_nullable WHEN 1 THEN N' NULL' ELSE N' NOT NULL' END + \
         ISNULL(N' CONSTRAINT ' + QUOTENAME(d.name) + N' DEFAULT ' + d.definition, N'') \
         END AS line FROM sys.columns AS c JOIN sys.types AS t ON t.user_type_id = c.user_type_id \
         LEFT JOIN sys.computed_columns AS g \
         ON g.object_id = c.object_id AND g.column_id = c.column_id \
         LEFT JOIN sys.identity_columns AS n \
         ON n.object_id = c.object_id AND n.column_id = c.column_id \
         LEFT JOIN sys.default_constraints AS d ON d.object_id = c.default_object_id \
         WHERE c.object_id = {id}",
        type_name("t")
    );
    let keys = format!(
        "SELECT 1, i.index_id, N'CONSTRAINT ' + QUOTENAME(i.name) + \
         CASE i.is_primary_key WHEN 1 THEN N' PRIMARY KEY ' ELSE N' UNIQUE ' END + \
         i.type_desc COLLATE DATABASE_DEFAULT + N' (' + {key_columns} + N')' \
         FROM sys.indexes AS i WHERE i.object_id = {id} \
         AND (i.is_primary_key = 1 OR i.is_unique_constraint = 1)"
    );
    let checks = format!(
        "SELECT 2, k.object_id, N'CONSTRAINT ' + QUOTENAME(k.name) + N' CHECK ' + k.definition \
         FROM sys.check_constraints AS k WHERE k.parent_object_id = {id}"
    );
    let pair = |object: &str, column: &str| {
        joined(
            "N', '",
            &format!(
                "QUOTENAME(COL_NAME(k.{object}, k.{column})) FROM sys.foreign_key_columns AS k \
                 WHERE k.constraint_object_id = f.object_id ORDER BY k.constraint_column_id"
            ),
        )
    };
    let references = format!(
        "SELECT 3, f.object_id, N'CONSTRAINT ' + QUOTENAME(f.name) + N' FOREIGN KEY (' + {} \
         + N') REFERENCES ' + QUOTENAME(OBJECT_SCHEMA_NAME(f.referenced_object_id)) + N'.' \
         + QUOTENAME(OBJECT_NAME(f.referenced_object_id)) + N' (' + {} + N') ON UPDATE ' \
         + REPLACE(f.update_referential_action_desc, N'_', N' ') COLLATE DATABASE_DEFAULT \
         + N' ON DELETE ' \
         + REPLACE(f.delete_referential_action_desc, N'_', N' ') COLLATE DATABASE_DEFAULT \
         FROM sys.foreign_keys AS f WHERE f.parent_object_id = {id}",
        pair("parent_object_id", "parent_column_id"),
        pair("referenced_object_id", "referenced_column_id"),
    );
    let lines = joined(
        "N',' + NCHAR(10)",
        &format!(
            "N'    ' + part.line FROM ({columns} UNION ALL {keys} UNION ALL {checks} \
             UNION ALL {references}) AS part ORDER BY part.section, part.position"
        ),
    );
    let (name, id) = (literal(&name), id);
    format!(
        "SELECT line FROM (SELECT 0 AS position, N'CREATE TABLE ' + {name} + N' (' + NCHAR(10) \
         + {lines} + NCHAR(10) + N');' AS line WHERE {id} IS NOT NULL \
         UNION ALL SELECT i.index_id, N'CREATE ' + CASE i.is_unique WHEN 1 THEN N'UNIQUE ' \
         ELSE N'' END + i.type_desc COLLATE DATABASE_DEFAULT + N' INDEX ' + QUOTENAME(i.name) \
         + N' ON ' + {name} + N' (' + {key_columns} + N')' \
         + ISNULL(N' INCLUDE (' + {included_columns} + N')', N'') \
         + ISNULL(N' WHERE ' + i.filter_definition, N'') + N';' \
         FROM sys.indexes AS i WHERE i.object_id = {id} AND i.type IN (1, 2) \
         AND i.is_primary_key = 0 AND i.is_unique_constraint = 0) AS statements \
         ORDER BY position"
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_references_belong_to_tables_or_to_a_schema() {
        let of_tables = SqlServer.foreign_keys("dbo", &["it's", "b"]);
        let ids = "(OBJECT_ID(N'[dbo].[it''s]'), OBJECT_ID(N'[dbo].[b]'))";
        assert!(of_tables.contains(&format!(
            "WHERE f.parent_object_id IN {ids} OR f.referenced_object_id IN {ids} ORDER BY"
        )));
        let of_schema = SqlServer.foreign_keys("dbo", &[]);
        assert!(of_schema.contains(
            "WHERE OBJECT_SCHEMA_NAME(f.parent_object_id) = N'dbo' \
             OR OBJECT_SCHEMA_NAME(f.referenced_object_id) = N'dbo' ORDER BY"
        ));
    }
}
