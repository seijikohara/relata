//! Writes the statements for the changes of the user, with the words of the real connection.

use yorozu_core::{ChangeReport, Data, Document, DocumentChange, Error, Place, PlaceKind, field};

use super::{
    super::shop::{CUSTOMER_COUNT, NOW},
    Keyspaces, content,
    cql::{self, name},
    is_system, path_of,
    table::{Column, Role, Table},
};

const NO_TABLE: &str = "Yorozu does not know the columns of the table. Read its rows first.";
const VIEW: &str = "The server calculates the rows of a materialized view. Change the rows of its \
                    table instead.";
const SYSTEM: &str = "The table belongs to the server. Send a statement in a console if you have \
                      to change it.";
const NEW_KEY: &str = "Yorozu cannot change the primary key of a row. Insert a new row, and \
                       delete the old one.";
const ONLY_KEY: &str = "The row has no values outside its primary key. If another user deletes \
                        the row first, the change creates it again.";

/// The statement for one change.
pub struct Draft {
    pub text: String,
    pub note: Option<String>,
    undo: DocumentChange,
    /// The name of the row for an explanation.
    subject: String,
    is_insert: bool,
}

fn refuse<T>(reason: impl Into<String>) -> Result<T, Error> {
    Err(Error::NotPossible(reason.into()))
}

/// Calculates the values such as `UUID()`. The values come from a counter, so every image of
/// the app is equal.
pub fn settle(content: Data, next: &mut usize) -> Result<Data, Error> {
    let Data::Object(fields) = content else {
        return refuse("A row is an object with the names of the columns, such as {\"id\": 1}.");
    };
    let fields = fields.into_iter().map(|(name, value)| {
        let value = match value {
            Data::Typed(typed) if typed.arguments.is_empty() => match typed.name.as_str() {
                "UUID" | "TimeUUID" => {
                    *next += 1;
                    let version = if typed.name == "UUID" { 4 } else { 1 };
                    // The first identifiers belong to the customers.
                    content::uuid(CUSTOMER_COUNT + *next, version)
                }
                "Timestamp" => content::timestamp(NOW),
                _ => Data::Typed(typed),
            },
            value => value,
        };
        (name, value)
    });
    Ok(Data::Object(fields.collect()))
}

/// Returns the content for a copy of a row, without the values that belong to the partition.
pub fn copy(table: &Table, row: &Data) -> Data {
    let fields = row.fields().into_iter().flatten();
    let is_own = |name: &str| {
        let column = table.column(name);
        column.is_none_or(|column| column.role != Role::Static)
    };
    let fields = fields.filter(|(name, _)| is_own(name));
    Data::Object(fields.cloned().collect())
}

/// Prepares the changes. A change without a difference has no draft.
pub fn drafts(
    keyspaces: &Keyspaces,
    place: &Place,
    changes: &[DocumentChange],
) -> Result<Vec<Option<Draft>>, Error> {
    let path = path_of(place);
    let Some(table) = keyspaces.known(&path) else {
        return refuse(NO_TABLE);
    };
    if place.kind == PlaceKind::View || table.source.is_some() {
        return refuse(VIEW);
    }
    if is_system(place.root()) {
        return refuse(SYSTEM);
    }
    let writer = Writer {
        table,
        target: format!("{}.{}", name(&path[0]), name(&path[1])),
    };
    let drafts = changes.iter().map(|change| match change {
        DocumentChange::Insert(row) => writer.insert(row).map(Some),
        DocumentChange::Replace { before, after } => writer.replace(before, after),
        DocumentChange::Delete(document) => writer.delete(document).map(Some),
    });
    drafts.collect()
}

struct Writer<'a> {
    table: &'a Table,
    target: String,
}

type Parts<'a> = Vec<(&'a Column, Data)>;

fn write(column: &Column, value: &Data) -> Result<String, Error> {
    cql::write(value, column.kind)
        .map_err(|reason| Error::NotPossible(format!("{}: {reason}", column.name)))
}

/// Combines the comparisons of columns.
fn all<'a>(
    parts: impl IntoIterator<Item = &'a (&'a Column, Data)>,
    separator: &str,
) -> Result<String, Error> {
    let parts = parts.into_iter().map(|(column, value)| {
        let value = write(column, value)?;
        Ok(format!("{} = {value}", name(column.name)))
    });
    Ok(parts.collect::<Result<Vec<_>, Error>>()?.join(separator))
}

fn subject(key: &Parts<'_>) -> Result<String, Error> {
    Ok(format!("the row {}", all(key, ", ")?))
}

