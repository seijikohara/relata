//! Writes the statements for the changes of the user.
//!
//! Every statement compares the values that the user saw, so a change of another user is not
//! lost. The server then uses a transaction for the row.

use super::{
    Document, DocumentChange, Place, PlaceKind,
    cql::name,
    literal,
    request::{Read, target},
    table::{Column, Role, Table, TableKind},
    value::is_empty,
};
use crate::{Data, Error, Fields, data::field};

const NEW_KEY: &str = "Yorozu cannot change the primary key of a row. Insert a new row, and \
                       delete the old one.";

/// The statements for one change.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Draft {
    /// A replacement can need two statements. The other changes need one.
    pub steps: Vec<Step>,
    /// What the user has to know, as sentences.
    pub notes: Vec<String>,
    /// The name of the row for an explanation.
    pub subject: String,
    /// Whether the change adds a row.
    pub is_insert: bool,
}

/// One statement of a change.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Step {
    pub text: String,
    /// Reads the changed row, or a row of the changed partition.
    pub row: Read,
    /// The change that restores the state before the whole change, after the server performed
    /// the steps up to the current one.
    pub undo: DocumentChange,
}

/// Prepares the changes. A change without a difference has no draft.
pub(super) fn drafts(
    place: &Place,
    table: &Table,
    changes: &[DocumentChange],
) -> Result<Vec<Option<Draft>>, Error> {
    check_table(place, table)?;
    let drafts = changes.iter().map(|change| match change {
        DocumentChange::Insert(value) => insert(place, table, value).map(Some),
        DocumentChange::Replace { before, after } => replace(place, table, before, after),
        DocumentChange::Delete(document) => delete(place, table, document).map(Some),
    });
    drafts.collect()
}

/// Returns whether a keyspace belongs to the server.
pub(super) fn is_system(keyspace: &str) -> bool {
    keyspace == "system" || keyspace.starts_with("system_")
}

fn refuse<T>(reason: impl Into<String>) -> Result<T, Error> {
    Err(Error::NotPossible(reason.into()))
}

/// Refuses a table that the server or its own rules protect.
fn check_table(place: &Place, table: &Table) -> Result<(), Error> {
    if table.kind == TableKind::View || place.kind == PlaceKind::View {
        return refuse(
            "The server calculates the rows of a materialized view. Change the rows of its table \
             instead.",
        );
    }
    if table.kind == TableKind::Virtual {
        return refuse("The server calculates the rows of a virtual table.");
    }
    if is_system(place.root()) {
        return refuse(
            "The table belongs to the server. Send a statement in a console if you have to \
             change it.",
        );
    }
    if let Some(counter) = table.columns.iter().find(|column| column.is_counter()) {
        let column = name(&counter.name);
        return refuse(format!(
            "The server can only add to a counter. Run a statement such as UPDATE {} SET {column} \
             = {column} + 1 WHERE … in a console.",
            target(place)
        ));
    }
    Ok(())
}

fn is_static(column: &Column) -> bool {
    column.role == Role::Static
}

/// Returns the content for a copy of a row, without the values that belong to the partition.
pub(super) fn copy(table: &Table, value: &Data) -> Data {
    let Data::Object(fields) = value else {
        return value.clone();
    };
    let is_own = |name: &str| !table.column(name).is_some_and(is_static);
    let fields = fields.iter().filter(|(name, _)| is_own(name));
    Data::Object(fields.cloned().collect())
}

/// The columns of a table with the values of a row.
struct Content<'a> {
    table: &'a Table,
    /// One value for each column. An empty collection that the server cannot store is null.
    values: Vec<Data>,
}

impl<'a> Content<'a> {
    fn read(table: &'a Table, value: &Data) -> Result<Self, Error> {
        let Data::Object(fields) = value else {
            return refuse("A row is an object with the names of the columns.");
        };
        for (index, (field, _)) in fields.iter().enumerate() {
            if table.column(field).is_none() {
                return refuse(format!("The table has no column {field}."));
            }
            if fields[..index].iter().any(|(other, _)| other == field) {
                return refuse(format!("The row has more than one value for {field}."));
            }
        }
        let columns = table.columns.iter();
        let values = columns.map(|column| match field(fields, &column.name) {
            Some(value) if column.has_parts && is_empty(value, &column.kind) => Data::Null,
            Some(value) => value.clone(),
            None => Data::Null,
        });
        Ok(Self {
            table,
            values: values.collect(),
        })
    }

    fn columns(&self) -> impl Iterator<Item = (&'a Column, &Data)> {
        self.table.columns.iter().zip(&self.values)
    }

    /// Returns the values of the primary key.
    fn key(&self) -> Result<Vec<(&'a Column, &Data)>, Error> {
        let key: Vec<_> = self
            .columns()
            .filter(|(column, _)| column.role.is_key())
            .collect();
        match key.iter().find(|(_, value)| **value == Data::Null) {
            Some((column, _)) => refuse(format!(
                "The column {} is a part of the primary key, so it needs a value.",
                column.name
            )),
            None => Ok(key),
        }
    }

