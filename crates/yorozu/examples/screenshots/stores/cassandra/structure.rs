//! Describes the keyspaces and the tables like the server.

use yorozu_core::{Data, Listing, Structure};

use super::{
    super::listing,
    Keyspaces,
    cql::{name, text},
    table::{Role, Table},
};

/// The settings of every table, as the server writes them in a statement. The comment has a
/// value of its own.
const OPTIONS: [(&str, &str); 5] = [
    ("caching", "{'keys': 'ALL', 'rows_per_partition': 'NONE'}"),
    (
        "compaction",
        "{'class': 'org.apache.cassandra.db.compaction.SizeTieredCompactionStrategy', \
         'max_threshold': '32', 'min_threshold': '4'}",
    ),
    (
        "compression",
        "{'chunk_length_in_kb': '16', 'class': \
         'org.apache.cassandra.io.compress.LZ4Compressor'}",
    ),
    ("default_time_to_live", "0"),
    ("gc_grace_seconds", "864000"),
];
/// The same settings in the form of the connection.
const SETTINGS: [(&str, &str); 4] = [
    (
        "Compaction",
        "SizeTieredCompactionStrategy, max_threshold: 32, min_threshold: 4",
    ),
    ("Compression", "LZ4Compressor, chunk_length_in_kb: 16"),
    (
        "Time before the removal of deleted rows (seconds)",
        "864000",
    ),
    ("Caching", "keys: ALL, rows_per_partition: NONE"),
];

/// A result with the names of its columns.
type Result = (Vec<String>, Vec<Vec<Data>>);

fn result(has_statement: bool, rows: Vec<Vec<String>>) -> Result {
    let columns = ["keyspace_name", "type", "name", "create_statement"];
    let count = columns.len() - usize::from(!has_statement);
    let rows = rows.into_iter();
    (
        columns[..count]
            .iter()
            .map(|name| (*name).to_owned())
            .collect(),
        rows.map(|row| row.into_iter().map(Data::Text).collect())
            .collect(),
    )
}

/// Answers `DESCRIBE KEYSPACES`.
pub fn keyspaces(keyspaces: &Keyspaces) -> Result {
    let names = keyspaces.names().into_iter();
    let rows = names.map(|name| vec![name.clone(), "keyspace".to_owned(), name]);
    result(false, rows.collect())
}

/// Answers `DESCRIBE TABLES`. Without a keyspace, the result has all tables.
pub fn tables(keyspaces: &Keyspaces, keyspace: Option<&str>) -> Result {
    let tables = keyspaces.tables.iter();
    let tables = tables.filter(|([owner, _], table)| {
        table.source.is_none() && keyspace.is_none_or(|keyspace| owner == keyspace)
    });
    let rows =
        tables.map(|([owner, name], _)| vec![owner.clone(), "table".to_owned(), name.clone()]);
    result(false, rows.collect())
}

/// Returns the views of a table.
fn views<'a>(
    keyspaces: &'a Keyspaces,
    path: &'a [String; 2],
) -> impl Iterator<Item = (&'a [String; 2], &'a Table)> {
    keyspaces
        .tables
        .iter()
        .filter(|(other, table)| other[0] == path[0] && table.source == Some(path[1].as_str()))
}

/// Answers `DESCRIBE TABLE`. The result also has the views of the table.
pub fn table(keyspaces: &Keyspaces, path: &[String; 2]) -> Result {
    let own = keyspaces.tables.get_key_value(path).into_iter();
    let rows = own.chain(views(keyspaces, path)).map(|(path, table)| {
        let kind = match table.source {
            Some(_) => "materialized_view",
            None => "table",
        };
        let [keyspace, name] = path.clone();
        vec![keyspace, kind.to_owned(), name, create(path, table)]
    });
    result(true, rows.collect())
}

/// Writes the primary key as a statement does, such as `a, b`.
fn primary_key(table: &Table) -> String {
    let names: Vec<String> = table.key().map(|column| name(column.name)).collect();
    names.join(", ")
}

/// Writes the statement that creates a table or a view.
fn create([keyspace, table_name]: &[String; 2], table: &Table) -> String {
    let target = format!("{}.{}", name(keyspace), name(table_name));
    let order: Vec<String> = table
        .clustering()
        .map(|(column, is_descending)| {
            let order = if is_descending { "DESC" } else { "ASC" };
            format!("{} {order}", name(column.name))
        })
        .collect();
    let order = match order.is_empty() {
        true => String::new(),
        false => format!("CLUSTERING ORDER BY ({})\n    AND ", order.join(", ")),
    };
    let options = [("comment", text(table.comment))].into_iter();
    let options = options.chain(OPTIONS.map(|(name, value)| (name, value.to_owned())));
    let options: Vec<String> = options
        .map(|(name, value)| format!("{name} = {value}"))
        .collect();
    let options = format!("WITH {order}{};", options.join("\n    AND "));
    if let Some(source) = table.source {
        let names = table.columns.iter().map(|column| name(column.name));
        let filled = table
            .key()
            .map(|column| format!("{} IS NOT NULL", name(column.name)));
        return format!(
            "CREATE MATERIALIZED VIEW {target} AS\n    SELECT {}\n    FROM {}.{}\n    WHERE {}\n    \
             PRIMARY KEY ({})\n {options}",
            names.collect::<Vec<_>>().join(", "),
            name(keyspace),
            name(source),
            filled.collect::<Vec<_>>().join(" AND "),
            primary_key(table),
        );
    }
    let is_single = table.key().count() == 1;
    let columns = table.columns.iter().map(|column| {
        let key = match is_single && column.role == Role::Partition {
            true => " PRIMARY KEY",
            false => "",
        };
        let role = if column.role == Role::Static {
            " static"
        } else {
            ""
        };
        format!(
            "    {} {}{role}{key}",
            name(column.name),
            column.kind.name()
        )
    });
    let columns = columns.collect::<Vec<_>>().join(",\n");
    let key = match is_single {
        true => String::new(),
        false => format!(",\n    PRIMARY KEY ({})", primary_key(table)),
    };
    format!("CREATE TABLE {target} (\n{columns}{key}\n) {options}")
}

pub fn describe(keyspaces: &Keyspaces, path: &[String; 2], table: &Table) -> Structure {
    let columns = table.columns.iter().map(|column| {
        let role = match column.role {
            Role::Partition => "Partition key",
            Role::Clustering {
                is_descending: true,
            } => "Clustering key, descending",
            Role::Clustering { .. } => "Clustering key",
            Role::Static => "Static",
            Role::Regular => "",
        };
        [column.name, column.kind.name(), role].map(str::to_owned)
    });
    let views = views(keyspaces, path);
    let views = views.map(|([_, name], view)| [name.clone(), primary_key(view)]);
    let comment = [("Comment", table.comment)].into_iter();
    let settings = comment
        .chain(SETTINGS)
        .filter(|(_, value)| !value.is_empty())
        .map(|(name, value)| [name, value].map(str::to_owned));
    let listings: [Listing; 3] = [
        listing("Columns", ["Name", "Type", "Role"], columns, None),
        listing("Materialized views", ["Name", "Primary key"], views, None),
        listing("Settings", ["Name", "Value"], settings, None),
    ];
    let (_, statements) = self::table(keyspaces, path);
    let statements = statements.iter();
    let statements = statements.filter_map(|row| row.last()?.as_text());
    Structure {
        listings: listings
            .into_iter()
            .filter(|listing| !listing.rows.is_empty())
            .collect(),
        definition: Some(statements.collect::<Vec<_>>().join("\n\n")),
    }
}
