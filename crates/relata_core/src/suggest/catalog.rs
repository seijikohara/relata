//! Keeps a copy of the names of a database.

use std::collections::{BTreeMap, HashMap};

use crate::{ColumnDefinition, Control, Engine, Error, ForeignKey, Session, TableName};

/// A copy of the schemas, the tables, the columns, and the foreign keys. The
/// copy completes names without a connection.
///
/// 1. Create the catalog with [`Self::new`], and add the names of all schemas
///    with [`Self::add_schema`].
/// 2. Read the content of the important schemas with [`Self::load`] in a
///    background thread. Call the function again after a change of a table.
/// 3. Call [`Self::suggest`] while the user types.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Catalog {
    pub(super) engine: Engine,
    pub(super) default_schemas: Vec<String>,
    pub(super) schemas: BTreeMap<String, Content>,
}

/// The tables of a schema.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(super) struct Content {
    pub tables: Vec<Table>,
    /// The positions of the tables for each name in lower case.
    names: HashMap<String, Vec<usize>>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Table {
    pub name: TableName,
    pub columns: Vec<Column>,
    /// The references from this table to other tables.
    pub keys: Vec<ForeignKey>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Column {
    pub name: String,
    pub type_name: String,
}

impl Catalog {
    /// Creates an empty catalog. A statement can use the tables of
    /// `default_schemas` without the name of the schema, for example `public` in
    /// PostgreSQL, `dbo` in SQL Server, `main` in SQLite, or the current database
    /// in MySQL.
    pub fn new(engine: Engine, default_schemas: Vec<String>) -> Self {
        let schemas = default_schemas.iter();
        Self {
            engine,
            schemas: schemas
                .map(|name| (name.clone(), Content::default()))
                .collect(),
            default_schemas,
        }
    }

    /// Adds the name of a schema. The content of a known schema stays the same.
    pub fn add_schema(&mut self, schema: &str) {
        self.schemas.entry(schema.to_owned()).or_default();
    }

    /// Replaces the content of a schema with the results of [`Session::columns`]
    /// and [`Session::foreign_keys`].
    pub fn set_schema(
        &mut self,
        schema: &str,
        tables: Vec<(TableName, Vec<ColumnDefinition>)>,
        foreign_keys: Vec<ForeignKey>,
    ) {
        let mut content = Content::default();
        for (name, columns) in tables {
            let positions = content.names.entry(name.name.to_lowercase()).or_default();
            positions.push(content.tables.len());
            let columns = columns.into_iter().map(|column| Column {
                name: column.name,
                type_name: column.type_name,
            });
            content.tables.push(Table {
                name,
                columns: columns.collect(),
                keys: Vec::new(),
            });
        }
        for key in foreign_keys {
            if let Some(index) = content.position(&key.table.name) {
                content.tables[index].keys.push(key);
            }
        }
        self.schemas.insert(schema.to_owned(), content);
    }

    /// Reads the content of a schema, and replaces the old content. The function
    /// blocks until the server answers, so call it outside the main thread.
    ///
    /// # Errors
    ///
    /// Returns an error if the server does not answer, or if `control` canceled
    /// the operation. The content then stays the same.
    pub fn load(
        &mut self,
        session: &Session,
        schema: &str,
        control: &Control,
    ) -> Result<(), Error> {
        let tables = session.columns(schema, control)?;
        let foreign_keys = session.foreign_keys(schema, control)?;
        self.set_schema(schema, tables, foreign_keys);
        Ok(())
    }

    /// Finds a table. `qualifiers` are the names before the table in a statement.
    pub(super) fn table(&self, qualifiers: &[String], name: &str) -> Option<&Table> {
        let find = |content: &'_ Content| content.position(name);
        match qualifiers.last() {
            Some(schema) => {
                let (_, content) = self.schema(schema)?;
                find(content).map(|index| &content.tables[index])
            }
            None => self.default_schemas.iter().find_map(|schema| {
                let content = self.schemas.get(schema)?;
                find(content).map(|index| &content.tables[index])
            }),
        }
    }

    /// Finds a schema. An exact name has priority over a name with another case.
    pub(super) fn schema(&self, name: &str) -> Option<(&String, &Content)> {
        let mut schemas = self.schemas.iter();
        self.schemas
            .get_key_value(name)
            .or_else(|| schemas.find(|(schema, _)| schema.eq_ignore_ascii_case(name)))
    }
}

impl Content {
    /// Finds a table. An exact name has priority over a name with another case.
    fn position(&self, name: &str) -> Option<usize> {
        let positions = self.names.get(&name.to_lowercase())?;
        let mut exact = positions.iter();
        exact
            .find(|&&index| self.tables[index].name.name == name)
            .or(positions.first())
            .copied()
    }
}
