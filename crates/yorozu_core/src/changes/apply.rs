//! Applies the changes, and finds the statements that revert them.

use super::{ChangeSet, Planned, given};
use crate::{Change, Control, Engine, Error, Row, Session, Value, session::Transaction};

/// The number of rows that one statement reads again.
const READ_SIZE: usize = 100;

/// The result of [`Session::apply_changes`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Applied {
    /// The changes for [`Session::apply`] that restore the old rows. They
    /// contain the values that the database chose, such as new numbers. They
    /// stop if another user changed the rows in the meantime.
    ///
    /// The value is `None` if Yorozu cannot find a changed row again, or cannot
    /// restore a deleted row. An example is a trigger that changes the key.
    pub undo: Option<Vec<Change>>,
}

impl Session {
    /// Applies all changes in one transaction. If one change fails or finds
    /// another number of rows than expected, the server discards all changes.
    ///
    /// The function also reads the changed rows, because the database can
    /// choose or round a value. Call [`ChangeSet::finish`] after a success.
    ///
    /// # Errors
    ///
    /// See [`Self::apply`]. The index in [`Error::UnexpectedRowCount`] is the
    /// position in [`ChangeSet::statements`] and [`ChangeSet::row_changes`].
    pub fn apply_changes(&self, changes: &ChangeSet, control: &Control) -> Result<Applied, Error> {
        if changes.engine != self.engine() {
            return Err(Error::NotPossible(
                "The changes belong to another kind of database.".to_owned(),
            ));
        }
        self.transaction(control, |transaction| changes.apply(transaction))
    }
}

/// What Yorozu knows about the undo of a change before it reads the new rows.
enum Undo {
    /// Adds the deleted row again. The statement is missing if the database
    /// would create another number for the row.
    Insert(Option<String>),
    /// Sets the old values again. The row did not exist if the old row is
    /// missing.
    Update { old: Option<Row>, key: String },
    /// Deletes the new row.
    Delete { key: Option<String> },
}

impl ChangeSet {
    fn apply(&self, transaction: &mut Transaction<'_>) -> Result<Applied, Error> {
        let plan = self.plan();
        // Other users can have changed the other cells of an updated row, so
        // only the current values show what the update changes.
        let keys = plan.iter().map(|item| match item {
            Planned::Update(row, _) => Some(self.find(row)),
            _ => None,
        });
        let old_rows = self.read(transaction, &keys.collect::<Vec<_>>(), true)?;

        let mut items = Vec::with_capacity(plan.len());
        for (item, old) in plan.iter().zip(old_rows) {
            let change = || Change {
                text: self.statement(*item),
                expected_rows: Some(1),
            };
            items.push(match *item {
                Planned::Delete(row) => {
                    transaction.change(change())?;
                    // The condition contains all values, so the row is the
                    // current one.
                    let writer = self.writer();
                    let insert = || writer.insert(&writer.stored_cells(row));
                    Undo::Insert(self.can_restore(row).then(insert))
                }
                Planned::Update(row, cells) => {
                    transaction.change(change())?;
                    let mut new_row = row.clone();
                    for (column, value) in cells {
                        new_row[*column] = value.clone();
                    }
                    let key = self.find(&new_row);
                    Undo::Update { old, key }
                }
                Planned::Insert(values) => Undo::Delete {
                    key: self.add(transaction, values)?,
                },
            });
        }

        let keys = items.iter().map(|item| match item {
            Undo::Insert(_) => None,
            Undo::Update { key, .. } => Some(key.clone()),
            Undo::Delete { key } => key.clone(),
        });
        let new_rows = self.read(transaction, &keys.collect::<Vec<_>>(), false)?;
        let mut undo = Vec::with_capacity(items.len());
        for (item, new) in items.into_iter().zip(new_rows).rev() {
            let text = match (item, new) {
                (Undo::Insert(Some(text)), _) => text,
                (Undo::Update { old: Some(old), .. }, Some(new)) => {
                    let columns: Vec<usize> = self
                        .writer()
                        .stored()
                        .filter(|column| old[*column] != new[*column])
                        .collect();
                    if columns.is_empty() {
                        continue;
                    }
                    self.undo_update(&old, &new, &columns)
                }
                (Undo::Delete { .. }, Some(new)) => self.statement(Planned::Delete(&new)),
                _ => return Ok(Applied { undo: None }),
            };
            undo.push(Change {
                text,
                expected_rows: Some(1),
            });
        }
        Ok(Applied { undo: Some(undo) })
    }