    fn value(&self) -> Data {
        let fields = self.columns();
        let fields = fields.map(|(column, value)| (column.name.clone(), value.clone()));
        Data::Object(fields.collect())
    }

    fn document(&self) -> Document {
        document(self.table, self.value())
    }

    /// Returns the values with other ones for some columns.
    fn with(&self, changes: &[Difference<'_>]) -> Self {
        let values = self.columns().map(|(column, value)| {
            let change = changes.iter().find(|change| change.column == column);
            change.map_or(value, |change| change.after).clone()
        });
        Self {
            table: self.table,
            values: values.collect(),
        }
    }
}

/// A column that gets another value.
#[derive(Clone, Copy)]
struct Difference<'a> {
    column: &'a Column,
    before: &'a Data,
    after: &'a Data,
}

/// Creates the document for a row.
pub(super) fn document(table: &Table, value: Data) -> Document {
    let fields: &[(String, Data)] = value.fields().map_or(&[], Fields::as_slice);
    let key = table.key().map(|column| {
        let value = fields.iter().find(|(name, _)| *name == column.name);
        let value = value.map_or(Data::Null, |(_, value)| value.clone());
        (column.name.clone(), value)
    });
    Document {
        id: Data::Object(key.collect()),
        value,
        version: None,
    }
}

fn write(column: &Column, value: &Data) -> Result<String, Error> {
    literal::write(value, &column.kind)
        .map_err(|reason| Error::NotPossible(format!("{}: {reason}", column.name)))
}

fn equal(column: &Column, value: &Data) -> Result<String, Error> {
    Ok(format!(
        "{} = {}",
        name(&column.name),
        write(column, value)?
    ))
}

/// Combines the comparisons of columns.
fn all<'a>(
    columns: impl IntoIterator<Item = (&'a Column, &'a Data)>,
    separator: &str,
) -> Result<String, Error> {
    let columns = columns.into_iter();
    let parts: Result<Vec<_>, _> = columns
        .map(|(column, value)| equal(column, value))
        .collect();
    Ok(parts?.join(separator))
}

/// Prepares the read of a row or of a partition.
fn row(place: &Place, key: &[(&Column, &Data)]) -> Result<Read, Error> {
    let column = key.first().map_or("", |(column, _)| &column.name);
    let key = all(key.iter().copied(), " AND ")?;
    Ok(Read::settled(place, column, &key))
}

fn subject(key: &[(&Column, &Data)]) -> Result<String, Error> {
    Ok(format!("the row {}", all(key.iter().copied(), ", ")?))
}

fn insert(place: &Place, table: &Table, value: &Data) -> Result<Draft, Error> {
    let content = Content::read(table, value)?;
    let key = content.key()?;
    let subject = subject(&key)?;
    let present = content.columns().filter(|(_, value)| **value != Data::Null);
    let present: Vec<_> = present.collect();
    // `IF NOT EXISTS` examines only the row, so the server would replace the value of all rows
    // without a comparison.
    if let Some((column, _)) = present.iter().find(|(column, _)| is_static(column)) {
        return refuse(format!(
            "The column {} is static, so its value belongs to all rows with the same partition \
             key. Add the row without the value, and change the column afterwards.",
            column.name
        ));
    }
    let names: Vec<String> = present
        .iter()
        .map(|(column, _)| name(&column.name))
        .collect();
    let values = present.iter().map(|(column, value)| write(column, value));
    let values: Vec<String> = values.collect::<Result<_, _>>()?;
    Ok(Draft {
        steps: vec![Step {
            text: format!(
                "INSERT INTO {} ({}) VALUES ({}) IF NOT EXISTS",
                target(place),
                names.join(", "),
                values.join(", ")
            ),
            row: row(place, &key)?,
            undo: DocumentChange::Delete(content.document()),
        }],
        notes: lifetime_note(table),
        subject,
        is_insert: true,
    })
}

