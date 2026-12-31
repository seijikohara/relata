//! Runs the statements of the user.

use std::{
    ops::{ControlFlow, Range},
    sync::Arc,
    time::{Duration, Instant},
};

use super::{
    Console, Neo4jStore, Permit, Place,
    answer::Summary,
    message::{Effect, Statement},
    script::{Rating, rate, selected, without_mode},
    secrets::mask,
};
use crate::{Access, Control, Data, Error, Reply, ServerError, Suggestions, store};

/// The code for a change in a transaction that only reads.
const ACCESS_MODE: &str = "Neo.ClientError.Statement.AccessMode";
const EXPLAIN: &str = "EXPLAIN ";

/// Counts the rows, and keeps only the first ones.
struct Results<'a> {
    limit: usize,
    count: usize,
    is_reading: bool,
    is_truncated: bool,
    has_columns: bool,
    on_reply: &'a mut dyn FnMut(Reply),
}

impl Results<'_> {
    fn add(&mut self, columns: &Arc<[String]>, mut rows: Vec<Vec<Data>>) -> ControlFlow<()> {
        if columns.is_empty() {
            return ControlFlow::Continue(());
        }
        let is_first = !self.has_columns;
        self.has_columns = true;
        let rest = self.limit - self.count;
        let is_too_long = rows.len() > rest;
        rows.truncate(rest);
        self.count += rows.len();
        if is_first || !rows.is_empty() {
            (self.on_reply)(Reply::Rows {
                columns: columns.clone(),
                rows,
            });
        }
        self.is_truncated |= is_too_long;
        // The server discards a change if nobody reads the answer until its end.
        if is_too_long && self.is_reading {
            ControlFlow::Break(())
        } else {
            ControlFlow::Continue(())
        }
    }

    /// Reports everything except the rows.
    fn finish(self, summary: Option<Summary>) {
        let on_reply = self.on_reply;
        if self.is_truncated {
            on_reply(Reply::Truncated);
        }
        let Some(mut summary) = summary else {
            return;
        };
        let plan = summary.plan();
        if let Some(counters) = &summary.counters {
            // `EXPLAIN` gives only a plan.
            let is_empty = !self.has_columns && plan.is_none();
            if counters.has_changes() || is_empty {
                on_reply(Reply::Message(counters.to_string()));
            }
        }
        if let Some(plan) = plan {
            on_reply(Reply::Value(plan));
        }
        for warning in summary.warnings() {
            on_reply(Reply::Message(warning));
        }
    }
}

impl Console for Neo4jStore {
    fn language(&self) -> store::Language {
        store::Language::Cypher
    }

    fn plan(&self, text: &str, selection: Range<usize>) -> Vec<store::Command> {
        let ranges = selected(text, selection).into_iter();
        ranges
            .map(|range| {
                let text = &text[range.clone()];
                let Rating { access, danger, .. } = rate(text);
                store::Command {
                    range,
                    text: text.to_owned(),
                    access,
                    danger,
                }
            })
            .collect()
    }

    fn run(
        &self,
        command: &store::Command,
        place: Option<&Place>,
        limit: usize,
        permit: Option<Permit>,
        control: &Control,
        on_reply: &mut dyn FnMut(Reply),
    ) -> Result<Duration, Error> {
        // The text decides, because the caller can have changed the other fields.
        let Rating {
            access, has_parts, ..
        } = rate(&command.text);
        if permit.is_none() && access == Access::Write {
            return Err(Error::Protected);
        }
        let statement = Statement {
            access,
            effect: match access {
                Access::Read => Effect::Nothing,
                Access::Write if has_parts => Effect::Parts,
                Access::Write => Effect::Change,
            },
            ..Statement::read(&command.text)
        };
        let database = self.database(place);
        let mut results = Results {
            limit,
            count: 0,
            is_reading: access == Access::Read,
            is_truncated: false,
            has_columns: false,
            on_reply,
        };
        let start = Instant::now();
        let result = self.api.run(control, access, async |work| {
            work.run(database, &statement, &mut |columns, rows| {
                results.add(columns, rows)
            })
            .await
        });
        let time = start.elapsed();
        match result {
            Ok(summary) => {
                results.finish(summary);
                Ok(time)
            }
            // The server found a change that Yorozu did not recognize.
            Err(Error::Server(ServerError { code, .. }))
                if permit.is_none() && code == ACCESS_MODE =>
            {
                Err(Error::Protected)
            }
            Err(error) => Err(error),
        }
    }

    fn explain(
        &self,
        command: &store::Command,
        place: Option<&Place>,
        control: &Control,
    ) -> Result<Option<Data>, Error> {
        let (_, text) = without_mode(&command.text);
        let mut statement = Statement::read(format!("{EXPLAIN}{text}"));
        statement.origin.start = EXPLAIN.len();
        if rate(&statement.text).access == Access::Write {
            return Err(Error::NotPossible(
                "Yorozu cannot find the start of the statement, so the server could run it. \
                 Write the first words without codes such as \\u0041."
                    .to_owned(),
            ));
        }
        let database = self.database(place);
        let summary = self.api.run(control, Access::Read, async |work| {
            let on_rows = &mut |_: &_, _| ControlFlow::Continue(());
            work.run(database, &statement, on_rows).await
        })?;
        Ok(summary.and_then(|mut summary| summary.plan()))
    }

    fn suggest(&self, text: &str, offset: usize, place: Option<&Place>) -> Suggestions {
        self.names.suggest(self.database(place), text, offset)
    }

    fn mask_secrets(&self, text: &str) -> String {
        mask(text)
    }
}