    /// Returns the condition that finds a row by its key.
    fn find(&self, row: &Row) -> String {
        self.writer().condition(&self.key_cells(row), &Vec::new())
    }

    /// Reads one row for each condition.
    fn read(
        &self,
        transaction: &mut Transaction<'_>,
        conditions: &[Option<String>],
        has_lock: bool,
    ) -> Result<Vec<Option<Row>>, Error> {
        let mut rows = vec![None; conditions.len()];
        let wanted: Vec<(usize, String)> = conditions
            .iter()
            .enumerate()
            .filter_map(|(index, condition)| Some((index, condition.clone()?)))
            .collect();
        for part in wanted.chunks(READ_SIZE) {
            let (indexes, conditions): (Vec<usize>, Vec<String>) = part.iter().cloned().unzip();
            let answer = transaction.read(self.writer().select(&conditions, has_lock))?;
            for mut row in answer.rows {
                let number = match row.first() {
                    Some(Value::Integer(number)) => usize::try_from(*number).ok(),
                    _ => None,
                };
                if let Some(index) = number.and_then(|number| indexes.get(number)) {
                    row.remove(0);
                    rows[*index] = Some(row);
                }
            }
        }
        Ok(rows)
    }

    /// Adds a row. Returns the condition that finds the row, if the key is
    /// known.
    fn add(
        &self,
        transaction: &mut Transaction<'_>,
        values: &[Option<Value>],
    ) -> Result<Option<String>, Error> {
        let mut values = values.to_vec();
        // NULL also creates a number in an auto-increment column.
        let is_missing = |value: &Option<Value>| value.as_ref().is_none_or(|value| value.is_null());
        let mut missing: Vec<usize> = Vec::new();
        for column in &self.key {
            if !is_missing(&values[*column]) {
                continue;
            }
            match self.default_expression(*column) {
                Some(expression) => {
                    let answer = transaction.read(format!("SELECT {expression}"))?;
                    values[*column] = answer.rows.into_iter().flatten().next();
                }
                None => missing.push(*column),
            }
        }
        let writer = self.writer();
        let cells = given(&values);
        let returning = (!missing.is_empty())
            .then(|| writer.insert_returning(&cells, &missing))
            .flatten();
        let has_answer = returning.is_some();
        let text = returning.unwrap_or_else(|| writer.insert(&cells));
        let mut answer = transaction.change_returning(text, Some(1))?;
        if let ([column], false) = (missing.as_slice(), has_answer)
            && self.engine == Engine::MySql
            && self.table.columns[*column].is_auto_increment
        {
            answer = transaction.read("SELECT LAST_INSERT_ID()".to_owned())?;
        }
        if !missing.is_empty() {
            let Some(created) = answer.rows.into_iter().next() else {
                return Ok(None);
            };
            for (column, value) in missing.iter().zip(created) {
                values[*column] = Some(value);
            }
        }
        // Another row can have the number that the database replaced.
        let known = |column: &usize| {
            let value = values[*column].as_ref();
            value.filter(|value| !self.replaces(*column, value))
        };
        let key: Option<Vec<(usize, &Value)>> = self
            .key
            .iter()
            .map(|column| Some((*column, known(column)?)))
            .collect();
        Ok(key
            .filter(|key| key.iter().all(|(_, value)| !value.is_null()))
            .map(|key| writer.condition(&key, &Vec::new())))
    }

    /// Returns the default of a column if Yorozu must calculate it before the
    /// insertion. MySQL returns only the numbers that it creates, for example
    /// not the result of `uuid()`.
    fn default_expression(&self, column: usize) -> Option<&str> {
        let definition = &self.table.columns[column];
        if self.engine != Engine::MySql || definition.is_auto_increment {
            return None;
        }
        let expression = definition.default.as_deref()?;
        let expression = expression.split(" ON UPDATE").next()?;
        // The expression can use the other columns only during the insertion.
        (!expression.contains('`')).then_some(expression)
    }
}
