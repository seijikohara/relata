//! The structure of PostgreSQL and Aurora PostgreSQL.

use super::{Catalog, Object, RelationKind, TableName};
use crate::{Engine, Kind, postgres};

/// The value of [`Catalog::kind`] for an array.
const ARRAY: &str = "array";
/// The expression for the actions of a reference.
const ACTIONS: &str = "WHEN 'a' THEN 'NO ACTION' WHEN 'r' THEN 'RESTRICT' WHEN 'c' THEN 'CASCADE' \
                       WHEN 'n' THEN 'SET NULL' WHEN 'd' THEN 'SET DEFAULT' END";

pub(super) struct PostgreSql;

fn literal(text: &str) -> String {
    Engine::PostgreSql.text(text)
}

/// Returns a condition for an optional table.
fn and_table(table: Option<&str>) -> String {
    table.map_or_else(String::new, |table| {
        format!(" AND c.relname = {}", literal(table))
    })
}

/// Returns an expression for the identifier of a table.
fn table_id(schema: &str, table: &str) -> String {
    table_ids(schema, &[table])
}

/// Returns a query for the identifiers of tables.
fn table_ids(schema: &str, tables: &[&str]) -> String {
    let names: Vec<String> = tables.iter().map(|table| literal(table)).collect();
    format!(
        "(SELECT c.oid FROM pg_catalog.pg_class AS c \
         JOIN pg_catalog.pg_namespace AS n ON n.oid = c.relnamespace \
         WHERE n.nspname = {} AND c.relname IN ({}))",
        literal(schema),
        names.join(", ")
    )
}

impl Catalog for PostgreSql {
    fn databases(&self) -> String {
        "SELECT datname FROM pg_catalog.pg_database WHERE datallowconn AND NOT datistemplate \
         AND has_database_privilege(oid, 'CONNECT') ORDER BY datname"
            .to_owned()
    }

    fn schemas(&self) -> String {
        "SELECT nspname, nspname LIKE 'pg!_%' ESCAPE '!' OR nspname = 'information_schema' \
         FROM pg_catalog.pg_namespace \
         WHERE nspname NOT LIKE 'pg!_t%' ESCAPE '!' ORDER BY nspname"
            .to_owned()
    }

    fn relations(&self, schema: &str, table: Option<&str>) -> String {
        format!(
            "SELECT c.relname, CASE c.relkind WHEN 'v' THEN 'view' WHEN 'm' THEN \
             'materialized view' ELSE 'table' END, obj_description(c.oid, 'pg_class'), \
             CASE WHEN c.reltuples > 0 OR c.relpages > 0 THEN c.reltuples::int8 END, \
             CASE WHEN c.relkind IN ('r', 'm') THEN pg_total_relation_size(c.oid) END \
             FROM pg_catalog.pg_class AS c \
             JOIN pg_catalog.pg_namespace AS n ON n.oid = c.relnamespace \
             WHERE n.nspname = {}{} AND c.relkind IN ('r', 'p', 'v', 'm', 'f') ORDER BY c.relname",
            literal(schema),
            and_table(table),
        )
    }

    fn routines(&self, schema: &str) -> Option<String> {
        // The server cannot write the statement of an aggregate function.
        Some(format!(
            "SELECT p.proname, CASE p.prokind WHEN 'p' THEN 'procedure' ELSE 'function' END, \
             pg_get_function_identity_arguments(p.oid), pg_get_function_result(p.oid) \
             FROM pg_catalog.pg_proc AS p \
             JOIN pg_catalog.pg_namespace AS n ON n.oid = p.pronamespace \
             WHERE n.nspname = {} AND p.prokind <> 'a' ORDER BY 1, 3",
            literal(schema)
        ))
    }

