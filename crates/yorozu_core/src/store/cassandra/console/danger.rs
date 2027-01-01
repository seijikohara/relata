//! Describes what a statement can destroy.

use std::sync::Arc;

use super::{
    super::{cql, table::Table},
    script::{Name, Words},
};

/// The words that end the condition of a `DELETE`. The server reserves each one.
const CONDITION_ENDS: [&str; 6] = ["if", "insert", "update", "delete", "apply", "commit"];

/// What a `DROP` statement deletes: the word, its name for the user, and its content.
const OBJECTS: [(&str, &str, &str); 12] = [
    ("keyspace", "keyspace", " with all its tables"),
    ("schema", "keyspace", " with all its tables"),
    ("table", "table", " with all its rows"),
    ("columnfamily", "table", " with all its rows"),
    ("index", "index", ""),
    ("type", "type", ""),
    ("function", "function", ""),
    ("aggregate", "aggregate", ""),
    ("trigger", "trigger", ""),
    ("role", "role", ""),
    ("user", "user", ""),
    ("identity", "identity", ""),
];

/// Returns what a statement can destroy, as a sentence.
///
/// `find` returns the description of a table, or nothing for an unknown table.
pub(super) fn danger(
    text: &str,
    find: impl Fn(&str, &str) -> Option<Arc<Table>>,
) -> Option<String> {
    let words = Words::new(text);
    if words.is(0, "drop") {
        return Some(drop_object(&words));
    }
    if words.is(0, "truncate") {
        let start = 1 + usize::from(words.is_any(1, &["table", "columnfamily"]));
        let name = written(&words, start);
        return Some(format!(
            "The statement deletes all rows of the table {name}."
        ));
    }
    if words.is(0, "alter") {
        return alter(&words);
    }
    let is_block = words.is(0, "begin");
    (0..words.tokens.len())
        .filter(|index| words.is(*index, "delete") && (is_block || *index == 0))
        .find_map(|index| delete(&words, index, &find))
}

/// Returns a name as the user wrote it.
fn written<'a>(words: &Words<'a>, index: usize) -> &'a str {
    let name = words.name(index).map(|name| &words.text[name.range]);
    name.or_else(|| {
        // A role can have a name between single quotation marks.
        let token = words.tokens.get(index)?;
        words.text.get(token.range.clone())
    })
    .unwrap_or("without a name")
}

fn drop_object(words: &Words<'_>) -> String {
    if words.is(1, "materialized") {
        let name = written(words, words.after_if(3));
        return format!("The statement deletes the materialized view {name}.");
    }
    let object = OBJECTS.iter().find(|(word, ..)| words.is(1, word));
    let Some((_, kind, content)) = object else {
        return "The statement deletes an object of the server.".to_owned();
    };
    let name = written(words, words.after_if(2));
    format!("The statement deletes the {kind} {name}{content}.")
}

/// Describes the loss of columns, and the move of the data of a keyspace.
fn alter(words: &Words<'_>) -> Option<String> {
    let name = words.name(words.after_if(2))?;
    let written = &words.text[name.range.clone()];
    if words.is_any(1, &["keyspace", "schema"]) {
        let mut options =
            (name.next..words.tokens.len()).filter_map(|index| words.identifier(index));
        let moves = options.any(|option| option.eq_ignore_ascii_case("replication"));
        return moves.then(|| {
            format!(
                "The statement changes which servers store the rows of the keyspace {written}. \
                 Until an administrator repairs the keyspace, a request can miss rows."
            )
        });
    }
    if !words.is_any(1, &["table", "columnfamily"]) || !words.is(name.next, "drop") {
        return None;
    }
    let first = name.next + 1;
    if words.is(first, "compact") && words.is(first + 1, "storage") {
        return Some(format!(
            "The statement changes the format of the table {written}. No statement restores the \
             format."
        ));
    }
    let columns: Vec<String> = (words.after_if(first)..words.tokens.len())
        .take_while(|index| !words.is(*index, "using"))
        .filter_map(|index| words.identifier(index))
        .map(|column| cql::name(&column))
        .collect();
    let noun = if columns.len() == 1 {
        "column"
    } else {
        "columns"
    };
    let columns = columns.join(", ");
    Some(format!(
        "The statement deletes the {noun} {columns} of the table {written} with all values."
    ))
}

/// Describes a `DELETE` that can delete more than one row.
fn delete(
    words: &Words<'_>,
    index: usize,
    find: &impl Fn(&str, &str) -> Option<Arc<Table>>,
) -> Option<String> {
    let from = words.find(index..words.tokens.len(), "from")?;
    let name = words.name(from + 1)?;
    let written = &words.text[name.range.clone()];
    let keyspace = name.keyspace.as_deref();
    let Some(table) = keyspace.and_then(|keyspace| find(keyspace, &name.name)) else {
        return Some(format!(
            "The statement can delete more than one row of the table {written}."
        ));
    };
    let fixed = fixed_columns(words, &name);
    if table.key().all(|column| fixed.contains(&column.name)) {
        return None;
    }
    let key: Vec<String> = table.key().map(|column| cql::name(&column.name)).collect();
    Some(format!(
        "The condition does not set the complete primary key ({}), so the statement can delete \
         many rows of the table {written}.",
        key.join(", ")
    ))
}

