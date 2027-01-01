//! Reads the rows of a table in pages.

use std::{sync::Arc, time::Instant};

use scylla::{
    cluster::metadata::{ColumnType, NativeType},
    response::PagingState,
};

use super::{
    CassandraStore, ChangePlan, ChangeReport, DocumentChange, DocumentPage, DocumentQuery,
    Documents, Mark, Permit, Place,
    changes::{self, Draft},
    cql::name,
    filter,
    request::Read,
    settle,
    table::{Column, Table},
    work::{Header, Work},
};
use crate::{
    Control, Data, Error, SyntaxProblem,
    value::{parse_hex, write_hex},
};

/// The rows of the first answer. Their size tells how many rows the next answer can contain.
const FIRST_ROWS: usize = 20;
/// The next answer can contain at most the number of rows multiplied by the factor. The first
/// rows can be smaller than the other ones.
const MAX_GROWTH: usize = 10;
/// The size that Yorozu aims at for one answer, in bytes. The protocol limits an answer to 256
/// MB, and a large answer also delays a cancellation.
const ANSWER_BYTES: usize = 8 << 20;
/// A page ends early after the size, in bytes. The next page contains the other rows.
const PAGE_BYTES: usize = 64 << 20;
const UNKNOWN_TABLE: &str = "Yorozu does not know the columns of the table. Read its rows first.";

/// The rows of a page before their translation into documents.
struct Rows {
    header: Vec<Header>,
    values: Vec<Vec<Data>>,
    next: Option<PagingState>,
}

impl Work<'_> {
    /// Reads rows until the page is full, or until no more rows follow.
    async fn rows_of_page(
        &self,
        read: &Read,
        start: Option<PagingState>,
        page_size: usize,
    ) -> Result<Rows, Error> {
        let mut rows = Rows {
            header: Vec::new(),
            values: Vec::new(),
            next: start,
        };
        let mut size = 0;
        let mut count = FIRST_ROWS;
        loop {
            count = count.min(page_size - rows.values.len());
            let read = read.with_page_size(count);
            let answer = self.read(&read, rows.next.take()).await?;
            rows.header = answer.header();
            rows.values.extend(answer.values()?);
            rows.next = answer.next.clone();
            size += answer.size();
            if rows.next.is_none() || rows.values.len() >= page_size || size >= PAGE_BYTES {
                return Ok(rows);
            }
            let average = size / rows.values.len().max(1);
            let fitting = (ANSWER_BYTES / average.max(1)).max(1);
            count = fitting.min(count.saturating_mul(MAX_GROWTH));
        }
    }
}

impl CassandraStore {
    fn drafts(
        &self,
        place: &Place,
        changes: &[DocumentChange],
    ) -> Result<Vec<Option<Draft>>, Error> {
        let table = self.table(place);
        let table = table.ok_or_else(|| Error::NotPossible(UNKNOWN_TABLE.to_owned()))?;
        changes::drafts(place, &table, changes)
    }
}

/// Writes an example value for the condition of a column.
fn example(column: &Column) -> Option<&'static str> {
    let ColumnType::Native(kind) = &column.kind else {
        return None;
    };
    Some(match kind {
        NativeType::Ascii | NativeType::Text => "'a-42'",
        NativeType::Uuid => "6774a1c0-0000-4000-8000-000000000000",
        NativeType::Timeuuid => "6774a1c0-0000-1000-8000-000000000000",
        NativeType::Timestamp => "'2027-01-01T09:00:00.000Z'",
        NativeType::Date => "'2027-01-01'",
        NativeType::Time => "'09:00:00'",
        NativeType::Inet => "'192.0.2.1'",
        NativeType::Blob => "0xcafe",
        NativeType::Boolean => "true",
        _ => "42",
    })
}

/// Writes a condition for the partition key of a table.
fn example_condition(table: &Table) -> Option<String> {
    let key = table.key().filter(|column| column.role.is_partition());
    let parts = key.map(|column| Some(format!("{} = {}", name(&column.name), example(column)?)));
    let parts: Vec<String> = parts.collect::<Option<_>>()?;
    (!parts.is_empty()).then(|| parts.join(" AND "))
}

fn read_mark(Mark(text): &Mark) -> Result<PagingState, Error> {
    let bytes = parse_hex(text).filter(|bytes| !bytes.is_empty());
    let bytes = bytes
        .ok_or_else(|| Error::NotPossible("The mark is not from this connection.".to_owned()))?;
    Ok(PagingState::new_from_raw_bytes(bytes))
}