    fn triggers(&self, schema: &str, table: Option<&str>) -> String {
        format!(
            "SELECT t.tgname, c.relname, CASE WHEN t.tgtype & 2 > 0 THEN 'BEFORE' \
             WHEN t.tgtype & 64 > 0 THEN 'INSTEAD OF' ELSE 'AFTER' END, event.name \
             FROM pg_catalog.pg_trigger AS t \
             JOIN pg_catalog.pg_class AS c ON c.oid = t.tgrelid \
             JOIN pg_catalog.pg_namespace AS n ON n.oid = c.relnamespace \
             JOIN (VALUES (4, 'INSERT'), (16, 'UPDATE'), (8, 'DELETE'), (32, 'TRUNCATE')) \
             AS event (bit, name) ON t.tgtype & event.bit > 0 \
             WHERE n.nspname = {}{} AND NOT t.tgisinternal \
             ORDER BY c.relname, t.tgname, event.name",
            literal(schema),
            and_table(table),
        )
    }

    fn columns(&self, schema: &str, table: Option<&str>) -> String {
        format!(
            "SELECT c.relname, a.attname, format_type(a.atttypid, a.atttypmod), \
             CASE WHEN t.typcategory = 'A' THEN '{ARRAY}' \
             ELSE COALESCE(NULLIF(t.typbasetype, 0), t.oid)::text END, \
             NOT a.attnotnull, \
             CASE WHEN a.attgenerated = '' THEN pg_get_expr(d.adbin, d.adrelid) END, \
             CASE WHEN a.attgenerated <> '' THEN pg_get_expr(d.adbin, d.adrelid) END, \
             a.attidentity <> '' OR pg_get_expr(d.adbin, d.adrelid) LIKE 'nextval(%', \
             col_description(c.oid, a.attnum) \
             FROM pg_catalog.pg_attribute AS a \
             JOIN pg_catalog.pg_class AS c ON c.oid = a.attrelid \
             JOIN pg_catalog.pg_namespace AS n ON n.oid = c.relnamespace \
             JOIN pg_catalog.pg_type AS t ON t.oid = a.atttypid \
             LEFT JOIN pg_catalog.pg_attrdef AS d ON d.adrelid = a.attrelid AND d.adnum = a.attnum \
             WHERE n.nspname = {}{} AND c.relkind IN ('r', 'p', 'v', 'm', 'f') \
             AND a.attnum > 0 AND NOT a.attisdropped ORDER BY c.relname, a.attnum",
            literal(schema),
            and_table(table),
        )
    }

    fn kind(&self, type_id: &str) -> Kind {
        match type_id {
            ARRAY => Kind::Array,
            id => id.parse().map_or(Kind::Other, postgres::kind),
        }
    }

    fn primary_key(&self, table: &TableName) -> String {
        format!(
            "SELECT a.attname FROM pg_catalog.pg_index AS i \
             CROSS JOIN unnest(i.indkey::int2[]) WITH ORDINALITY AS key (number, position) \
             JOIN pg_catalog.pg_attribute AS a \
             ON a.attrelid = i.indrelid AND a.attnum = key.number \
             WHERE i.indrelid = {} AND i.indisprimary AND key.position <= i.indnkeyatts \
             ORDER BY key.position",
            table_id(&table.schema, &table.name)
        )
    }

    fn indexes(&self, table: &TableName) -> String {
        format!(
            "SELECT c.relname, COALESCE(a.attname, \
             pg_get_indexdef(i.indexrelid, key.position::int4, true)) || \
             CASE WHEN i.indoption[key.position - 1] & 1 = 1 THEN ' DESC' ELSE '' END, \
             i.indisunique, i.indisprimary, m.amname, pg_get_expr(i.indpred, i.indrelid) \
             FROM pg_catalog.pg_index AS i \
             JOIN pg_catalog.pg_class AS c ON c.oid = i.indexrelid \
             JOIN pg_catalog.pg_am AS m ON m.oid = c.relam \
             CROSS JOIN unnest(i.indkey::int2[]) WITH ORDINALITY AS key (number, position) \
             LEFT JOIN pg_catalog.pg_attribute AS a ON a.attrelid = i.indrelid \
             AND a.attnum = key.number AND key.number <> 0 \
             WHERE i.indrelid = {} AND key.position <= i.indnkeyatts \
             ORDER BY NOT i.indisprimary, c.relname, key.position",
            table_id(&table.schema, &table.name)
        )
    }

