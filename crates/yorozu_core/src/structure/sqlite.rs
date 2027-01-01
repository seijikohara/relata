//! The structure of a SQLite file.

use yorozu_sql::{Dialect, TokenKind, tokenize};

use super::{Catalog, Object, TableName};
use crate::{Engine, Kind, sqlite};

pub(super) struct Sqlite;

fn literal(text: &str) -> String {
    Engine::Sqlite.text(text)
}

/// Returns the table of a file that contains the statements of all objects.
fn objects(schema: &str) -> String {
    format!("{}.sqlite_schema", Engine::Sqlite.quote(schema))
}

/// Returns a condition for an optional table. SQLite ignores the case.
fn and_table(column: &str, table: Option<&str>) -> String {
    table.map_or_else(String::new, |table| {
        format!(" AND {column} = {} COLLATE NOCASE", literal(table))
    })
}

/// Returns whether the CREATE statement of a table has a rule for conflicts. The
/// rule `ABORT` has no effect, because SQLite also does the same without a rule.
pub(super) fn has_conflict_rule(sql: &str) -> bool {
    let tokens = tokenize(Dialect::Sqlite, sql).into_iter();
    let words: Vec<&str> = tokens
        .filter(|token| token.kind != TokenKind::Comment)
        .map(|token| &sql[token.range])
        .collect();
    words.windows(3).any(|words| {
        words[0].eq_ignore_ascii_case("ON")
            && words[1].eq_ignore_ascii_case("CONFLICT")
            && !words[2].eq_ignore_ascii_case("ABORT")
    })
}

impl Catalog for Sqlite {
    fn databases(&self) -> String {
        "SELECT name FROM pragma_database_list ORDER BY seq".to_owned()
    }

    fn schemas(&self) -> String {
        "SELECT name, name = 'temp' FROM pragma_database_list ORDER BY seq".to_owned()
    }

    fn relations(&self, schema: &str, table: Option<&str>) -> String {
        // The statistics are in a table that exists only after ANALYZE, so the
        // statement cannot read them.
        format!(
            "SELECT m.name, m.type, NULL, NULL, NULL FROM {} AS m \
             WHERE m.type IN ('table', 'view') AND m.name NOT LIKE 'sqlite!_%' ESCAPE '!'{} \
             ORDER BY m.name",
            objects(schema),
            and_table("m.name", table),
        )
    }

    fn routines(&self, _schema: &str) -> Option<String> {
        None
    }

    fn triggers(&self, schema: &str, table: Option<&str>) -> String {
        // The statement of a trigger is the only source for its time.
        format!(
            "WITH event (name, tbl_name, sql) AS (SELECT name, tbl_name, \
             upper(replace(replace(substr(sql, instr(sql, name) + length(name) + 1), \
             char(10), ' '), char(9), ' ')) || ' ' FROM {} WHERE type = 'trigger'{}) \
             SELECT name, tbl_name, CASE WHEN trim(sql) LIKE 'BEFORE %' THEN 'BEFORE' \
             WHEN trim(sql) LIKE 'INSTEAD %' THEN 'INSTEAD OF' ELSE 'AFTER' END, \
             CASE min(ifnull(nullif(instr(sql, 'INSERT '), 0), 1e9), \
             ifnull(nullif(instr(sql, 'UPDATE '), 0), 1e9), \
             ifnull(nullif(instr(sql, 'DELETE '), 0), 1e9)) \
             WHEN instr(sql, 'INSERT ') THEN 'INSERT' WHEN instr(sql, 'UPDATE ') THEN 'UPDATE' \
             ELSE 'DELETE' END FROM event ORDER BY tbl_name, name",
            objects(schema),
            and_table("tbl_name", table),
        )
    }

    fn columns(&self, schema: &str, table: Option<&str>) -> String {
        // The hidden columns 2 and 3 are generated columns. A column with the
        // type INTEGER is the number of the row if it is the primary key.
        let schema_name = literal(schema);
        format!(
            "SELECT m.name, c.name, c.type, c.type, \
             c.\"notnull\" = 0 AND NOT (c.pk = 1 AND l.wr = 1), \
             c.dflt_value, iif(c.hidden IN (2, 3), '', NULL), \
             c.pk = 1 AND upper(c.type) = 'INTEGER' AND l.wr = 0 AND NOT EXISTS \
             (SELECT 1 FROM pragma_table_xinfo(m.name, {schema_name}) AS o WHERE o.pk > 1), NULL \
             FROM {} AS m JOIN pragma_table_xinfo(m.name, {schema_name}) AS c \
             JOIN pragma_table_list(m.name) AS l ON l.schema = {schema_name} \
             WHERE m.type IN ('table', 'view') AND c.hidden <> 1 \
             AND m.name NOT LIKE 'sqlite!_%' ESCAPE '!'{} ORDER BY m.name, c.cid",
            objects(schema),
            and_table("m.name", table),
        )
    }

