//! Passes the answers of the server to the user.

use std::{ops::ControlFlow, sync::Arc};

use super::{
    super::{
        request::{PAGE_SIZE, Read},
        work::{Answer, Work},
    },
    script::Words,
    secrets::Secrets,
};
use crate::{Data, Error, Reply};

/// The rows of the first answer. Their size tells how many rows the next answer can contain.
const FIRST_ROWS: usize = 20;
/// The next answer can contain at most the number of rows multiplied by the factor. The first
/// rows can be smaller than the other ones.
const MAX_GROWTH: usize = 10;
/// The size that Yorozu aims at for one answer, in bytes. The protocol limits an answer to 256
/// MB, and a large answer also delays a cancellation.
const ANSWER_BYTES: usize = 8 << 20;
/// A result ends after the size, in bytes. The app keeps all rows in its memory.
const RESULT_BYTES: usize = 64 << 20;

const DONE: &str = "Done.";
const NO_ROWS: &str = "The server returned no rows.";
const LARGE: &str = "Yorozu stopped after 64 MB, because the result is large. Select fewer \
                     columns, or add a LIMIT.";

/// Counts the rows, and keeps only the first ones.
pub(super) struct Results<'a> {
    limit: usize,
    count: usize,
    size: usize,
    columns: Option<Arc<[String]>>,
    is_truncated: bool,
    is_large: bool,
    warnings: Vec<String>,
    on_reply: &'a mut dyn FnMut(Reply),
}

impl<'a> Results<'a> {
    pub fn new(limit: usize, on_reply: &'a mut dyn FnMut(Reply)) -> Self {
        Self {
            limit,
            count: 0,
            size: 0,
            columns: None,
            is_truncated: false,
            is_large: false,
            warnings: Vec::new(),
            on_reply,
        }
    }

    /// Reads the rows of a statement until the limit.
    pub async fn read(&mut self, work: &Work<'_>, read: &Read) -> Result<(), Error> {
        let Some(mut count) = first_rows(read.text()) else {
            let answer = work.read(&read.without_pages(), None).await?;
            return self.add(&answer).map(drop);
        };
        let mut start = None;
        loop {
            // One more row than the limit tells that the result is not complete.
            count = count.min(self.limit.saturating_add(1) - self.count);
            let answer = work.read(&read.with_page_size(count), start).await?;
            if self.add(&answer)?.is_break() {
                return Ok(());
            }
            start = answer.next;
            if start.is_none() {
                return Ok(());
            }
            if self.size >= RESULT_BYTES {
                (self.is_truncated, self.is_large) = (true, true);
                return Ok(());
            }
            let average = self.size / self.count.max(1);
            let fitting = (ANSWER_BYTES / average.max(1)).max(1);
            count = fitting.min(count.saturating_mul(MAX_GROWTH));
        }
    }

    /// Passes the only answer to a change. Another request could repeat the change, so Yorozu
    /// does not ask for more rows.
    pub fn add_last(&mut self, answer: &Answer) -> Result<(), Error> {
        let _ = self.add(answer)?;
        self.is_truncated |= answer.next.is_some();
        Ok(())
    }

    /// Passes the rows of an answer to the user. Breaks at the limit.
    fn add(&mut self, answer: &Answer) -> Result<ControlFlow<()>, Error> {
        for warning in &answer.warnings {
            if !self.warnings.contains(warning) {
                self.warnings.push(warning.clone());
            }
        }
        if answer.rows.is_none() {
            return Ok(ControlFlow::Continue(()));
        }
        let mut rows: Vec<Vec<Data>> = answer.values()?;
        let rest = self.limit - self.count;
        self.is_truncated = rows.len() > rest;
        rows.truncate(rest);
        self.count += rows.len();
        self.size += answer.size();
        let is_first = self.columns.is_none();
        let columns = self.columns.get_or_insert_with(|| {
            let header = answer.header().into_iter();
            header.map(|(name, _)| name).collect()
        });
        if is_first || !rows.is_empty() {
            (self.on_reply)(Reply::Rows {
                columns: columns.clone(),
                rows,
            });
        }
        Ok(match self.is_truncated {
            true => ControlFlow::Break(()),
            false => ControlFlow::Continue(()),
        })
    }