    fn foreign_keys(&self, schema: &str, tables: &[&str]) -> String {
        let (source, target) = if tables.is_empty() {
            let schema = literal(schema);
            (
                format!("sn.nspname = {schema}"),
                format!("tn.nspname = {schema}"),
            )
        } else {
            let ids = table_ids(schema, tables);
            (
                format!("k.conrelid IN {ids}"),
                format!("k.confrelid IN {ids}"),
            )
        };
        format!(
            "SELECT {source}, {target}, k.oid, k.conname, \
             sn.nspname, s.relname, sa.attname, tn.nspname, t.relname, ta.attname, \
             CASE k.confupdtype {ACTIONS}, CASE k.confdeltype {ACTIONS} \
             FROM pg_catalog.pg_constraint AS k \
             CROSS JOIN unnest(k.conkey, k.confkey) WITH ORDINALITY \
             AS pair (source, target, position) \
             JOIN pg_catalog.pg_class AS s ON s.oid = k.conrelid \
             JOIN pg_catalog.pg_namespace AS sn ON sn.oid = s.relnamespace \
             JOIN pg_catalog.pg_attribute AS sa \
             ON sa.attrelid = k.conrelid AND sa.attnum = pair.source \
             JOIN pg_catalog.pg_class AS t ON t.oid = k.confrelid \
             JOIN pg_catalog.pg_namespace AS tn ON tn.oid = t.relnamespace \
             JOIN pg_catalog.pg_attribute AS ta \
             ON ta.attrelid = k.confrelid AND ta.attnum = pair.target \
             WHERE k.contype = 'f' \
             AND ({source} OR ({target} AND k.conparentid = 0)) \
             ORDER BY sn.nspname, s.relname, k.conname, k.oid, pair.position"
        )
    }

    fn create(&self, object: &Object<'_>) -> String {
        match object {
            Object::Relation(table, RelationKind::Table) => create_table(table),
            Object::Relation(table, kind) => {
                let command = match kind {
                    RelationKind::MaterializedView => "MATERIALIZED VIEW",
                    _ => "VIEW",
                };
                let name = literal(&Engine::PostgreSql.quote_table(table));
                let id = table_id(&table.schema, &table.name);
                format!(
                    "SELECT 'CREATE {command} ' || {name} || E' AS\\n' || pg_get_viewdef({id}) \
                     UNION ALL {}",
                    create_indexes(&id)
                )
            }
            Object::Routine(routine) => format!(
                "SELECT pg_get_functiondef(p.oid) FROM pg_catalog.pg_proc AS p \
                 JOIN pg_catalog.pg_namespace AS n ON n.oid = p.pronamespace \
                 WHERE n.nspname = {} AND p.proname = {} AND p.prokind <> 'a' \
                 AND pg_get_function_identity_arguments(p.oid) = {}",
                literal(&routine.schema),
                literal(&routine.name),
                literal(&routine.arguments)
            ),
            Object::Trigger(trigger) => format!(
                "SELECT pg_get_triggerdef(t.oid) || ';' FROM pg_catalog.pg_trigger AS t \
                 WHERE t.tgrelid = {} AND t.tgname = {}",
                table_id(&trigger.table.schema, &trigger.table.name),
                literal(&trigger.name)
            ),
        }
    }
}

/// Returns a query for the indexes that do not belong to a constraint.
fn create_indexes(id: &str) -> String {
    format!(
        "(SELECT pg_get_indexdef(i.indexrelid) || ';' FROM pg_catalog.pg_index AS i \
         WHERE i.indrelid = {id} AND NOT EXISTS (SELECT 1 FROM pg_catalog.pg_constraint AS k \
         WHERE k.conindid = i.indexrelid AND k.contype IN ('p', 'u', 'x')) ORDER BY 1)"
    )
}

