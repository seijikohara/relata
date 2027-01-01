//! Runs the statements of CQL.

use yorozu_core::{Data, Error, ServerError};

use super::{
    super::condition::{self, Operator},
    Keyspaces,
    cql::{self, timestamp},
    parser::{self, Check, Columns, Comparison, Literal, Name, Restriction, Selection, Statement},
    structure,
    table::{Column, Kind, Role, Table},
};

/// The code of the server for a request that it cannot perform.
const INVALID: &str = "2200";
const APPLIED: &str = "[applied]";
const NO_FILTERING: &str = "Cannot execute this query as it might involve data filtering and \
                            thus may have unpredictable performance. If you want to execute this \
                            query despite the performance unpredictability, use ALLOW FILTERING";

/// The names and the values of a result. A change without a condition has none.
pub type Answer = Option<(Vec<String>, Vec<Vec<Data>>)>;

pub fn invalid(message: impl Into<String>) -> Error {
    Error::Server(ServerError {
        code: INVALID.to_owned(),
        message: message.into(),
        ..ServerError::default()
    })
}

/// A condition with values of the types of the columns.
struct Test<'a> {
    column: &'a Column,
    comparison: Comparison,
    values: Vec<Data>,
}

impl Test<'_> {
    fn accepts(&self, row: &Data) -> bool {
        let value = self.column.value(row);
        match self.comparison {
            Comparison::Is(operator) => operator.accepts(value, &self.values[0]),
            Comparison::In => {
                let mut values = self.values.iter();
                values.any(|other| Operator::Equal.accepts(value, other))
            }
            Comparison::Contains => match value {
                Data::Typed(set) => match set.arguments.as_slice() {
                    [Data::Array(parts)] => parts.contains(&self.values[0]),
                    _ => false,
                },
                _ => false,
            },
        }
    }

    /// Returns whether the condition selects single values.
    fn is_exact(&self) -> bool {
        matches!(
            self.comparison,
            Comparison::Is(Operator::Equal) | Comparison::In
        )
    }
}

fn convert(column: &Column, kind: Kind, literal: &Literal) -> Result<Data, Error> {
    let wrong = |constant: &str| {
        let (name, kind) = (column.name, kind.name());
        let value = match literal {
            Literal::Text(text) | Literal::Word(text) => format!(" ({text})"),
            _ => String::new(),
        };
        invalid(format!(
            "Invalid {constant} constant{value} for \"{name}\" of type {kind}"
        ))
    };
    Ok(match (kind, literal) {
        (_, Literal::Null) => Data::Null,
        (Kind::Text, Literal::Text(text)) => Data::text(text),
        (Kind::Timestamp, Literal::Text(text)) => {
            let time = timestamp(text)
                .ok_or_else(|| invalid(format!("Unable to parse a date/time from '{text}'")))?;
            Data::typed("Timestamp", [Data::Text(time)])
        }
        (Kind::Uuid, Literal::Word(id)) => {
            let value = Data::typed("UUID", [Data::text(id)]);
            cql::write(&value, kind).map_err(|_| wrong("INTEGER"))?;
            value
        }
        (Kind::Int | Kind::Decimal, Literal::Word(number)) => {
            let value = Data::Number(number.clone());
            let is_number = number.parse::<f64>().is_ok();
            let is_valid = is_number && cql::write(&value, kind).is_ok();
            is_valid.then_some(value).ok_or_else(|| wrong("FLOAT"))?
        }
        (Kind::Boolean, Literal::Word(word)) if word == "true" => Data::Bool(true),
        (Kind::Boolean, Literal::Word(word)) if word == "false" => Data::Bool(false),
        // The server stores no empty collection.
        (Kind::Set | Kind::Map, Literal::Set(parts)) if parts.is_empty() => Data::Null,
        (Kind::Set, Literal::Set(parts)) => {
            let parts = parts.iter().map(|part| convert(column, Kind::Text, part));
            let mut parts = parts.collect::<Result<Vec<_>, _>>()?;
            parts.sort_by(condition::compare);
            parts.dedup();
            Data::typed("Set", [Data::Array(parts)])
        }
        (Kind::Map, Literal::Map(pairs)) => {
            let pairs = pairs
                .iter()
                .map(|(name, value)| Ok((name.clone(), convert(column, Kind::Int, value)?)));
            let mut pairs = pairs.collect::<Result<Vec<_>, Error>>()?;
            pairs.sort_by(|left, right| left.0.cmp(&right.0));
            Data::Object(pairs)
        }
        (_, Literal::Text(_)) => return Err(wrong("STRING")),
        (_, Literal::Word(_)) => return Err(wrong("INTEGER")),
        (_, Literal::Set(_)) => return Err(wrong("SET")),
        (_, Literal::Map(_)) => return Err(wrong("MAP")),
    })
}