    /// Reports everything except the rows.
    pub fn finish(self, is_change: bool, secrets: &Secrets) {
        let on_reply = self.on_reply;
        if self.is_truncated {
            on_reply(Reply::Truncated);
        }
        if self.is_large {
            on_reply(Reply::Message(LARGE.to_owned()));
        }
        if self.columns.is_none() {
            let message = if is_change { DONE } else { NO_ROWS };
            on_reply(Reply::Message(message.to_owned()));
        }
        for warning in self.warnings {
            on_reply(Reply::Message(secrets.hide(&warning)));
        }
    }
}

/// Returns the number of rows for the first answer, or `None` for all rows in one answer.
///
/// - Some versions of the server also use the number for the rows that a function such as `COUNT`
///   examines at once.
/// - A search for similar vectors has no pages. The server warns about a number below the `LIMIT`.
/// - The server refuses to divide the sorted rows of several partitions into pages.
fn first_rows(text: &str) -> Option<usize> {
    let words = Words::new(text);
    let end = words.tokens.len();
    let from = words.find(0..end, "from").unwrap_or(end);
    let has_function = (0..from).any(|index| words.is_sign(index, "("));
    let order = (from..end).find(|index| words.is(*index, "order") && words.is(index + 1, "by"));
    if let Some(order) = order {
        let has_partitions = words.find(from..order, "in").is_some();
        // Without a small limit, one answer could be too large.
        if has_partitions && limit(&words, order).is_some_and(|limit| limit <= PAGE_SIZE) {
            return None;
        }
    }
    let has_vectors = order.is_some_and(|order| words.find(order..end, "ann").is_some());
    match has_function || has_vectors || words.find(from..end, "group").is_some() {
        true => Some(PAGE_SIZE),
        false => Some(FIRST_ROWS),
    }
}

/// Returns the number of rows that the statement asks for after its order.
fn limit(words: &Words<'_>, order: usize) -> Option<usize> {
    let mut rest = order..words.tokens.len();
    let limit =
        rest.find(|index| words.is(*index, "limit") && !words.is(index - 1, "partition"))?;
    let token = words.tokens.get(limit + 1)?;
    words.text[token.range.clone()].parse().ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_function_examines_many_rows_at_once() {
        for text in [
            "SELECT COUNT(*) FROM a",
            "SELECT a FROM b GROUP BY c",
            "SELECT \"from\", max(a) FROM b",
            "SELECT a FROM b ORDER BY c ANN OF [1, 2] LIMIT 10",
        ] {
            assert_eq!(first_rows(text), Some(PAGE_SIZE), "{text}");
        }
        for text in [
            "SELECT * FROM a WHERE b IN (1, 2)",
            "SELECT \"a(\" FROM b /* GROUP */",
            "SELECT a FROM b WHERE c = 1 ORDER BY d LIMIT 100",
            "DESCRIBE TABLES",
        ] {
            assert_eq!(first_rows(text), Some(FIRST_ROWS), "{text}");
        }
    }

    #[test]
    fn the_sorted_rows_of_several_partitions_have_no_pages() {
        let start = "SELECT a FROM b WHERE c IN (1, 2)";
        for end in [
            "ORDER BY d LIMIT 100",
            "order /* x */ by d DESC PER PARTITION LIMIT 9000 limit 5000 ALLOW FILTERING",
        ] {
            assert_eq!(first_rows(&format!("{start} {end}")), None, "{end}");
        }
        for end in [
            "LIMIT 100",
            "ORDER BY d",
            "ORDER BY d LIMIT 5001",
            "ORDER BY d LIMIT ?",
            "ORDER BY d PER PARTITION LIMIT 2",
            "AND e = ' ORDER BY ' AND \"order by\" = 1 LIMIT 5 -- ORDER BY d LIMIT 5",
            "/* ORDER BY d */ LIMIT 5",
        ] {
            let rows = first_rows(&format!("{start} {end}"));
            assert_eq!(rows, Some(FIRST_ROWS), "{end}");
        }
    }
}
