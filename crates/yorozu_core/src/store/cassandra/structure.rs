//! Describes a table or a materialized view.

use super::{
    CassandraStore, Place, PlaceKind, Structure,
    cql::name,
    filter::Condition,
    request::Read,
    table::{CALCULATED, Role, STORED, Schema, SchemaColumn, TableKind},
    work::Work,
};
use crate::{Control, Data, Error, Listing};

/// The settings of a table, with their names for the screen.
const SETTINGS: [(&str, &str); 6] = [
    ("comment", "Comment"),
    ("compaction", "Compaction"),
    ("compression", "Compression"),
    ("default_time_to_live", "Default time to live (seconds)"),
    (
        "gc_grace_seconds",
        "Time before the removal of deleted rows (seconds)",
    ),
    ("caching", "Caching"),
];
/// The setting with the default 0, which means that the values stay.
const LIFETIME: &str = "default_time_to_live";

impl CassandraStore {
    /// Describes a place.
    pub fn describe(&self, place: &Place, control: &Control) -> Result<Structure, Error> {
        if place.kind == PlaceKind::Namespace {
            return Ok(Structure::default());
        }
        let (schema, parts) = self.api.run(control, async |work| {
            let schema = work.schema(place).await?;
            let parts = work.parts(place, &schema).await?;
            // A plan of changes needs the types. Nothing else depends on them.
            match work
                .header(&Read::rows(place, &Condition::default(), &[], 1))
                .await
            {
                Ok(header) => {
                    self.learn(place, &schema, &header);
                }
                Err(error) => log::debug!("The types of {} are unknown: {error}", place.name()),
            }
            Ok((schema, parts))
        })?;
        let listings = [
            columns(&schema),
            indexes(&parts.indexes),
            views(&parts.views),
            settings(&parts.settings),
        ];
        Ok(Structure {
            listings: listings
                .into_iter()
                .filter(|listing| !listing.rows.is_empty())
                .collect(),
            definition: parts.definition,
        })
    }
}

/// The parts of the description beside the columns.
struct Parts {
    /// The name, the kind, and the options of each index.
    indexes: Vec<Vec<Data>>,
    /// The name and the columns of each materialized view.
    views: Vec<(String, Schema)>,
    /// The values of [`SETTINGS`] that the server has.
    settings: Vec<(&'static str, Data)>,
    definition: Option<String>,
}

impl Work<'_> {
    async fn parts(&self, place: &Place, schema: &Schema) -> Result<Parts, Error> {
        let owner = [
            ("keyspace_name", place.root()),
            ("table_name", place.name()),
        ];
        if schema.kind == TableKind::Virtual {
            let (comment, title) = SETTINGS[0];
            let read = Read::schema(CALCULATED, "tables", &[comment], &owner);
            let row = self.rows(&read).await?.into_iter().next();
            return Ok(Parts {
                indexes: Vec::new(),
                views: Vec::new(),
                settings: row
                    .and_then(|mut row| Some((title, row.pop()?)))
                    .into_iter()
                    .collect(),
                definition: None,
            });
        }
        let indexes = Read::schema(
            STORED,
            "indexes",
            &["index_name", "kind", "options"],
            &owner,
        );
        let names = SETTINGS.map(|(name, _)| name);
        let settings = match schema.kind {
            TableKind::View => {
                let owner = [("keyspace_name", place.root()), ("view_name", place.name())];
                Read::schema(STORED, "views", &names, &owner)
            }
            _ => Read::schema(STORED, "tables", &names, &owner),
        };
        let definition = Read::definition(place);
        let (indexes, settings, definition, views) = tokio::try_join!(
            self.rows(&indexes),
            self.rows(&settings),
            self.definition(&definition),
            self.views(place, schema.kind)
        )?;
        let settings = settings.into_iter().next().unwrap_or_default();
        let settings = SETTINGS.iter().zip(settings);
        let settings = settings.filter(|((name, _), value)| {
            *name != LIFETIME || value.as_integer().is_some_and(|seconds| seconds != 0)
        });
        Ok(Parts {
            indexes,
            views,
            settings: settings
                .map(|((_, title), value)| (*title, value))
                .collect(),
            definition,
        })
    }

    /// Returns the statements that create a table, its indexes, and its views.
    async fn definition(&self, read: &Read) -> Result<Option<String>, Error> {
        let mut statements = Vec::new();
        let mut start = None;
        loop {
            let answer = self.read(read, start).await?;
            let header = answer.header();
            let position = header
                .iter()
                .position(|(name, _)| name == "create_statement");
            let Some(position) = position else {
                return Ok(None);
            };
            for row in answer.values()? {
                statements.extend(row[position].as_text().map(str::to_owned));
            }
            start = answer.next;
            if start.is_none() {
                return Ok(Some(statements.join("\n\n")));
            }
        }
    }

    /// Returns the materialized views of a table.
    async fn views(&self, place: &Place, kind: TableKind) -> Result<Vec<(String, Schema)>, Error> {
        if kind != TableKind::Table {
            return Ok(Vec::new());
        }
        let owner = [("keyspace_name", place.root())];
        let columns = ["view_name", "base_table_name"];
        let read = Read::schema(STORED, "views", &columns, &owner);
        let mut views = Vec::new();
        for row in self.rows(&read).await? {
            if let [Data::Text(view), Data::Text(table)] = row.as_slice()
                && table == place.name()
            {
                let place = Place::new(PlaceKind::View, [place.root(), view.as_str()]);
                views.push((view.clone(), self.schema(&place).await?));
            }
        }
        Ok(views)
    }
}

