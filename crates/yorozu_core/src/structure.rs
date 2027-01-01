//! Reads the structure of a database.

mod distant;
mod mysql;
mod postgres;
mod sql_server;
mod sqlite;

use serde::{Deserialize, Serialize};

use crate::{Control, Engine, Error, Kind, Row, Session, Value, link::Answer};

/// The name of a table or of a view.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct TableName {
    /// The schema. MySQL uses the database as the schema, and SQLite uses the
    /// name of the attached file, such as `main`.
    pub schema: String,
    /// The name without quotation marks.
    pub name: String,
}

/// Writes `schema.name` for the screen.
impl std::fmt::Display for TableName {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(formatter, "{}.{}", self.schema, self.name)
    }
}

/// A group of tables.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Schema {
    /// The name.
    pub name: String,
    /// Whether the server created the schema for itself.
    pub is_system: bool,
}

/// The kind of a [`Relation`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum RelationKind {
    /// A table with rows.
    Table,
    /// A stored statement.
    View,
    /// A view that stores its rows.
    MaterializedView,
}

/// A table or a view in the list of a schema.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Relation {
    /// The name.
    pub name: TableName,
    /// The kind.
    pub kind: RelationKind,
    /// The comment of the owner.
    pub comment: Option<String>,
    /// The number of rows according to the statistics of the server.
    pub estimated_rows: Option<u64>,
    /// The size on the disk with the indexes.
    pub size_bytes: Option<u64>,
}

/// The kind of a [`Routine`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum RoutineKind {
    /// Returns a value or rows.
    Function,
    /// Runs with `CALL` or `EXECUTE`.
    Procedure,
}

/// A function or a procedure.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Routine {
    /// The schema.
    pub schema: String,
    /// The name.
    pub name: String,
    /// The kind.
    pub kind: RoutineKind,
    /// The names and the types of the arguments. PostgreSQL can have more than
    /// one function with the same name and with other arguments.
    pub arguments: String,
    /// The type of the result.
    pub returns: Option<String>,
}

/// A trigger of a table.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Trigger {
    /// The name.
    pub name: String,
    /// The table that starts the trigger.
    pub table: TableName,
    /// The time and the changes, such as `BEFORE INSERT OR UPDATE`.
    pub event: String,
}

/// Everything about a table or a view except its rows.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TableStructure {
    /// The name.
    pub name: TableName,
    /// The kind.
    pub kind: RelationKind,
    /// The comment of the owner.
    pub comment: Option<String>,
    /// The columns in the order of the table.
    pub columns: Vec<ColumnDefinition>,
    /// The names of the columns of the primary key.
    pub primary_key: Vec<String>,
    /// The indexes, including the index of the primary key.
    pub indexes: Vec<Index>,
    /// The references from this table to other tables.
    pub foreign_keys: Vec<ForeignKey>,
    /// The references from other tables to this table.
    pub referenced_by: Vec<ForeignKey>,
    /// The references behind `ON UPDATE CASCADE` that lose their values after a
    /// new key of this table.
    pub distant_references: Vec<DistantReference>,
    /// The triggers.
    pub triggers: Vec<Trigger>,
    /// Whether a SQLite table has a rule for conflicts. With a rule such as
    /// `UNIQUE ON CONFLICT REPLACE`, SQLite deletes another row during an
    /// insertion or a change. The value is always `false` for the other databases.
    pub has_conflict_rules: bool,
}

impl TableStructure {
    /// Returns the column with this name.
    pub fn column(&self, name: &str) -> Option<&ColumnDefinition> {
        self.columns.iter().find(|column| column.name == name)
    }
}

/// The definition of a column.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ColumnDefinition {
    /// The name.
    pub name: String,
    /// The complete type, such as `varchar(20)`.
    pub type_name: String,
    /// The group of the type.
    pub kind: Kind,
    /// Whether the column accepts NULL.
    pub is_nullable: bool,
    /// The default value as an SQL expression.
    pub default: Option<String>,
    /// The expression of a generated column. SQLite does not return the
    /// expression, so the text is empty.
    pub generated: Option<String>,
    /// Whether the server creates a new number for each row.
    pub is_auto_increment: bool,
    /// The comment of the owner.
    pub comment: Option<String>,
}