impl<'a> Writer<'a> {
    /// Returns one value for each column. An empty collection is null.
    fn read(&self, row: &Data) -> Result<Parts<'a>, Error> {
        let Data::Object(fields) = row else {
            return refuse("A row is an object with the names of the columns.");
        };
        let mut names = fields.iter().map(|(name, _)| name);
        if let Some(unknown) = names.find(|name| self.table.column(name).is_none()) {
            return refuse(format!("The table has no column {unknown}."));
        }
        let columns = self.table.columns.iter().map(|column| {
            let value = field(fields, column.name).cloned().unwrap_or(Data::Null);
            let is_empty = column.kind.has_parts()
                && match &value {
                    Data::Object(fields) => fields.is_empty(),
                    Data::Typed(typed) => typed.arguments == [Data::Array(Vec::new())],
                    _ => false,
                };
            (column, if is_empty { Data::Null } else { value })
        });
        Ok(columns.collect())
    }

    /// Returns the values of the primary key, and the other values.
    fn divide(&self, row: &Data) -> Result<(Parts<'a>, Parts<'a>), Error> {
        let parts = self.read(row)?.into_iter();
        let (key, rest): (Parts<'_>, Parts<'_>) = parts.partition(|(column, _)| column.is_key());
        match key.iter().find(|(_, value)| *value == Data::Null) {
            Some((column, _)) => refuse(format!(
                "The column {} is a part of the primary key, so it needs a value.",
                column.name
            )),
            None => Ok((key, rest)),
        }
    }

    fn insert(&self, row: &Data) -> Result<Draft, Error> {
        let (key, rest) = self.divide(row)?;
        let present = key.iter().chain(&rest);
        let present: Vec<_> = present.filter(|(_, value)| *value != Data::Null).collect();
        let shared = present
            .iter()
            .find(|(column, _)| column.role == Role::Static);
        if let Some((column, _)) = shared {
            return refuse(format!(
                "The column {} is static, so its value belongs to all rows with the same \
                 partition key. Add the row without the value, and change the column afterwards.",
                column.name
            ));
        }
        let names: Vec<String> = present
            .iter()
            .map(|(column, _)| name(column.name))
            .collect();
        let values = present.iter().map(|(column, value)| write(column, value));
        let values = values.collect::<Result<Vec<_>, _>>()?;
        Ok(Draft {
            text: format!(
                "INSERT INTO {} ({}) VALUES ({}) IF NOT EXISTS",
                self.target,
                names.join(", "),
                values.join(", ")
            ),
            note: None,
            undo: DocumentChange::Delete(self.table.document(self.table.row(row))),
            subject: subject(&key)?,
            is_insert: true,
        })
    }

    fn replace(&self, before: &Document, after: &Data) -> Result<Option<Draft>, Error> {
        let (old, new) = (self.read(&before.value)?, self.read(after)?);
        let (mut settings, mut conditions): (Parts<'_>, Parts<'_>) = (Vec::new(), Vec::new());
        for (old, new) in old.iter().zip(new) {
            // The user can write the same value in another way.
            if old.1 != new.1 && write(old.0, &old.1)? != write(new.0, &new.1)? {
                conditions.push(old.clone());
                settings.push(new);
            }
        }
        if settings.is_empty() {
            return Ok(None);
        }
        if settings.iter().any(|(column, _)| column.is_key()) {
            return refuse(NEW_KEY);
        }
        if settings
            .iter()
            .any(|(column, _)| column.role == Role::Static)
        {
            return refuse("The sample server does not change a static column.");
        }
        let (key, mut rest) = self.divide(&before.value)?;
        rest.retain(|(column, _)| column.role != Role::Static);
        let (mut witness, mut note) = (String::new(), None);
        if conditions.iter().all(|(_, value)| *value == Data::Null) {
            let present = || rest.iter().filter(|(_, value)| *value != Data::Null);
            let single = present().find(|(column, _)| !column.kind.has_parts());
            match single.or_else(|| present().next()) {
                Some((column, _)) => witness = format!(" AND {} != null", name(column.name)),
                None => note = Some(ONLY_KEY.to_owned()),
            }
        }
        Ok(Some(Draft {
            text: format!(
                "UPDATE {} SET {} WHERE {} IF {}{witness}",
                self.target,
                all(&settings, ", ")?,
                all(&key, " AND ")?,
                all(&conditions, " AND ")?,
            ),
            note,
            undo: DocumentChange::Replace {
                before: self.table.document(self.table.row(after)),
                after: before.value.clone(),
            },
            subject: subject(&key)?,
            is_insert: false,
        }))
    }

    fn delete(&self, document: &Document) -> Result<Draft, Error> {
        let (key, mut rest) = self.divide(&document.value)?;
        // The static values stay in the partition.
        rest.retain(|(column, _)| column.role != Role::Static);
        let condition = match rest.is_empty() {
            true => "EXISTS".to_owned(),
            false => all(&rest, " AND ")?,
        };
        Ok(Draft {
            text: format!(
                "DELETE FROM {} WHERE {} IF {condition}",
                self.target,
                all(&key, " AND ")?,
            ),
            note: None,
            undo: DocumentChange::Insert(copy(self.table, &document.value)),
            subject: subject(&key)?,
            is_insert: false,
        })
    }
}

/// Runs the statements one after the other, and stops at the first failure.
pub fn apply(
    keyspaces: &mut Keyspaces,
    drafts: &[Option<Draft>],
) -> Result<ChangeReport<DocumentChange>, Error> {
    let (mut applied, mut undo, mut failure) = (0, Vec::new(), None);
    for draft in drafts {
        if let Some(draft) = draft {
            if let Err(error) = send(keyspaces, draft) {
                failure = Some(error);
                break;
            }
            undo.insert(0, draft.undo.clone());
        }
        applied += 1;
    }
    match failure {
        Some(error) if undo.is_empty() => Err(error),
        failure => Ok(ChangeReport {
            applied,
            refused: failure.is_some().then_some(applied),
            failure,
            undo,
        }),
    }
}

fn send(keyspaces: &mut Keyspaces, draft: &Draft) -> Result<(), Error> {
    let answer = keyspaces.run(&draft.text, None)?;
    let rows = answer.map(|(_, rows)| rows).unwrap_or_default();
    if rows.first().and_then(|row| row.first()) != Some(&Data::Bool(false)) {
        return Ok(());
    }
    Err(match draft.is_insert {
        true => Error::NotPossible(format!(
            "The table already contains {}. Select another primary key.",
            draft.subject
        )),
        false => Error::Conflict(draft.subject.clone()),
    })
}
