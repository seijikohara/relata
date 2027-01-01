//! Collects the edits of the user until the user applies them.

mod apply;
mod order;

use std::{
    collections::{BTreeMap, BTreeSet},
    sync::Arc,
};

use crate::{
    Change, ColumnDefinition, Engine, ForeignKey, RelationKind, Row, TableName, TableStructure,
    Value,
    structure::REPLACEMENTS,
    writer::{Cells, Writer},
};

pub use apply::Applied;

/// The actions of a reference that change other rows after a deletion.
const CASCADES: [&str; 3] = ["CASCADE", "SET NULL", "SET DEFAULT"];

/// Explains why the user cannot edit a table, a row, or a cell. The text is
/// ready for the user.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum NotEditable {
    /// The relation is a view.
    #[error("{0} is a view, so it has no rows of its own. Edit the rows of its tables.")]
    View(TableName),
    /// Nothing identifies a row of the table.
    #[error(
        "{0} has no primary key and no unique index without NULL, so Yorozu cannot identify a \
         single row. Add a primary key to edit the rows."
    )]
    NoKey(TableName),
    /// The key of the row contains NULL. Only SQLite allows this case.
    #[error("The key of this row contains NULL, so Yorozu cannot identify the row.")]
    MissingKey,
    /// The database calculates the values of the column.
    #[error("The database calculates the values of {0}, so you cannot change them.")]
    Generated(String),
    /// The database never changes a number that it created.
    #[error("SQL Server does not change the value of the identity column {0}.")]
    Identity(String),
    /// The table has no such column, or the row has another number of columns.
    #[error("The columns of the table changed. Read the structure of the table again.")]
    OtherColumns,
}

/// Identifies a row that does not exist in the database yet.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct NewRow(u64);

/// What happens to a row of the database.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum RowState {
    /// The row stays the same.
    Unchanged,
    /// At least one cell has a new value.
    Updated,
    /// The row disappears.
    Deleted,
}

/// The number of changed rows.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Summary {
    /// The number of new rows.
    pub inserted: usize,
    /// The number of rows with new values.
    pub updated: usize,
    /// The number of rows that disappear.
    pub deleted: usize,
}

/// The kind of a [`RowChange`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ChangeKind {
    /// The row disappears.
    Delete,
    /// The row has new values.
    Update,
    /// The row is new.
    Insert,
}

/// One changed row for the confirmation of the user.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RowChange {
    /// What happens to the row.
    pub kind: ChangeKind,
    /// The names and the values of the columns that identify the row. The list
    /// is empty for a new row.
    pub key: Vec<(String, Value)>,
    /// The changed cells of an update, and all cells of the other kinds.
    pub cells: Vec<CellChange>,
}

/// One changed cell.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CellChange {
    /// The name of the column.
    pub column: String,
    /// The value in the database, or `None` for a new row.
    pub before: Option<Value>,
    /// The new value. It is `None` for a deleted row, and for a value that the
    /// database chooses.
    pub after: Option<Value>,
}

/// The edits of one table that are not in the database yet.
///
/// A row is the complete row of a [`Page`](crate::Page) before the edits. A
/// column is a position in [`TableStructure::columns`]. The type does not
/// contact the database. [`Session::apply_changes`](crate::Session::apply_changes)
/// does.
///
/// A statement for an existing row contains the key and the old values in its
/// condition. A change of another user therefore stops the statement, and the
/// database discards all changes. An update checks the old values only of the
/// cells that it changes. A deletion checks all values.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ChangeSet {
    engine: Engine,
    table: Arc<TableStructure>,
    /// The positions of the columns that identify a row.
    key: Vec<usize>,
    entries: BTreeMap<EntryId, Entry>,
    /// The number of the next entry.
    next: u64,
    done: Vec<Step>,
    undone: Vec<Step>,
}

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum EntryId {
    /// A row of the database, by the SQL text of its key.
    Stored(String),
    New(NewRow),
}

/// The change of one row.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Entry {
    Stored {
        /// The position of the first edit of the row.
        number: u64,
        original: Arc<Row>,
        edit: Edit,
    },
    /// The values of a new row. The database chooses the missing values.
    New(Vec<Option<Value>>),
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum Edit {
    Update(BTreeMap<usize, Value>),
    Delete,
}