/// An index.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Index {
    /// The name.
    pub name: String,
    /// The columns or the expressions. The length of a prefix and the order
    /// `DESC` follow the name.
    pub columns: Vec<String>,
    /// Whether two rows cannot have the same values.
    pub is_unique: bool,
    /// Whether the index belongs to the primary key.
    pub is_primary: bool,
    /// The method, such as `btree`.
    pub method: String,
    /// The condition of an index for a part of the rows.
    pub condition: Option<String>,
}

/// A reference from a table to another table.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ForeignKey {
    /// The name. SQLite does not return the name, so the text is empty.
    pub name: String,
    /// The table with the reference.
    pub table: TableName,
    /// The columns with the reference.
    pub columns: Vec<String>,
    /// The table that the reference points to.
    pub target: TableName,
    /// The columns that the reference points to, in the same order.
    pub target_columns: Vec<String>,
    /// What happens if the key of the target changes, such as `CASCADE`.
    pub on_update: String,
    /// What happens if the row of the target is deleted.
    pub on_delete: String,
}

/// The actions of a reference that replace its values after a new key. An action
/// such as `CASCADE` keeps the relation between the rows.
pub(crate) const REPLACEMENTS: [&str; 2] = ["SET NULL", "SET DEFAULT"];

/// A reference to a table that changes together with the first table, because the
/// tables between them have `ON UPDATE CASCADE`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DistantReference {
    /// The column of the first table whose new value reaches the reference.
    pub column: String,
    /// The reference with the action `SET NULL` or `SET DEFAULT`.
    pub key: ForeignKey,
}