fn listing<const N: usize>(
    title: &str,
    columns: [&str; N],
    rows: impl Iterator<Item = [String; N]>,
) -> Listing {
    Listing {
        title: title.to_owned(),
        columns: columns.map(str::to_owned).into(),
        rows: rows.map(Vec::from).collect(),
        note: None,
    }
}

fn columns(schema: &Schema) -> Listing {
    let rows = schema.columns.iter().map(|column| {
        [
            column.name.clone(),
            column.type_name.clone(),
            role(column.role).to_owned(),
        ]
    });
    listing("Columns", ["Name", "Type", "Role"], rows)
}

fn role(role: Role) -> &'static str {
    match role {
        Role::Partition(_) => "Partition key",
        Role::Clustering {
            is_descending: true,
            ..
        } => "Clustering key, descending",
        Role::Clustering { .. } => "Clustering key",
        Role::Static => "Static",
        Role::Regular => "",
    }
}

/// Lists the indexes from their names, kinds, and options.
fn indexes(indexes: &[Vec<Data>]) -> Listing {
    let rows = indexes.iter().filter_map(|row| {
        let [name, kind, options] = row.as_slice() else {
            return None;
        };
        let option = |name: &str| options.get(name).and_then(Data::as_text);
        // An index with a class of its own has the kind `CUSTOM`.
        let kind = option("class_name").or(kind.as_text()).unwrap_or_default();
        Some([
            name.as_text().unwrap_or_default().to_owned(),
            option("target").unwrap_or_default().to_owned(),
            short(kind).to_owned(),
        ])
    });
    listing("Indexes", ["Name", "Target", "Kind"], rows)
}

fn views(views: &[(String, Schema)]) -> Listing {
    let rows = views
        .iter()
        .map(|(name, schema)| [name.clone(), primary_key(&schema.columns)]);
    listing("Materialized views", ["Name", "Primary key"], rows)
}

/// Writes the primary key as a statement does, such as `(a, b), c`.
fn primary_key(columns: &[SchemaColumn]) -> String {
    let names = |is_partition: bool| -> Vec<String> {
        let key = columns.iter().filter(|column| column.role.is_key());
        let key = key.filter(|column| column.role.is_partition() == is_partition);
        key.map(|column| name(&column.name)).collect()
    };
    let (partition, mut rest) = (names(true), names(false));
    let partition = match partition.as_slice() {
        [column] => column.clone(),
        columns => format!("({})", columns.join(", ")),
    };
    rest.insert(0, partition);
    rest.join(", ")
}

fn settings(settings: &[(&'static str, Data)]) -> Listing {
    let rows = settings.iter().filter_map(|(title, value)| {
        let value = setting(value);
        (!value.is_empty()).then(|| [(*title).to_owned(), value])
    });
    listing("Settings", ["Name", "Value"], rows)
}

/// Writes a setting. The class of a setting with several parts comes first.
fn setting(value: &Data) -> String {
    match value {
        Data::Null => String::new(),
        Data::Text(text) => text.clone(),
        Data::Object(parts) => {
            let text = |value: &Data| value.as_text().unwrap_or_default().to_owned();
            let class = value
                .get("class")
                .map(|class| short(&text(class)).to_owned());
            let parts = parts.iter().filter(|(name, _)| name != "class");
            let parts = parts.map(|(name, value)| format!("{name}: {}", text(value)));
            class
                .into_iter()
                .chain(parts)
                .collect::<Vec<_>>()
                .join(", ")
        }
        value => value.to_text(),
    }
}

/// Returns the name of a class without its package.
fn short(class: &str) -> &str {
    class.rsplit('.').next().unwrap_or(class)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn column(name: &str, role: Role) -> SchemaColumn {
        SchemaColumn {
            name: name.to_owned(),
            role,
            type_name: "int".to_owned(),
        }
    }

    #[test]
    fn a_primary_key_has_the_form_of_a_statement() {
        let clustering = Role::Clustering {
            position: 0,
            is_descending: true,
        };
        let one = [column("Day", Role::Partition(0)), column("at", clustering)];
        assert_eq!(primary_key(&one), "\"Day\", at");
        let two = [
            column("a", Role::Partition(0)),
            column("b", Role::Partition(1)),
            column("c", Role::Regular),
        ];
        assert_eq!(primary_key(&two), "(a, b)");
    }

    #[test]
    fn a_setting_starts_with_its_class() {
        let value = r#"{"min": "4", "class": "org.apache.cassandra.db.SizeTiered"}"#;
        assert_eq!(setting(&Data::parse(value).unwrap()), "SizeTiered, min: 4");
        let rows = settings(&[("Comment", Data::text("")), ("TTL", Data::integer(5))]).rows;
        assert_eq!(rows, [["TTL", "5"]]);
    }

    #[test]
    fn an_index_shows_its_class() {
        let rows = [
            r#"["by_total", "COMPOSITES", {"target": "total"}]"#,
            r#"["by_text", "CUSTOM", {"target": "text", "class_name": "a.b.StorageAttachedIndex"}]"#,
        ];
        let rows = rows.map(|row| match Data::parse(row).unwrap() {
            Data::Array(row) => row,
            _ => unreachable!("the text is a list"),
        });
        assert_eq!(
            indexes(&rows).rows,
            [
                ["by_total", "total", "COMPOSITES"],
                ["by_text", "text", "StorageAttachedIndex"]
            ]
        );
    }
}