/// An operation of the user that `undo` reverts at once.
type Step = Vec<Replacement>;

#[derive(Clone, Debug, PartialEq, Eq)]
struct Replacement {
    id: EntryId,
    before: Option<Entry>,
    after: Option<Entry>,
}

/// A change in the order of its execution.
#[derive(Clone, Copy, Debug)]
enum Planned<'a> {
    Delete(&'a Row),
    Update(&'a Row, &'a BTreeMap<usize, Value>),
    Insert(&'a [Option<Value>]),
}

impl ChangeSet {
    /// Creates an empty set for the rows of a table.
    ///
    /// The primary key identifies a row. A table without a primary key can have
    /// a unique index instead, if none of its columns accepts NULL.
    ///
    /// # Errors
    ///
    /// Returns the reason if the user cannot edit the rows of the table.
    pub fn new(engine: Engine, table: &TableStructure) -> Result<Self, NotEditable> {
        if table.kind != RelationKind::Table {
            return Err(NotEditable::View(table.name.clone()));
        }
        Ok(Self {
            engine,
            key: key(table).ok_or_else(|| NotEditable::NoKey(table.name.clone()))?,
            table: Arc::new(table.clone()),
            entries: BTreeMap::new(),
            next: 0,
            done: Vec::new(),
            undone: Vec::new(),
        })
    }

    /// Returns the table.
    pub fn table(&self) -> &TableStructure {
        &self.table
    }

    /// Returns the kind of the database.
    pub fn engine(&self) -> Engine {
        self.engine
    }

    /// Returns why the user cannot set the value of a column in an existing
    /// row, or `None` if the user can.
    pub fn read_only_reason(&self, column: usize) -> Option<NotEditable> {
        let Some(definition) = self.table.columns.get(column) else {
            return Some(NotEditable::OtherColumns);
        };
        if self.writer().is_generated(definition) {
            Some(NotEditable::Generated(definition.name.clone()))
        } else if self.engine == Engine::SqlServer && definition.is_auto_increment {
            Some(NotEditable::Identity(definition.name.clone()))
        } else {
            None
        }
    }

    /// Changes a cell of an existing row. A cell with its old value is not a
    /// change. The function keeps a deleted row deleted.
    ///
    /// # Errors
    ///
    /// Returns the reason if the user cannot edit the row or the column.
    pub fn set(&mut self, row: &Row, column: usize, value: Value) -> Result<(), NotEditable> {
        let id = self.id(row)?;
        if let Some(reason) = self.read_only_reason(column) {
            return Err(reason);
        }
        let (number, original, mut cells) = match self.entries.get(&id) {
            Some(Entry::Stored {
                edit: Edit::Delete, ..
            }) => return Ok(()),
            Some(Entry::Stored {
                number,
                original,
                edit: Edit::Update(cells),
            }) => (*number, original.clone(), cells.clone()),
            _ => (self.number(), Arc::new(row.clone()), BTreeMap::new()),
        };
        if is_same_input(&original[column], &value) {
            cells.remove(&column);
        } else {
            cells.insert(column, value);
        }
        let entry = (!cells.is_empty()).then_some(Entry::Stored {
            number,
            original,
            edit: Edit::Update(cells),
        });
        self.replace(id, entry);
        Ok(())
    }

    /// Deletes an existing row, and discards the new values of its cells.
    ///
    /// # Errors
    ///
    /// Returns the reason if Yorozu cannot identify the row.
    pub fn delete(&mut self, row: &Row) -> Result<(), NotEditable> {
        let id = self.id(row)?;
        let (number, original) = match self.entries.get(&id) {
            Some(Entry::Stored {
                number, original, ..
            }) => (*number, original.clone()),
            _ => (self.number(), Arc::new(row.clone())),
        };
        let entry = Entry::Stored {
            number,
            original,
            edit: Edit::Delete,
        };
        self.replace(id, Some(entry));
        Ok(())
    }

    /// Discards the deletion and all new values of an existing row.
    pub fn restore(&mut self, row: &Row) {
        if let Ok(id) = self.id(row) {
            self.replace(id, None);
        }
    }

    /// Adds a row with values for some of the columns. The database chooses the
    /// other values. The set ignores a value for a column that the database
    /// calculates.
    pub fn insert(&mut self, values: impl IntoIterator<Item = (usize, Value)>) -> NewRow {
        let mut row = vec![None; self.table.columns.len()];
        for (column, value) in values {
            if self.accepts(column) {
                row[column] = Some(value);
            }
        }
        let id = NewRow(self.number());
        self.replace(EntryId::New(id), Some(Entry::New(row)));
        id
    }

    /// Adds a copy of an existing row with the new values of its cells. The
    /// database creates a new number for an auto-increment column.
    pub fn duplicate(&mut self, row: &Row) -> NewRow {
        let table = self.table.clone();
        let values: Vec<(usize, Value)> = row
            .iter()
            .enumerate()
            .filter(|(column, _)| {
                let definition = table.columns.get(*column);
                definition.is_some_and(|definition| !definition.is_auto_increment)
            })
            .map(|(column, value)| {
                let value = self.value(row, column).unwrap_or(value);
                (column, value.clone())
            })
            .collect();
        self.insert(values)
    }

    /// Changes a cell of a new row. The set ignores a row that does not exist,
    /// and a column that the database calculates.
    pub fn set_new(&mut self, row: NewRow, column: usize, value: Value) {
        self.change_new(row, column, Some(value));
    }

    /// Lets the database choose the value of a cell of a new row.
    pub fn use_default(&mut self, row: NewRow, column: usize) {
        self.change_new(row, column, None);
    }

    fn change_new(&mut self, row: NewRow, column: usize, value: Option<Value>) {
        let id = EntryId::New(row);
        if let Some(Entry::New(values)) = self.entries.get(&id)
            && self.accepts(column)
        {
            let mut values = values.clone();
            values[column] = value;
            self.replace(id, Some(Entry::New(values)));
        }
    }

    /// Removes a new row.
    pub fn remove_new(&mut self, row: NewRow) {
        self.replace(EntryId::New(row), None);
    }

    /// Makes one step of all edits in the function, so one call of
    /// [`Self::undo`] reverts them. An example is a paste into many cells.
    pub fn together<T>(&mut self, edit: impl FnOnce(&mut Self) -> T) -> T {
        let start = self.done.len();
        let result = edit(self);
        if self.done.len() > start {
            let step = self.done.drain(start..).flatten().collect();
            self.done.push(step);
        }
        result
    }

    /// Discards all changes. [`Self::undo`] returns them.
    pub fn clear(&mut self) {
        let ids: Vec<EntryId> = self.entries.keys().cloned().collect();
        self.together(|changes| {
            for id in ids {
                changes.replace(id, None);
            }
        });
    }

    /// Forgets all changes and all steps. Call this function after the database
    /// accepted the changes, so the user cannot apply them again by accident.
    pub fn finish(&mut self) {
        self.entries.clear();
        self.done.clear();
        self.undone.clear();
    }

    /// Returns whether [`Self::undo`] has an effect.
    pub fn can_undo(&self) -> bool {
        !self.done.is_empty()
    }

    /// Returns whether [`Self::redo`] has an effect.
    pub fn can_redo(&self) -> bool {
        !self.undone.is_empty()
    }

    /// Reverts the last step. Returns whether a step exists.
    pub fn undo(&mut self) -> bool {
        let Some(step) = self.done.pop() else {
            return false;
        };
        for item in step.iter().rev() {
            self.put(&item.id, item.before.clone());
        }
        self.undone.push(step);
        true
    }

    /// Repeats the last step that [`Self::undo`] reverted. Returns whether a
    /// step exists.
    pub fn redo(&mut self) -> bool {
        let Some(step) = self.undone.pop() else {
            return false;
        };
        for item in &step {
            self.put(&item.id, item.after.clone());
        }
        self.done.push(step);
        true
    }

    /// Returns whether the set contains no change.
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// Returns whether two existing rows have the same key, so they are the same
    /// row of the database. The other values can differ.
    pub fn is_same_row(&self, first: &Row, second: &Row) -> bool {
        matches!((self.id(first), self.id(second)), (Ok(first), Ok(second)) if first == second)
    }

    /// Returns what happens to an existing row.
    pub fn state(&self, row: &Row) -> RowState {
        match self.edit(row) {
            None => RowState::Unchanged,
            Some(Edit::Update(_)) => RowState::Updated,
            Some(Edit::Delete) => RowState::Deleted,
        }
    }

    /// Returns the new value of a cell in an existing row, or `None` if the
    /// cell keeps its value.
    pub fn value(&self, row: &Row, column: usize) -> Option<&Value> {
        match self.edit(row)? {
            Edit::Update(cells) => cells.get(&column),
            Edit::Delete => None,
        }
    }

    /// Returns the new rows in the order of their creation. The database
    /// chooses a value that is `None`.
    pub fn new_rows(&self) -> impl Iterator<Item = (NewRow, &[Option<Value>])> {
        self.entries
            .iter()
            .filter_map(|(id, entry)| match (id, entry) {
                (EntryId::New(row), Entry::New(values)) => Some((*row, values.as_slice())),
                _ => None,
            })
    }

    /// Counts the changed rows.
    pub fn summary(&self) -> Summary {
        let mut summary = Summary::default();
        for entry in self.entries.values() {
            *match entry {
                Entry::New(_) => &mut summary.inserted,
                Entry::Stored { edit, .. } => match edit {
                    Edit::Update(_) => &mut summary.updated,
                    Edit::Delete => &mut summary.deleted,
                },
            } += 1;
        }
        summary
    }
}

/// The statements, and the list for the confirmation.
impl ChangeSet {
    /// Returns the statements in the order of their execution: first the
    /// deletions, then the updates, and then the new rows.
    ///
    /// A deletion comes first, because it frees a unique value for the other
    /// changes. A row that refers to another deleted row of the same table
    /// comes before that row.
    pub fn statements(&self) -> Vec<Change> {
        self.plan()
            .into_iter()
            .map(|item| Change {
                text: self.statement(item),
                expected_rows: Some(1),
            })
            .collect()
    }

    /// Returns the changed rows for the confirmation of the user. Each item
    /// explains the statement at the same position of [`Self::statements`].
    pub fn row_changes(&self) -> Vec<RowChange> {
        self.plan()
            .into_iter()
            .map(|item| self.explain(item))
            .collect()
    }

    /// Returns the statements that would revert the changes, for the screen.
    ///
    /// The database chooses some values of a new row, so the text shows `…` in
    /// their place. [`Applied::undo`] contains the complete statements.
    ///
    /// The list is empty if Yorozu cannot restore a deleted row.
    pub fn undo_preview(&self) -> Vec<String> {
        let writer = self.writer();
        let plan = self.plan();
        let is_lost = |item: &Planned<'_>| match item {
            Planned::Delete(row) => !self.can_restore(row),
            _ => false,
        };
        if plan.iter().any(is_lost) {
            return Vec::new();
        }
        let plan = plan.into_iter().rev();
        plan.map(|item| match item {
            Planned::Delete(row) => writer.insert(&writer.stored_cells(row)),
            Planned::Update(row, cells) => {
                let mut new_row = row.clone();
                for (column, value) in cells {
                    new_row[*column] = value.clone();
                }
                let columns: Vec<usize> = cells.keys().copied().collect();
                self.undo_update(row, &new_row, &columns)
            }
            Planned::Insert(values) => {
                let key = self.key.iter().map(|index| {
                    let name = self.engine.quote(&self.table.columns[*index].name);
                    let value = values[*index].as_ref();
                    let value = value.filter(|value| !self.replaces(*index, value));
                    let value = value.map_or("…".to_owned(), |value| self.engine.literal(value));
                    format!("{name} = {value}")
                });
                writer.delete(&key.collect::<Vec<_>>().join(" AND "))
            }
        })
        .collect()
    }

    /// Returns the references through which the deletions and the new keys also
    /// delete or change rows of other tables. Yorozu cannot revert these changes.
    ///
    /// The result does not contain `ON UPDATE CASCADE`, because the undo starts
    /// the action again, and so restores the rows.
    pub fn side_effects(&self) -> Vec<&ForeignKey> {
        let plan = self.plan();
        let has_deletion = plan.iter().any(|item| matches!(item, Planned::Delete(_)));
        let updated = plan.iter().filter_map(|item| match item {
            Planned::Update(_, cells) => Some(cells.keys()),
            _ => None,
        });
        let updated: BTreeSet<usize> = updated.flatten().copied().collect();
        let has_new_value = |name: &String| {
            let mut columns = self.table.columns.iter().enumerate();
            columns.any(|(index, column)| {
                // A generated column can depend on each other column.
                let is_new =
                    updated.contains(&index) || column.generated.is_some() && !updated.is_empty();
                // SQLite ignores the case of a name.
                is_new && column.name.eq_ignore_ascii_case(name)
            })
        };
        let references = self.table.referenced_by.iter().filter(|key| {
            has_deletion && CASCADES.contains(&key.on_delete.as_str())
                || REPLACEMENTS.contains(&key.on_update.as_str())
                    && key.target_columns.iter().any(has_new_value)
        });
        let distant = self.table.distant_references.iter();
        let distant = distant.filter(|reference| has_new_value(&reference.column));
        let mut found: Vec<&ForeignKey> = Vec::new();
        for key in references.chain(distant.map(|reference| &reference.key)) {
            if !found.contains(&key) {
                found.push(key);
            }
        }
        found
    }

    /// Returns whether the database creates a number in place of this value of a
    /// new row. MySQL does so for 0, except with the setting
    /// `NO_AUTO_VALUE_ON_ZERO`.
    fn replaces(&self, column: usize, value: &Value) -> bool {
        self.engine == Engine::MySql
            && self.table.columns[column].is_auto_increment
            && *value == Value::Integer(0)
    }

    /// Returns whether an insertion creates a deleted row with the same values.
    fn can_restore(&self, row: &Row) -> bool {
        let mut cells = self.writer().stored_cells(row).into_iter();
        !cells.any(|(column, value)| self.replaces(column, value))
    }

    /// Returns the changes in the order of their execution.
    fn plan(&self) -> Vec<Planned<'_>> {
        let mut deleted = Vec::new();
        let mut updated = Vec::new();
        let mut inserted = Vec::new();
        for entry in self.entries.values() {
            match entry {
                Entry::New(values) => inserted.push(Planned::Insert(values)),
                Entry::Stored {
                    number,
                    original,
                    edit,
                } => match edit {
                    Edit::Delete => deleted.push((*number, original.as_ref())),
                    Edit::Update(cells) => updated.push((*number, original.as_ref(), cells)),
                },
            }
        }
        deleted.sort_unstable_by_key(|(number, _)| *number);
        updated.sort_unstable_by_key(|(number, ..)| *number);
        let deleted = deleted.into_iter().map(|(_, row)| row).collect();
        let deleted = order::children_first(&self.table, deleted);
        let updated = updated.into_iter();
        let updated = updated.map(|(_, row, cells)| Planned::Update(row, cells));
        deleted
            .into_iter()
            .map(Planned::Delete)
            .chain(updated)
            .chain(inserted)
            .collect()
    }

    fn statement(&self, item: Planned<'_>) -> String {
        let writer = self.writer();
        match item {
            Planned::Delete(row) => {
                writer.delete(&writer.condition(&self.key_cells(row), &writer.stored_cells(row)))
            }
            Planned::Update(row, cells) => {
                let old = cells.keys().map(|column| (*column, &row[*column]));
                let condition = writer.condition(&self.key_cells(row), &old.collect());
                let new = cells.iter().map(|(column, value)| (*column, value));
                writer.update(&new.collect(), &condition)
            }
            Planned::Insert(values) => writer.insert(&given(values)),
        }
    }

    /// Writes the statement that sets the old values of these columns again.
    fn undo_update(&self, old: &Row, new: &Row, columns: &[usize]) -> String {
        let writer = self.writer();
        let cells = |row| -> Cells<'_> { select(row, columns) };
        let condition = writer.condition(&self.key_cells(new), &cells(new));
        writer.update(&cells(old), &condition)
    }

    fn explain(&self, item: Planned<'_>) -> RowChange {
        let name = |column: usize| self.table.columns[column].name.clone();
        let cell = |column, before: Option<&Value>, after: Option<&Value>| CellChange {
            column: name(column),
            before: before.cloned(),
            after: after.cloned(),
        };
        let key = |row| -> Vec<(String, Value)> {
            let cells = self.key_cells(row).into_iter();
            cells
                .map(|(column, value)| (name(column), value.clone()))
                .collect()
        };
        match item {
            Planned::Delete(row) => RowChange {
                kind: ChangeKind::Delete,
                key: key(row),
                cells: row
                    .iter()
                    .enumerate()
                    .map(|(column, value)| cell(column, Some(value), None))
                    .collect(),
            },
            Planned::Update(row, cells) => RowChange {
                kind: ChangeKind::Update,
                key: key(row),
                cells: cells
                    .iter()
                    .map(|(column, value)| cell(*column, Some(&row[*column]), Some(value)))
                    .collect(),
            },
            Planned::Insert(values) => RowChange {
                kind: ChangeKind::Insert,
                key: Vec::new(),
                cells: values
                    .iter()
                    .enumerate()
                    .map(|(column, value)| cell(column, None, value.as_ref()))
                    .collect(),
            },
        }
    }

    fn writer(&self) -> Writer<'_> {
        Writer {
            engine: self.engine,
            table: &self.table,
        }
    }

    fn key_cells<'a>(&self, row: &'a Row) -> Cells<'a> {
        select(row, &self.key)
    }

    /// Returns whether a new row can have a value for the column.
    fn accepts(&self, column: usize) -> bool {
        let definition = self.table.columns.get(column);
        definition.is_some_and(|definition| !self.writer().is_generated(definition))
    }

    fn id(&self, row: &Row) -> Result<EntryId, NotEditable> {
        if row.len() != self.table.columns.len() {
            return Err(NotEditable::OtherColumns);
        }
        let key = self.key_cells(row);
        if key.iter().any(|(_, value)| value.is_null()) {
            return Err(NotEditable::MissingKey);
        }
        let values = key.into_iter().map(|(_, value)| value);
        Ok(EntryId::Stored(self.writer().tuple(values)))
    }

    fn edit(&self, row: &Row) -> Option<&Edit> {
        if self.entries.is_empty() {
            return None;
        }
        match self.entries.get(&self.id(row).ok()?)? {
            Entry::Stored { edit, .. } => Some(edit),
            Entry::New(_) => None,
        }
    }

    fn number(&mut self) -> u64 {
        self.next += 1;
        self.next
    }

    /// Replaces the change of a row as a new step.
    fn replace(&mut self, id: EntryId, after: Option<Entry>) {
        let before = self.entries.get(&id).cloned();
        if before == after {
            return;
        }
        self.put(&id, after.clone());
        self.undone.clear();
        self.done.push(vec![Replacement { id, before, after }]);
    }

    fn put(&mut self, id: &EntryId, entry: Option<Entry>) {
        match entry {
            Some(entry) => self.entries.insert(id.clone(), entry),
            None => self.entries.remove(id),
        };
    }
}

