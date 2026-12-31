//! The list with the statements that ran before.

use gpui_kit::{Context, Window};
use yorozu_core::PlaceKind;

use super::{
    Shell,
    palette::{self, Entry},
};
use crate::{
    assets::IconName,
    format,
    model::{Run, drafts::Draft},
};

impl Shell {
    /// Lets the user select a statement that ran before.
    pub(super) fn show_history(&self, window: &mut Window, cx: &mut Context<Self>) {
        let entries = self.history_entries(usize::MAX, cx);
        palette::open("Search the SQL history", entries, window, cx);
    }

    /// Returns the newest statements.
    pub(super) fn history_entries(&self, count: usize, cx: &Context<Self>) -> Vec<Entry> {
        let now = format::now();
        let runs = self.history().read(cx).runs().iter();
        runs.take(count)
            .map(|run| {
                let shell = cx.weak_entity();
                let draft = Draft {
                    connection: Some(run.connection.clone()),
                    place: run.place.clone(),
                    sql: run.sql.clone(),
                };
                let icon = if run.has_failed {
                    IconName::CircleAlert
                } else {
                    IconName::FileCode
                };
                let label = run.sql.split_whitespace().collect::<Vec<_>>().join(" ");
                Entry::call("SQL history", icon, label, move |window, cx| {
                    let _ = shell.update(cx, |shell, cx| {
                        let mut draft = draft.clone();
                        // The user can have deleted the connection.
                        let connections = shell.connections().read(cx);
                        draft
                            .connection
                            .take_if(|id| connections.entry(id).is_none());
                        shell.open_draft(draft, window, cx);
                    });
                })
                .detail(describe(run, now))
            })
            .collect()
    }
}

/// Describes the connection, the database, the time, and the result of a statement.
fn describe(run: &Run, now: i64) -> String {
    let result = match run.rows {
        _ if run.has_failed => "failed".to_owned(),
        Some(rows) => format::count(rows as usize, "row"),
        None => "done".to_owned(),
    };
    let duration = format::duration(run.duration);
    let age = format::age(run.time, now);
    let place = run.place.as_ref().map(|place| match place.kind {
        PlaceKind::KeySpace => format!(", database {}", place.name()),
        _ => format!(", {}", place.name()),
    });
    let place = place.unwrap_or_default();
    format!(
        "{}{place}, {result}, {duration}, {age}",
        run.connection_name
    )
}