    fn kind(&self, type_id: &str) -> Kind {
        sqlite::kind(type_id)
    }

    fn primary_key(&self, table: &TableName) -> String {
        format!(
            "SELECT name FROM pragma_table_xinfo({}, {}) WHERE pk > 0 ORDER BY pk",
            literal(&table.name),
            literal(&table.schema)
        )
    }

    fn indexes(&self, table: &TableName) -> String {
        let schema = literal(&table.schema);
        // Only the statement of the index contains the condition.
        format!(
            "SELECT i.name, ifnull(c.name, '(expression)') || iif(c.\"desc\", ' DESC', ''), \
             i.\"unique\", i.origin = 'pk', 'btree', iif(i.partial, \
             trim(substr(m.sql, instr(upper(replace(m.sql, char(10), ' ')), ' WHERE ') + 7)), \
             NULL) FROM pragma_index_list({}, {schema}) AS i \
             JOIN pragma_index_xinfo(i.name, {schema}) AS c \
             LEFT JOIN {} AS m ON m.type = 'index' AND m.name = i.name \
             WHERE c.key ORDER BY i.origin <> 'pk', i.name, c.seqno",
            literal(&table.name),
            objects(&table.schema),
        )
    }

    fn foreign_keys(&self, schema: &str, tables: &[&str]) -> String {
        let names: Vec<String> = tables.iter().map(|table| literal(table)).collect();
        let condition = |column: &str| match names.as_slice() {
            [] => "1".to_owned(),
            names => format!("{column} COLLATE NOCASE IN ({})", names.join(", ")),
        };
        let (source, target) = (condition("m.name"), condition("f.\"table\""));
        let objects = objects(schema);
        let schema = literal(schema);
        // A reference without columns points to the primary key.
        format!(
            "SELECT {source}, {target}, m.name || '.' || f.id, '', {schema}, m.name, f.\"from\", {schema}, \
             ifnull((SELECT t.name FROM {objects} AS t \
             WHERE t.type = 'table' AND t.name = f.\"table\" COLLATE NOCASE), f.\"table\"), \
             ifnull(f.\"to\", (SELECT p.name FROM pragma_table_info(f.\"table\", {schema}) AS p \
             WHERE p.pk = f.seq + 1)), f.on_update, f.on_delete \
             FROM {objects} AS m JOIN pragma_foreign_key_list(m.name, {schema}) AS f \
             WHERE m.type = 'table' AND ({source} OR {target}) ORDER BY m.name, f.id, f.seq"
        )
    }

    fn conflict_rules(&self, table: &TableName) -> Option<String> {
        // No other object contains the rules.
        Some(format!(
            "SELECT sql FROM {} WHERE type = 'table'{}",
            objects(&table.schema),
            and_table("name", Some(&table.name)),
        ))
    }

    fn create(&self, object: &Object<'_>) -> String {
        let (schema, condition) = match object {
            Object::Relation(table, _) => (
                &table.schema,
                format!(
                    "(type IN ('table', 'view') AND name = {name}) \
                     OR (type = 'index' AND tbl_name = {name})",
                    name = literal(&table.name)
                ),
            ),
            // SQLite has no routines.
            Object::Routine(routine) => (&routine.schema, "0".to_owned()),
            Object::Trigger(trigger) => (
                &trigger.table.schema,
                format!("type = 'trigger' AND name = {}", literal(&trigger.name)),
            ),
        };
        format!(
            "SELECT sql || ';' FROM {} WHERE sql IS NOT NULL AND ({condition}) \
             ORDER BY type = 'index', name",
            objects(schema)
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_clause_of_the_table_is_a_rule_for_conflicts() {
        for definition in [
            "a TEXT UNIQUE ON CONFLICT REPLACE",
            "a INTEGER PRIMARY KEY ON CONFLICT FAIL, b TEXT",
            "a TEXT, UNIQUE (a) on\n\tconflict -- the last one stays\n ignore",
            "a TEXT NOT NULL ON/* rule */CONFLICT ROLLBACK",
            "a TEXT UNIQUE ON CONFLICT ABORT, b TEXT UNIQUE ON CONFLICT REPLACE",
        ] {
            let sql = format!("CREATE TABLE t ({definition})");
            assert!(has_conflict_rule(&sql), "{sql}");
        }
        for definition in [
            "conflict TEXT, conflict_count INTEGER",
            "a TEXT UNIQUE ON CONFLICT ABORT",
            "a TEXT -- ON CONFLICT REPLACE\n, b TEXT /* ON CONFLICT REPLACE */",
            "\"on conflict replace\" TEXT, [ON CONFLICT REPLACE] TEXT",
            "a TEXT DEFAULT 'ON CONFLICT REPLACE'",
            "conflict TEXT REFERENCES conflict ON DELETE CASCADE ON UPDATE CASCADE",
        ] {
            let sql = format!("CREATE TABLE conflict ({definition})");
            assert!(!has_conflict_rule(&sql), "{sql}");
        }
    }
}