/// An object with a CREATE statement.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Object<'a> {
    /// A table or a view.
    Relation(&'a TableName, RelationKind),
    /// A function or a procedure.
    Routine(&'a Routine),
    /// A trigger.
    Trigger(&'a Trigger),
}

/// The statements that read the structure. Each kind of database returns the
/// same columns, so the rest of this module does not know the kind.
trait Catalog {
    /// Returns the name.
    fn databases(&self) -> String;

    /// Returns the name, and whether it is a schema of the system.
    fn schemas(&self) -> String;

    /// Returns the name, the kind, the comment, the number of rows, and the
    /// size. The kind is `table`, `view`, or `materialized view`.
    fn relations(&self, schema: &str, table: Option<&str>) -> String;

    /// Returns the name, `function` or `procedure`, the arguments, and the type
    /// of the result. Returns `None` if the database has no routines.
    fn routines(&self, schema: &str) -> Option<String>;

    /// Returns the name, the table, the time, and one change. A trigger with
    /// more than one change has more than one row.
    fn triggers(&self, schema: &str, table: Option<&str>) -> String;

    /// Returns the table, the name, the type, the text for [`Self::kind`],
    /// whether the column accepts NULL, the default, the expression, whether
    /// the server creates numbers, and the comment.
    fn columns(&self, schema: &str, table: Option<&str>) -> String;

    /// Returns the kind of a type.
    fn kind(&self, type_id: &str) -> Kind;

    /// Returns the name of the column for each column of the primary key.
    fn primary_key(&self, table: &TableName) -> String;

    /// Returns the name, one column, whether the index is unique, whether it is
    /// the primary key, the method, and the condition.
    fn indexes(&self, table: &TableName) -> String;

    /// Returns whether one of the tables has the reference, whether one is the
    /// target, the identifier, the name, the schema, the table, one column, the
    /// schema, the table, and the column of the target, and the two actions.
    /// Without tables, the two answers apply to all tables of the schema.
    fn foreign_keys(&self, schema: &str, tables: &[&str]) -> String;

    /// Returns the CREATE statement of a table that can contain rules for
    /// conflicts. Only SQLite has the rules.
    fn conflict_rules(&self, _table: &TableName) -> Option<String> {
        None
    }

    /// Returns the CREATE statement in the first column of all rows.
    fn create(&self, object: &Object<'_>) -> String;
}

/// All functions block until the server answers, so call them outside the main
/// thread.
impl Session {
    fn catalog(&self) -> Box<dyn Catalog> {
        match self.engine() {
            Engine::MySql => Box::new(mysql::MySql::new(self.info())),
            Engine::PostgreSql => Box::new(postgres::PostgreSql),
            Engine::Sqlite => Box::new(sqlite::Sqlite),
            Engine::SqlServer => Box::new(sql_server::SqlServer),
        }
    }

    /// Returns the databases that the user can connect to. In MySQL, the
    /// schemas of a connection are the same databases.
    ///
    /// # Errors
    ///
    /// Returns an error if the server does not answer, or if `control` canceled
    /// the operation.
    pub fn databases(&self, control: &Control) -> Result<Vec<String>, Error> {
        let answer = self.fetch(self.catalog().databases(), control)?;
        Ok(answer.rows.iter().map(|row| text(row, 0)).collect())
    }

    /// Returns the schemas of the connected database.
    ///
    /// # Errors
    ///
    /// See [`Self::databases`].
    pub fn schemas(&self, control: &Control) -> Result<Vec<Schema>, Error> {
        let answer = self.fetch(self.catalog().schemas(), control)?;
        Ok(answer
            .rows
            .iter()
            .map(|row| Schema {
                name: text(row, 0),
                is_system: flag(row, 1),
            })
            .collect())
    }

    /// Returns the tables and the views of a schema.
    ///
    /// # Errors
    ///
    /// See [`Self::databases`].
    pub fn relations(&self, schema: &str, control: &Control) -> Result<Vec<Relation>, Error> {
        let answer = self.fetch(self.catalog().relations(schema, None), control)?;
        Ok(relations(schema, &answer))
    }

    /// Returns the functions and the procedures of a schema.
    ///
    /// # Errors
    ///
    /// See [`Self::databases`].
    pub fn routines(&self, schema: &str, control: &Control) -> Result<Vec<Routine>, Error> {
        let Some(statement) = self.catalog().routines(schema) else {
            return Ok(Vec::new());
        };
        let answer = self.fetch(statement, control)?;
        Ok(answer
            .rows
            .iter()
            .map(|row| Routine {
                schema: schema.to_owned(),
                name: text(row, 0),
                kind: match text(row, 1).as_str() {
                    "procedure" => RoutineKind::Procedure,
                    _ => RoutineKind::Function,
                },
                arguments: text(row, 2),
                returns: optional(row, 3),
            })
            .collect())
    }

    /// Returns the triggers of all tables of a schema.
    ///
    /// # Errors
    ///
    /// See [`Self::databases`].
    pub fn triggers(&self, schema: &str, control: &Control) -> Result<Vec<Trigger>, Error> {
        let answer = self.fetch(self.catalog().triggers(schema, None), control)?;
        Ok(triggers(schema, &answer))
    }

    /// Returns the columns of all tables and views of a schema, for example to
    /// complete names in an editor.
    ///
    /// # Errors
    ///
    /// See [`Self::databases`].
    pub fn columns(
        &self,
        schema: &str,
        control: &Control,
    ) -> Result<Vec<(TableName, Vec<ColumnDefinition>)>, Error> {
        let catalog = self.catalog();
        let answer = self.fetch(catalog.columns(schema, None), control)?;
        Ok(columns(schema, &answer, catalog.as_ref()))
    }

    /// Returns the references from all tables of a schema to other tables.
    ///
    /// # Errors
    ///
    /// See [`Self::databases`].
    pub fn foreign_keys(&self, schema: &str, control: &Control) -> Result<Vec<ForeignKey>, Error> {
        let answer = self.fetch(self.catalog().foreign_keys(schema, &[]), control)?;
        let keys = foreign_keys(&answer).into_iter();
        Ok(keys
            .filter_map(|(is_source, _, key)| is_source.then_some(key))
            .collect())
    }

    /// Reads everything about a table or a view.
    ///
    /// The function runs several statements one after the other. MySQL 5.7
    /// searches all tables of the server for references to the table.
    ///
    /// # Errors
    ///
    /// Returns [`Error::NotPossible`] if the table does not exist. See
    /// [`Self::databases`] for the other errors.
    pub fn table(&self, name: &TableName, control: &Control) -> Result<TableStructure, Error> {
        let catalog = self.catalog();
        let fetch = |statement: String| self.fetch(statement, control);
        let (schema, table) = (name.schema.as_str(), Some(name.name.as_str()));

        let answer = fetch(catalog.relations(schema, table))?;
        let Some(relation) = relations(schema, &answer).into_iter().next() else {
            return Err(Error::NotPossible(format!(
                "The table {name} does not exist. Refresh the list of tables."
            )));
        };
        let answer = fetch(catalog.columns(schema, table))?;
        let columns = columns(schema, &answer, catalog.as_ref())
            .into_iter()
            .flat_map(|(_, columns)| columns)
            .collect();
        let mut structure = TableStructure {
            name: relation.name,
            kind: relation.kind,
            comment: relation.comment,
            columns,
            primary_key: Vec::new(),
            indexes: Vec::new(),
            foreign_keys: Vec::new(),
            referenced_by: Vec::new(),
            distant_references: Vec::new(),
            triggers: triggers(schema, &fetch(catalog.triggers(schema, table))?),
            has_conflict_rules: false,
        };
        if structure.kind == RelationKind::View {
            return Ok(structure);
        }
        structure.primary_key = fetch(catalog.primary_key(name))?
            .rows
            .iter()
            .map(|row| text(row, 0))
            .collect();
        structure.indexes = indexes(&fetch(catalog.indexes(name))?);
        if let Some(statement) = catalog.conflict_rules(name) {
            let answer = fetch(statement)?;
            let mut statements = answer.rows.iter().map(|row| text(row, 0));
            structure.has_conflict_rules = statements.any(|sql| sqlite::has_conflict_rule(&sql));
        }
        for (is_source, is_target, key) in
            foreign_keys(&fetch(catalog.foreign_keys(schema, &[&name.name]))?)
        {
            if is_target {
                structure.referenced_by.push(key.clone());
            }
            if is_source {
                structure.foreign_keys.push(key);
            }
        }
        structure.distant_references =
            distant::find(&structure.referenced_by, |schema, tables| {
                let answer = fetch(catalog.foreign_keys(schema, tables))?;
                let keys = foreign_keys(&answer).into_iter();
                Ok::<_, Error>(
                    keys.filter_map(|(_, is_target, key)| is_target.then_some(key))
                        .collect(),
                )
            })?;
        Ok(structure)
    }

    /// Returns the statements that create an object again.
    ///
    /// PostgreSQL and SQL Server do not store the statement of a table, so
    /// Yorozu writes it. The owner, the privileges, and the storage options are
    /// not part of the statement.
    ///
    /// # Errors
    ///
    /// Returns [`Error::NotPossible`] if the server does not show the
    /// definition. See [`Self::databases`] for the other errors.
    pub fn create_statement(
        &self,
        object: &Object<'_>,
        control: &Control,
    ) -> Result<String, Error> {
        let catalog = self.catalog();
        let answer = self.fetch(catalog.create(object), control)?;
        // MySQL returns the name and the settings next to the statement.
        let index = answer
            .columns
            .iter()
            .position(|column| {
                column.name.starts_with("Create ") || column.name == "SQL Original Statement"
            })
            .unwrap_or(0);
        let mut lines = answer.rows.iter().map(|row| optional(row, index));
        // The first row is NULL if the definition is secret.
        let Some(first) = lines.next().flatten() else {
            return Err(Error::NotPossible(
                "The server does not show the definition. The object does not exist, or your user \
                 has no permission to read the definition."
                    .to_owned(),
            ));
        };
        let lines: Vec<String> = std::iter::once(first).chain(lines.flatten()).collect();
        Ok(lines.join("\n"))
    }
}

fn text(row: &Row, index: usize) -> String {
    optional(row, index).unwrap_or_default()
}

/// Returns `None` for NULL and for an empty text.
fn optional(row: &Row, index: usize) -> Option<String> {
    row.get(index)
        .filter(|value| !value.is_null())
        .map(Value::to_string)
        .filter(|text| !text.is_empty())
}

fn count(row: &Row, index: usize) -> Option<u64> {
    optional(row, index)?.parse().ok()
}

fn flag(row: &Row, index: usize) -> bool {
    matches!(
        row.get(index),
        Some(Value::Bool(true) | Value::Integer(1..))
    )
}

fn relations(schema: &str, answer: &Answer) -> Vec<Relation> {
    answer
        .rows
        .iter()
        .map(|row| Relation {
            name: TableName {
                schema: schema.to_owned(),
                name: text(row, 0),
            },
            kind: match text(row, 1).as_str() {
                "view" => RelationKind::View,
                "materialized view" => RelationKind::MaterializedView,
                _ => RelationKind::Table,
            },
            comment: optional(row, 2),
            estimated_rows: count(row, 3),
            size_bytes: count(row, 4),
        })
        .collect()
}

fn triggers(schema: &str, answer: &Answer) -> Vec<Trigger> {
    let mut triggers: Vec<Trigger> = Vec::new();
    for row in &answer.rows {
        let (name, table) = (text(row, 0), text(row, 1));
        match triggers.last_mut() {
            Some(last) if last.name == name && last.table.name == table => {
                last.event.push_str(" OR ");
                last.event.push_str(&text(row, 3));
            }
            _ => triggers.push(Trigger {
                name,
                table: TableName {
                    schema: schema.to_owned(),
                    name: table,
                },
                event: format!("{} {}", text(row, 2), text(row, 3)),
            }),
        }
    }
    triggers
}

fn columns(
    schema: &str,
    answer: &Answer,
    catalog: &dyn Catalog,
) -> Vec<(TableName, Vec<ColumnDefinition>)> {
    let mut tables: Vec<(TableName, Vec<ColumnDefinition>)> = Vec::new();
    for row in &answer.rows {
        let table = text(row, 0);
        let column = ColumnDefinition {
            name: text(row, 1),
            type_name: text(row, 2),
            kind: catalog.kind(&text(row, 3)),
            is_nullable: flag(row, 4),
            default: optional(row, 5),
            // An empty text also marks a generated column.
            generated: row
                .get(6)
                .filter(|value| !value.is_null())
                .map(Value::to_string),
            is_auto_increment: flag(row, 7),
            comment: optional(row, 8),
        };
        match tables.last_mut() {
            Some((last, columns)) if last.name == table => columns.push(column),
            _ => {
                let name = TableName {
                    schema: schema.to_owned(),
                    name: table,
                };
                tables.push((name, vec![column]));
            }
        }
    }
    tables
}

fn indexes(answer: &Answer) -> Vec<Index> {
    let mut indexes: Vec<Index> = Vec::new();
    for row in &answer.rows {
        let name = text(row, 0);
        match indexes.last_mut() {
            Some(last) if last.name == name => last.columns.push(text(row, 1)),
            _ => indexes.push(Index {
                name,
                columns: vec![text(row, 1)],
                is_unique: flag(row, 2),
                is_primary: flag(row, 3),
                method: text(row, 4).to_lowercase(),
                condition: optional(row, 5),
            }),
        }
    }
    indexes
}

/// Returns whether the table has the reference, whether it is the target, and
/// the reference.
fn foreign_keys(answer: &Answer) -> Vec<(bool, bool, ForeignKey)> {
    let mut keys: Vec<(bool, bool, ForeignKey)> = Vec::new();
    let mut last_id = String::new();
    for row in &answer.rows {
        let id = text(row, 2);
        if id == last_id
            && let Some((_, _, last)) = keys.last_mut()
        {
            last.columns.push(text(row, 6));
            last.target_columns.push(text(row, 9));
            continue;
        }
        last_id = id;
        keys.push((
            flag(row, 0),
            flag(row, 1),
            ForeignKey {
                name: text(row, 3),
                table: TableName {
                    schema: text(row, 4),
                    name: text(row, 5),
                },
                columns: vec![text(row, 6)],
                target: TableName {
                    schema: text(row, 7),
                    name: text(row, 8),
                },
                target_columns: vec![text(row, 9)],
                on_update: text(row, 10),
                on_delete: text(row, 11),
            },
        ));
    }
    keys
}