fn replace(
    place: &Place,
    table: &Table,
    before: &Document,
    after: &Data,
) -> Result<Option<Draft>, Error> {
    let before = Content::read(table, &before.value)?;
    let after = Content::read(table, after)?;
    let mut changes = Vec::new();
    for ((column, before), (_, after)) in before.columns().zip(after.columns()) {
        // The user can write the same value in another way.
        if before != after && write(column, before)? != write(column, after)? {
            changes.push(Difference {
                column,
                before,
                after,
            });
        }
    }
    if changes.is_empty() {
        return Ok(None);
    }
    if changes.iter().any(|change| change.column.role.is_key()) {
        return refuse(NEW_KEY);
    }
    let key = before.key().map_err(|_| no_row())?;
    let (shared, own): (Vec<_>, Vec<_>) = changes
        .iter()
        .copied()
        .partition(|change| is_static(change.column));
    let mut notes = match changes.iter().any(|change| *change.after != Data::Null) {
        true => lifetime_note(table),
        false => Vec::new(),
    };
    let mut steps = Vec::new();
    let update = |key: &[(&Column, &Data)], changes: &[Difference<'_>], proof: &str| {
        let values = changes.iter().map(|change| (change.column, change.after));
        let conditions = changes.iter().map(|change| (change.column, change.before));
        let text = format!(
            "UPDATE {} SET {} WHERE {} IF {}{proof}",
            target(place),
            all(values, ", ")?,
            all(key.iter().copied(), " AND ")?,
            all(conditions, " AND ")?,
        );
        Ok::<_, Error>(text)
    };
    if !own.is_empty() {
        let proof = existence(&before, &own, Role::Regular);
        if proof.is_none() {
            notes.push(
                "The row has no values outside its primary key. If another user deletes the row \
                 first, the change creates it again."
                    .to_owned(),
            );
        }
        steps.push(Step {
            text: update(&key, &own, &proof.unwrap_or_default())?,
            row: row(place, &key)?,
            undo: DocumentChange::Replace {
                before: before.with(&own).document(),
                after: before.value(),
            },
        });
    }
    if let Some(first) = shared.first() {
        let partition = key.iter().copied();
        let partition = partition.filter(|(column, _)| matches!(column.role, Role::Partition(_)));
        let partition: Vec<_> = partition.collect();
        notes.push(shared_note(first.column));
        let proof = existence(&before, &shared, Role::Static);
        // With two statements, the first one refuses a deleted row.
        if proof.is_none() && own.is_empty() {
            notes.push(
                "The partition has no other static values. If another user deletes all its rows \
                 first, the change creates it again."
                    .to_owned(),
            );
        }
        steps.push(Step {
            text: update(&partition, &shared, &proof.unwrap_or_default())?,
            row: row(place, &partition)?,
            undo: DocumentChange::Replace {
                before: after.document(),
                after: before.value(),
            },
        });
    }
    Ok(Some(Draft {
        steps,
        notes,
        subject: subject(&key)?,
        is_insert: false,
    }))
}

/// Returns the part of a condition that refuses a change after the deletion of the row. A
/// comparison with null also accepts a deleted row. The result is `None` if no value proves that
/// the row exists. `role` is the role of the changed columns.
fn existence(before: &Content<'_>, changes: &[Difference<'_>], role: Role) -> Option<String> {
    if changes.iter().any(|change| *change.before != Data::Null) {
        return Some(String::new());
    }
    let column = witness(before, role)?;
    Some(format!(" AND {} != null", name(&column.name)))
}

/// Returns a column with a value. A column with one part is the shortest condition for the
/// server.
fn witness<'a>(content: &Content<'a>, role: Role) -> Option<&'a Column> {
    let present = || {
        let columns = content.columns();
        let columns = columns.filter(|(column, _)| column.role == role);
        columns.filter(|(_, value)| **value != Data::Null)
    };
    let single = present().find(|(column, _)| !column.has_parts);
    single
        .or_else(|| present().next())
        .map(|(column, _)| column)
}

fn delete(place: &Place, table: &Table, document: &Document) -> Result<Draft, Error> {
    let content = Content::read(table, &document.value)?;
    let key = content.key().map_err(|_| no_row())?;
    let own = content.columns();
    let own = own.filter(|(column, _)| column.role == Role::Regular);
    let condition = all(own, " AND ")?;
    // The static values stay in the partition.
    let rest = content.columns();
    let rest = rest.filter(|(column, _)| !is_static(column));
    let rest = rest.map(|(column, value)| (column.name.clone(), value.clone()));
    Ok(Draft {
        steps: vec![Step {
            text: format!(
                "DELETE FROM {} WHERE {} IF {}",
                target(place),
                all(key.iter().copied(), " AND ")?,
                match condition.is_empty() {
                    true => "EXISTS",
                    false => &condition,
                }
            ),
            row: row(place, &key)?,
            undo: DocumentChange::Insert(Data::Object(rest.collect())),
        }],
        notes: Vec::new(),
        subject: subject(&key)?,
        is_insert: false,
    })
}

/// Explains a row that only shows the static values of its partition.
fn no_row() -> Error {
    Error::NotPossible(
        "The partition has static values, but no rows. Change or delete the values with a \
         statement in a console."
            .to_owned(),
    )
}

fn shared_note(column: &Column) -> String {
    format!(
        "The column {} is static, so its value changes for all rows with the same partition key.",
        column.name
    )
}

fn lifetime_note(table: &Table) -> Vec<String> {
    let note = (table.lifetime > 0).then(|| {
        format!(
            "The server deletes each new value after {} seconds, because the table has a default \
             time to live.",
            table.lifetime
        )
    });
    note.into_iter().collect()
}

#[cfg(test)]
mod tests;