/// Returns a column of a statement.
fn column<'a>(path: &[String; 2], table: &'a Table, name: &str) -> Result<&'a Column, Error> {
    table.column(name).ok_or_else(|| {
        let path = path.join(".");
        invalid(format!("Undefined column name {name} in table {path}"))
    })
}

fn tests<'a>(
    path: &[String; 2],
    table: &'a Table,
    restrictions: &[Restriction],
) -> Result<Vec<Test<'a>>, Error> {
    let tests = restrictions.iter().map(|restriction| {
        let column = column(path, table, &restriction.column)?;
        let kind = match restriction.comparison {
            Comparison::Contains => Kind::Text,
            _ => column.kind,
        };
        let values = restriction.values.iter();
        let values = values.map(|value| convert(column, kind, value));
        Ok(Test {
            column,
            comparison: restriction.comparison,
            values: values.collect::<Result<_, _>>()?,
        })
    });
    tests.collect()
}

/// Returns whether the server finds the rows without reading other ones.
fn is_direct(table: &Table, tests: &[Test<'_>]) -> bool {
    let find = |column: &Column| tests.iter().find(|test| test.column.name == column.name);
    let mut partition = table.key().filter(|column| column.role == Role::Partition);
    if !partition.all(|column| find(column).is_some_and(Test::is_exact)) {
        return tests.is_empty();
    }
    let mut is_open = true;
    table
        .columns
        .iter()
        .all(|column| match (find(column), column.role) {
            (_, Role::Partition) => true,
            (Some(_), Role::Regular | Role::Static) => false,
            (None, Role::Regular | Role::Static) => true,
            (None, _) => {
                is_open = false;
                true
            }
            // A range ends the part of the key that the server can use.
            (Some(test), _) => {
                let can_use = is_open;
                is_open &= test.is_exact();
                can_use
            }
        })
}

/// Returns whether the rows have the opposite order of the table.
fn is_reversed(
    path: &[String; 2],
    table: &Table,
    tests: &[Test<'_>],
    order: &[(String, bool)],
) -> Result<bool, Error> {
    let Some((_, is_descending)) = order.first() else {
        return Ok(false);
    };
    let mut partition = table.key().filter(|column| column.role == Role::Partition);
    let is_fixed = |column: &Column| {
        let mut tests = tests.iter();
        tests.any(|test| test.column.name == column.name && test.is_exact())
    };
    if !partition.all(is_fixed) {
        return Err(invalid(
            "ORDER BY is only supported when the partition key is restricted by an EQ or an IN.",
        ));
    }
    for (name, _) in order {
        if !matches!(column(path, table, name)?.role, Role::Clustering { .. }) {
            return Err(invalid(format!(
                "Order by is currently only supported on the clustered columns of the PRIMARY \
                 KEY, got {name}"
            )));
        }
    }
    let declared = table.clustering().zip(order);
    let first = table.clustering().next().is_some_and(|(_, order)| order);
    let is_reversed = first != *is_descending;
    let mut is_known = declared.map(|((column, declared), (name, is_descending))| {
        column.name == name && (declared != *is_descending) == is_reversed
    });
    match is_known.all(|is_known| is_known) {
        true => Ok(is_reversed),
        false => Err(invalid("Unsupported order by relation")),
    }
}

impl Keyspaces {
    /// Returns the rows of a selection in their order, and whether the order is reversed.
    pub fn select(
        &self,
        path: &[String; 2],
        selection: &Selection,
    ) -> Result<(Vec<Data>, bool), Error> {
        let table = self.table(path)?;
        let tests = tests(path, table, &selection.restrictions)?;
        if !selection.allows_filtering && !is_direct(table, &tests) {
            return Err(invalid(NO_FILTERING));
        }
        let is_reversed = is_reversed(path, table, &tests, &selection.order)?;
        let mut rows = self.rows(path);
        rows.retain(|row| tests.iter().all(|test| test.accepts(row)));
        rows.sort_by(|left, right| table.compare(left, right, is_reversed));
        Ok((rows, is_reversed))
    }

    /// Returns the path of a table. A name can have no keyspace.
    fn resolve(&self, name: &Name, keyspace: Option<&str>) -> Result<[String; 2], Error> {
        let keyspace = name.keyspace.as_deref().or(keyspace).ok_or_else(|| {
            invalid(
                "No keyspace has been specified. USE a keyspace, or explicitly specify \
                 keyspace.tablename",
            )
        })?;
        Ok([keyspace.to_owned(), name.name.clone()])
    }

    /// Runs a statement. `keyspace` completes the names without a keyspace.
    pub fn run(&mut self, text: &str, keyspace: Option<&str>) -> Result<Answer, Error> {
        match parser::read(text).map_err(Error::Syntax)? {
            Statement::Select {
                columns,
                table,
                selection,
                limit,
            } => {
                let path = self.resolve(&table, keyspace)?;
                let table = self.table(&path)?;
                let names: Vec<String> = match columns {
                    Columns::Count => {
                        let (rows, _) = self.select(&path, &selection)?;
                        let count = Data::integer(rows.len() as i64);
                        return Ok(Some((vec!["count".to_owned()], vec![vec![count]])));
                    }
                    Columns::All => {
                        let columns = table.columns.iter();
                        columns.map(|column| column.name.to_owned()).collect()
                    }
                    Columns::Names(names) => names,
                };
                let columns = names.iter().map(|name| column(&path, table, name));
                let columns = columns.collect::<Result<Vec<_>, _>>()?;
                let (rows, _) = self.select(&path, &selection)?;
                let rows = rows.iter().take(limit.unwrap_or(usize::MAX)).map(|row| {
                    let columns = columns.iter();
                    columns.map(|column| column.value(row).clone()).collect()
                });
                let rows = rows.collect();
                Ok(Some((names, rows)))
            }
            Statement::Insert {
                table,
                values,
                is_new,
            } => {
                let path = self.resolve(&table, keyspace)?;
                let changes = self.values(&path, &values)?;
                let check = is_new.then_some(None);
                self.write(&path, &changes, &changes, check)
            }
            Statement::Update {
                table,
                values,
                key,
                check,
            } => {
                let path = self.resolve(&table, keyspace)?;
                let changes = self.values(&path, &values)?;
                if let Some((column, _)) = changes.iter().find(|(column, _)| column.is_key()) {
                    let name = column.name;
                    return Err(invalid(format!(
                        "PRIMARY KEY part {name} found in SET part"
                    )));
                }
                let key = self.key(&path, &key)?;
                self.write(&path, &key, &changes, check.as_ref().map(Some))
            }
            Statement::Delete { table, key, check } => {
                let path = self.resolve(&table, keyspace)?;
                self.delete(&path, &key, check.as_ref())
            }
            Statement::Truncate(table) => {
                let path = self.resolve(&table, keyspace)?;
                self.table_mut(&path)?.rows.clear();
                Ok(None)
            }
            Statement::DescribeKeyspaces => Ok(Some(structure::keyspaces(self))),
            Statement::DescribeTables => Ok(Some(structure::tables(self, keyspace))),
            Statement::DescribeTable(table) => {
                let path = self.resolve(&table, keyspace)?;
                self.table(&path)?;
                Ok(Some(structure::table(self, &path)))
            }
        }
    }

    fn values(
        &self,
        path: &[String; 2],
        values: &[(String, Literal)],
    ) -> Result<Vec<(Column, Data)>, Error> {
        let table = self.table(path)?;
        let values = values.iter().map(|(name, value)| {
            let column = column(path, table, name)?;
            Ok((*column, convert(column, column.kind, value)?))
        });
        values.collect()
    }

    /// Returns the values that a condition gives the columns of the key.
    fn key(
        &self,
        path: &[String; 2],
        restrictions: &[Restriction],
    ) -> Result<Vec<(Column, Data)>, Error> {
        let tests = tests(path, self.table(path)?, restrictions)?;
        let values = tests.into_iter().map(|mut test| {
            let name = test.column.name;
            if !test.column.is_key() {
                let message = format!("Non PRIMARY KEY columns found in where clause: {name}");
                return Err(invalid(message));
            }
            Ok((*test.column, test.values.remove(0)))
        });
        values.collect()
    }

    /// Writes the values of a row. The row appears if it does not exist.
    ///
    /// `check` contains the condition for the present row. The inner `None` stands for a row
    /// that must not exist.
    fn write(
        &mut self,
        path: &[String; 2],
        key: &[(Column, Data)],
        changes: &[(Column, Data)],
        check: Option<Option<&Check>>,
    ) -> Result<Answer, Error> {
        let table = self.table(path)?;
        for column in table.key() {
            let value = key.iter().find(|(part, _)| part.name == column.name);
            if value.is_none_or(|(_, value)| *value == Data::Null) {
                let part = match column.role {
                    Role::Partition => "partition key parts",
                    _ => "clustering keys",
                };
                return Err(invalid(format!("Some {part} are missing: {}", column.name)));
            }
        }
        let fields = key
            .iter()
            .map(|(column, value)| (column.name.to_owned(), value.clone()));
        let mut row = table.row(&Data::Object(fields.collect()));
        let position = table
            .rows
            .iter()
            .position(|other| table.is_same(other, &row));
        let present = position.map(|position| &table.rows[position]);
        if let Some(refusal) = refusal(path, table, present, check)? {
            return Ok(Some(refusal));
        }
        if let Some(present) = present {
            row = present.clone();
        }
        if let Data::Object(fields) = &mut row {
            for (column, value) in changes {
                let field = fields.iter_mut().find(|(name, _)| name == column.name);
                if let Some((_, current)) = field {
                    current.clone_from(value);
                }
            }
        }
        let rows = &mut self.table_mut(path)?.rows;
        match position {
            Some(position) => rows[position] = row,
            None => rows.push(row),
        }
        Ok(check.map(|_| applied()))
    }

    fn delete(
        &mut self,
        path: &[String; 2],
        key: &[Restriction],
        check: Option<&Check>,
    ) -> Result<Answer, Error> {
        self.key(path, key)?;
        let table = self.table(path)?;
        let tests = tests(path, table, key)?;
        let is_selected = |row: &Data| tests.iter().all(|test| test.accepts(row));
        if check.is_some() {
            let present = table.rows.iter().find(|row| is_selected(row));
            if let Some(refusal) = refusal(path, table, present, check.map(Some))? {
                return Ok(Some(refusal));
            }
        }
        let rows = table.rows.iter().filter(|row| !is_selected(row));
        let rows = rows.cloned().collect();
        self.table_mut(path)?.rows = rows;
        Ok(check.map(|_| applied()))
    }
}

fn applied() -> (Vec<String>, Vec<Vec<Data>>) {
    (vec![APPLIED.to_owned()], vec![vec![Data::Bool(true)]])
}

/// Returns the answer to a change whose condition the present row does not meet.
fn refusal(
    path: &[String; 2],
    table: &Table,
    present: Option<&Data>,
    check: Option<Option<&Check>>,
) -> Result<Answer, Error> {
    let columns: Vec<&Column> = match (check, present) {
        (None, _) | (Some(None), None) => return Ok(None),
        // The answer contains the complete row.
        (Some(None), Some(_)) => table.columns.iter().collect(),
        (Some(Some(Check::Exists)), Some(_)) => return Ok(None),
        (Some(Some(Check::Exists)), None) => Vec::new(),
        (Some(Some(Check::Values(restrictions))), present) => {
            let tests = tests(path, table, restrictions)?;
            let row = present.unwrap_or(&Data::Null);
            if tests.iter().all(|test| test.accepts(row)) {
                return Ok(None);
            }
            tests.iter().map(|test| test.column).collect()
        }
    };
    let (mut names, mut values) = (vec![APPLIED.to_owned()], vec![Data::Bool(false)]);
    if let Some(row) = present {
        for column in columns {
            names.push(column.name.to_owned());
            values.push(column.value(row).clone());
        }
    }
    Ok(Some((names, vec![values])))
}