/// Returns the columns that have exactly one value in the condition after a table.
fn fixed_columns(words: &Words<'_>, table: &Name) -> Vec<String> {
    let end = words.tokens.len();
    let Some(start) = words.find(table.next..end, "where") else {
        return Vec::new();
    };
    let is_end =
        |index: &usize| words.is_any(*index, &CONDITION_ENDS) || words.is_sign(*index, ";");
    let end = (start + 1..end).find(is_end).unwrap_or(end);
    (start..end)
        .filter(|index| words.is_any(*index, &["where", "and"]))
        .filter(|index| words.is_sign(index + 2, "="))
        .filter_map(|index| words.identifier(index + 1))
        .collect()
}

#[cfg(test)]
mod tests {
    use scylla::cluster::metadata::{ColumnType, NativeType};

    use super::{
        super::super::table::{Column, Role, TableKind},
        *,
    };

    /// Knows only the table `shop.orders` with the primary key `(id, "Day")`.
    fn find(keyspace: &str, name: &str) -> Option<Arc<Table>> {
        let clustering = Role::Clustering {
            position: 0,
            is_descending: false,
        };
        let columns = [
            ("id", Role::Partition(0)),
            ("Day", clustering),
            ("total", Role::Regular),
        ];
        let columns = columns.map(|(name, role)| Column {
            name: name.to_owned(),
            kind: ColumnType::Native(NativeType::Int),
            role,
            has_parts: false,
        });
        ((keyspace, name) == ("shop", "orders")).then(|| {
            Arc::new(Table {
                kind: TableKind::Table,
                lifetime: 0,
                columns: columns.into(),
            })
        })
    }

    fn check(text: &str, expected: &str) {
        assert_eq!(danger(text, find).as_deref(), Some(expected), "{text}");
    }

    #[test]
    fn a_deleted_object_has_its_name() {
        for (text, object) in [
            (
                "DROP KEYSPACE IF EXISTS shop",
                "keyspace shop with all its tables",
            ),
            ("drop schema shop", "keyspace shop with all its tables"),
            (
                "DROP /* x */ TABLE Shop.\"Or ders\"",
                "table Shop.\"Or ders\" with all its rows",
            ),
            (
                "DROP MATERIALIZED VIEW IF EXISTS shop.by_day",
                "materialized view shop.by_day",
            ),
            ("DROP INDEX shop.by_total", "index shop.by_total"),
            ("DROP USER 'ann'", "user 'ann'"),
        ] {
            check(text, &format!("The statement deletes the {object}."));
        }
        check("DROP", "The statement deletes an object of the server.");
        let all = "The statement deletes all rows of the table orders.";
        check("TRUNCATE orders", all);
        check("TRUNCATE TABLE orders", all);
    }

    #[test]
    fn a_change_of_a_table_can_delete_columns() {
        check(
            "ALTER TABLE shop.orders DROP total",
            "The statement deletes the column total of the table shop.orders with all values.",
        );
        check(
            "ALTER TABLE orders DROP IF EXISTS (total, \"Note\") USING TIMESTAMP 1",
            "The statement deletes the columns total, \"Note\" of the table orders with all values.",
        );
        check(
            "ALTER TABLE orders DROP COMPACT STORAGE",
            "The statement changes the format of the table orders. No statement restores the \
             format.",
        );
        check(
            "ALTER KEYSPACE shop WITH REPLICATION = {'class': 'SimpleStrategy'}",
            "The statement changes which servers store the rows of the keyspace shop. Until an \
             administrator repairs the keyspace, a request can miss rows.",
        );
        for text in [
            "ALTER KEYSPACE shop WITH durable_writes = true",
            "ALTER TABLE orders ADD \"drop\" int",
            "ALTER TABLE orders ALTER total DROP MASKED",
            "ALTER ROLE ann WITH LOGIN = true",
            "CREATE TABLE a (b int PRIMARY KEY)",
            "SELECT 'DROP TABLE a' FROM b",
            "INSERT INTO a (b) VALUES ('DELETE FROM a')",
            "",
        ] {
            assert_eq!(danger(text, find), None, "{text}");
        }
    }

    #[test]
    fn a_part_of_the_primary_key_deletes_many_rows() {
        let many = "The condition does not set the complete primary key (id, \"Day\"), so the \
                    statement can delete many rows of the table shop.orders.";
        for text in [
            "DELETE FROM shop.orders WHERE id = 1",
            "DELETE total FROM shop.orders WHERE id = 1 AND \"Day\" > 2",
            "DELETE FROM shop.orders WHERE id = 1 AND \"Day\" IN (1, 2)",
            "DELETE FROM shop.orders WHERE id = 1 AND day = 2",
            "DELETE FROM shop.orders WHERE id = 1 IF total = 2 AND \"Day\" = 3",
            "BEGIN BATCH DELETE FROM shop.orders WHERE id = 1 AND \"Day\" = 2; \
             DELETE FROM shop.orders WHERE id = 1; APPLY BATCH",
            "BEGIN BATCH DELETE FROM shop.orders WHERE id = 1 \
             UPDATE shop.orders SET total = 1 WHERE id = 1 AND \"Day\" = 2 APPLY BATCH",
        ] {
            check(text, many);
        }
        for text in [
            "DELETE FROM shop.orders WHERE \"Day\" = 2 AND id = 1",
            "delete total from Shop.Orders using timestamp 5 where id=1 and \"Day\"=2 if exists",
        ] {
            assert_eq!(danger(text, find), None, "{text}");
        }
        // The keyspace of the console is unknown here.
        for name in ["orders", "shop.\"Orders\"", "other.orders"] {
            check(
                &format!("DELETE FROM {name} WHERE id = 1 AND \"Day\" = 2"),
                &format!("The statement can delete more than one row of the table {name}."),
            );
        }
    }
}