/// Returns a query that writes the statement of a table.
fn create_table(table: &TableName) -> String {
    let id = table_id(&table.schema, &table.name);
    let name = literal(&Engine::PostgreSql.quote_table(table));
    // A column of the pseudo-type `serial` creates its own sequence.
    let columns = format!(
        "SELECT 0 AS section, a.attnum::text AS name, a.attnum::int4 AS position, \
         quote_ident(a.attname) || ' ' || \
         CASE WHEN owned.is_serial THEN CASE a.atttypid WHEN 21 THEN 'smallserial' \
         WHEN 23 THEN 'serial' ELSE 'bigserial' END \
         ELSE format_type(a.atttypid, a.atttypmod) END || \
         COALESCE(' COLLATE ' || quote_ident(l.collname), '') || \
         CASE WHEN a.attgenerated <> '' THEN ' GENERATED ALWAYS AS (' || \
         pg_get_expr(d.adbin, d.adrelid) || ')' || \
         CASE a.attgenerated WHEN 's' THEN ' STORED' ELSE ' VIRTUAL' END \
         WHEN a.attidentity = 'a' THEN ' GENERATED ALWAYS AS IDENTITY' \
         WHEN a.attidentity = 'd' THEN ' GENERATED BY DEFAULT AS IDENTITY' \
         WHEN owned.is_serial OR d.adbin IS NULL THEN '' \
         ELSE ' DEFAULT ' || pg_get_expr(d.adbin, d.adrelid) END || \
         CASE WHEN a.attnotnull THEN ' NOT NULL' ELSE '' END AS line \
         FROM pg_catalog.pg_attribute AS a \
         JOIN pg_catalog.pg_type AS t ON t.oid = a.atttypid \
         LEFT JOIN pg_catalog.pg_attrdef AS d ON d.adrelid = a.attrelid AND d.adnum = a.attnum \
         LEFT JOIN pg_catalog.pg_collation AS l \
         ON l.oid = a.attcollation AND a.attcollation <> t.typcollation \
         CROSS JOIN LATERAL (SELECT a.attidentity = '' AND a.atttypid IN (20, 21, 23) \
         AND COALESCE(pg_get_expr(d.adbin, d.adrelid) LIKE 'nextval(%', false) \
         AND pg_get_serial_sequence({name}, a.attname) IS NOT NULL AS is_serial) AS owned \
         WHERE a.attrelid = {id} AND a.attnum > 0 AND NOT a.attisdropped"
    );
    let constraints = format!(
        "SELECT strpos('puxcf', k.contype::text), k.conname::text, 0, \
         'CONSTRAINT ' || quote_ident(k.conname) || ' ' || pg_get_constraintdef(k.oid) \
         FROM pg_catalog.pg_constraint AS k \
         WHERE k.conrelid = {id} AND k.contype IN ('p', 'u', 'x', 'c', 'f')"
    );
    format!(
        "SELECT CASE WHEN c.relkind = 'f' THEN NULL ELSE 'CREATE ' || \
         CASE c.relpersistence WHEN 'u' THEN 'UNLOGGED ' ELSE '' END || 'TABLE ' || {name} || \
         CASE WHEN c.relispartition THEN ' PARTITION OF ' || \
         (SELECT i.inhparent::regclass::text FROM pg_catalog.pg_inherits AS i \
         WHERE i.inhrelid = c.oid) || ' ' || pg_get_expr(c.relpartbound, c.oid) \
         ELSE E' (\\n' || (SELECT string_agg('    ' || part.line, E',\\n' \
         ORDER BY part.section, part.position, part.name) \
         FROM ({columns} UNION ALL {constraints}) AS part) || E'\\n)' END || \
         CASE WHEN c.relkind = 'p' THEN ' PARTITION BY ' || pg_get_partkeydef(c.oid) ELSE '' END \
         || ';' END FROM pg_catalog.pg_class AS c WHERE c.oid = {id} \
         UNION ALL {} \
         UNION ALL (SELECT 'COMMENT ON ' || CASE WHEN o.objsubid = 0 THEN 'TABLE ' || {name} \
         ELSE 'COLUMN ' || {name} || '.' || quote_ident(a.attname) END || ' IS ' || \
         quote_literal(o.description) || ';' FROM pg_catalog.pg_description AS o \
         LEFT JOIN pg_catalog.pg_attribute AS a \
         ON a.attrelid = o.objoid AND a.attnum = o.objsubid AND o.objsubid > 0 \
         WHERE o.objoid = {id} AND o.classoid = 'pg_catalog.pg_class'::regclass \
         ORDER BY o.objsubid)",
        create_indexes(&id)
    )
}