fn write_mark(state: &PagingState) -> Option<Mark> {
    let bytes = state.as_bytes_slice()?;
    Some(Mark(write_hex(bytes)))
}

impl Documents for CassandraStore {
    fn example(&self, place: &Place) -> String {
        let table = self.table(place);
        let example = table.and_then(|table| example_condition(&table));
        example.unwrap_or_else(|| "id = 42".to_owned())
    }

    fn check(&self, filter: &str) -> Result<(), SyntaxProblem> {
        filter::read(filter).map(|_| ())
    }

    fn page(
        &self,
        place: &Place,
        query: &DocumentQuery,
        after: Option<&Mark>,
        control: &Control,
    ) -> Result<DocumentPage, Error> {
        let condition = filter::read(&query.filter).map_err(Error::Syntax)?;
        let position = after.map(read_mark).transpose()?;
        let page_size = query.page_size.max(1);
        let read = Read::rows(place, &condition, &query.sort, page_size);
        let start = Instant::now();
        let (rows, table) = self.api.run(control, async |work| {
            let known = self.table(place).filter(|_| position.is_some());
            let rows = work.rows_of_page(&read, position, page_size);
            // The first page also finds a change of the keys.
            let (rows, schema) = match known {
                Some(_) => (rows.await, None),
                None => {
                    let (rows, schema) = tokio::join!(rows, work.schema(place));
                    (rows, Some(schema))
                }
            };
            let rows =
                rows.map_err(|error| filter::explain(error, &read, &query.filter, &condition))?;
            let table: Arc<Table> = match known {
                Some(table) if table.has(&rows.header) => table,
                _ => {
                    let schema = match schema {
                        Some(schema) => schema?,
                        None => work.schema(place).await?,
                    };
                    self.learn(place, &schema, &rows.header)
                }
            };
            Ok((rows, table))
        })?;
        let elapsed = start.elapsed();
        let documents = rows.values.into_iter().map(|values| {
            let names = table.columns.iter().map(|column| column.name.clone());
            changes::document(&table, Data::Object(names.zip(values).collect()))
        });
        Ok(DocumentPage {
            documents: documents.collect(),
            next: rows.next.as_ref().and_then(write_mark),
            elapsed,
        })
    }

    fn count(&self, place: &Place, filter: &str, control: &Control) -> Result<u64, Error> {
        let condition = filter::read(filter).map_err(Error::Syntax)?;
        let read = Read::count(place, &condition);
        let rows = self
            .api
            .run(control, async |work| work.rows(&read).await)
            .map_err(|error| filter::explain(error, &read, filter, &condition))?;
        let count = rows.first().and_then(|row| row.first()?.as_integer());
        count
            .and_then(|count| count.try_into().ok())
            .ok_or_else(|| {
                Error::NotPossible("The server did not return the number of rows.".to_owned())
            })
    }

    fn settle(&self, content: Data, _: bool) -> Result<Data, Error> {
        settle::settle(content)
    }

    fn copy(&self, place: &Place, content: &Data) -> Data {
        // Without the description, the plan refuses the values.
        let table = self.table(place);
        table.map_or_else(|| content.clone(), |table| changes::copy(&table, content))
    }

    fn plan(&self, place: &Place, changes: &[DocumentChange]) -> Result<ChangePlan, Error> {
        let mut plan = ChangePlan::default();
        for draft in self.drafts(place, changes)?.into_iter().flatten() {
            let commands = draft.steps.into_iter().map(|step| step.text);
            plan.commands.extend(commands);
            for note in draft.notes {
                if !plan.notes.contains(&note) {
                    plan.notes.push(note);
                }
            }
        }
        plan.is_atomic = plan.commands.len() == 1;
        Ok(plan)
    }

    fn apply(
        &self,
        place: &Place,
        changes: &[DocumentChange],
        permit: Permit,
        control: &Control,
    ) -> Result<ChangeReport<DocumentChange>, Error> {
        let drafts = self.drafts(place, changes)?;
        self.perform(&drafts, permit, control)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_mark_returns() {
        let mark = Mark("0A00FF".to_owned());
        let state = read_mark(&mark).unwrap();
        assert!(write_mark(&state).unwrap().0.eq_ignore_ascii_case(&mark.0));
        for text in ["", "x", "abc"] {
            assert!(read_mark(&Mark(text.to_owned())).is_err());
        }
        assert_eq!(write_mark(&PagingState::start()), None);
    }
}