/// Returns the positions of the columns that identify a row.
fn key(table: &TableStructure) -> Option<Vec<usize>> {
    let position = |name: &String| {
        // The order `DESC` of an index follows the name of the column.
        let is_name = |column: &ColumnDefinition| {
            let rest = name.strip_prefix(&column.name);
            rest.is_some_and(|rest| rest.is_empty() || rest == " DESC")
        };
        table.columns.iter().position(is_name)
    };
    let positions = |names: &[String]| names.iter().map(position).collect::<Option<Vec<_>>>();
    if !table.primary_key.is_empty() {
        return positions(&table.primary_key);
    }
    table
        .indexes
        .iter()
        .filter(|index| index.is_unique && index.condition.is_none())
        .filter_map(|index| positions(&index.columns))
        .find(|columns| {
            let mut columns = columns.iter();
            columns.all(|column| !table.columns[*column].is_nullable)
        })
}

fn select<'a>(row: &'a Row, columns: &[usize]) -> Cells<'a> {
    columns.iter().map(|index| (*index, &row[*index])).collect()
}

/// Returns the values of a new row that the user chose.
fn given(values: &[Option<Value>]) -> Cells<'_> {
    let values = values.iter().enumerate();
    values
        .filter_map(|(index, value)| Some((index, value.as_ref()?)))
        .collect()
}

/// Returns whether the user entered the old value again. The user enters an
/// array as a text.
fn is_same_input(old: &Value, new: &Value) -> bool {
    old == new
        || matches!((old, new), (Value::Array(_), Value::Text(text)) if *text == old.to_string())
}

#[cfg(test)]
mod tests;
