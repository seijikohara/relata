//! Runs the statements of an SQL editor.

use std::{ops::Range, sync::Arc, time::Duration};

use gpui_kit::{
    App, AppContext as _, AsyncApp, AsyncWindowContext, Context, Focusable as _, SharedString,
    WeakEntity, Window,
};
use yorozu_core::{
    Connection, Control, Cursor, Error, Notice, Outcome, ScriptStatement, Session, plan_script,
};
use yorozu_sql::{changes_names, mask_failed_statement, mask_message, mask_secrets};

use super::{
    Activity, Question, Shown, SqlEvent, SqlTab,
    answers::{Answer, Collected},
    log::{LogLine, Tone, excerpt, mark_problem},
};
use crate::{
    format,
    model::Run,
    settings::Settings,
    ui::{
        exchange::export::{self, Insert, Request, Source},
        notices,
    },
};

/// The end of a statement.
struct Finished {
    collected: Collected,
    result: Result<Outcome, Error>,
    /// The start in seconds since 1970.
    time: i64,
}

impl SqlTab {
    /// Runs the selected statements, or the statement at the cursor.
    pub fn run_selection(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let selection = self.editor.read(cx).selected_range();
        self.plan(selection, window, cx);
    }

    /// Runs all statements of the editor.
    pub fn run_all(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let end = self.editor.read(cx).text().len();
        self.plan(0..end, window, cx);
    }

    /// Checks the statements before they run.
    fn plan(&mut self, selection: Range<usize>, window: &mut Window, cx: &mut Context<Self>) {
        if self.is_running() {
            return;
        }
        let Some(connection) = self.open_connection(cx) else {
            return;
        };
        let text = self.editor.read(cx).value();
        let statements = plan_script(
            connection.engine(),
            &text,
            selection,
            connection.allows_changes(),
        );
        self.question = None;
        if let Some(refusal) = statements.iter().find_map(|statement| statement.refusal) {
            self.question = Some(Question::Refused(refusal));
        } else if statements
            .iter()
            .any(|statement| !statement.dangers.is_empty())
        {
            self.question = Some(Question::Dangers(statements));
        } else if !statements.is_empty() {
            self.execute(connection, statements, window, cx);
        }
        cx.notify();
    }

    /// Runs the statements that the user confirmed.
    pub(super) fn run_anyway(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(Question::Dangers(statements)) = self.question.take() else {
            return;
        };
        if let Some(connection) = self.open_connection(cx) {
            self.execute(connection, statements, window, cx);
        }
        self.focus_handle(cx).focus(window, cx);
    }

    /// Returns the connection. Asks the window to connect if it is closed.
    fn open_connection(&self, cx: &mut Context<Self>) -> Option<Arc<Connection>> {
        let id = self.id.clone()?;
        let connections = self.connections.read(cx);
        let connection = connections.open(&id).map(|open| open.connection.clone());
        if connection.is_none() {
            cx.emit(SqlEvent::Connect(id));
        }
        connection
    }

    /// Stops the running statement.
    pub(super) fn stop(&mut self) {
        if let Activity::Running { control, .. } = &self.activity {
            control.cancel();
        }
    }

    /// Runs the statements one after the other. An error stops the rest.
    fn execute(
        &mut self,
        connection: Arc<Connection>,
        statements: Vec<ScriptStatement>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let control = self.start("Running…", cx);
        self.answers.clear();
        self.log.clear();
        self.shown = Shown::Log;
        mark_problem(&self.editor, None, cx);
        let limit = Settings::get(cx).result_limit();
        let session = self.session.clone();
        let follow_names = self.follow_names();
        cx.spawn_in(window, async move |this, cx| {
            let Some(session) =
                prepare_session(session, connection, control.clone(), &this, cx).await
            else {
                return;
            };
            let changed_names =
                run_all(session.clone(), statements, limit, control, &this, cx).await;
            let _ = this.update(cx, |this, cx| this.finish(cx));
            follow_names(session, changed_names, cx);
        })
        .detach();
    }

    fn start(&mut self, label: &'static str, cx: &mut Context<Self>) -> Control {
        let control = Control::default();
        self.activity = Activity::Running {
            control: control.clone(),
            label,
        };
        cx.notify();
        control
    }

    fn finish(&mut self, cx: &mut Context<Self>) {
        self.activity = Activity::Idle;
        cx.notify();
    }

    /// Returns the function that updates the names in the sidebar after a run or after the end
    /// of a transaction. The tab can be closed then.
    fn follow_names(&self) -> impl FnOnce(Arc<Session>, bool, &mut AsyncApp) + use<> {
        let (connections, id) = (self.connections.downgrade(), self.id.clone());
        move |session, changed_names, cx| {
            let Some(id) = id else {
                return;
            };
            // The window can be closed.
            let _ = connections.update(cx, |connections, cx| {
                connections.follow_session(&id, session, changed_names, cx);
            });
        }
    }

    /// Adds the results of a statement. Returns whether the next one can run.
    fn receive(
        &mut self,
        statement: &ScriptStatement,
        finished: Finished,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let Finished {
            mut collected,
            result,
            time,
        } = finished;
        let text = &statement.statement.text;
        let elapsed = result
            .as_ref()
            .map(|outcome| outcome.elapsed)
            .unwrap_or_default();
        let masked = self.mask(text, result.is_err(), cx);
        self.remember(&masked, &collected, elapsed, result.is_err(), time, cx);
        // The statement failed or stopped before the first row of its last result. An
        // empty result would mean that the statement found nothing.
        if result.is_err() {
            collected.tables.pop_if(|table| table.rows.is_empty());
        }
        if let Some(engine) = self.engine(cx) {
            // A warning can repeat a value of the statement.
            let notices = collected.notices.iter().map(|notice| Notice {
                text: mask_message(engine.dialect(), text, &notice.text),
                ..notice.clone()
            });
            self.log
                .extend(notices.map(|notice| LogLine::of_notice(&notice)));
        }
        if collected.tables.is_empty() && result.is_ok() {
            let effect = self
                .engine(cx)
                .map(|engine| collected.effect(engine.dialect(), text));
            let line = LogLine::new(Tone::Good, effect.unwrap_or_default());
            self.log
                .push(line.detail(excerpt(&masked)).elapsed(elapsed));
        }
        for table in collected.tables {
            let columns = table.columns.unwrap_or_default();
            let source = statement.statement.clone();
            let shown = excerpt(&masked).into();
            let answer = Answer::new(shown, source, columns, table.rows, elapsed, window, cx);
            self.answers.push(answer);
        }
        match result {
            Ok(outcome) => {
                if let Some(answer) = self.answers.last_mut() {
                    answer.rest = outcome.rest;
                }
                self.show_answer(cx);
                true
            }
            Err(error) => {
                if matches!(error, Error::Closed) {
                    self.session = None;
                }
                let start = statement.range.start;
                let line = match error {
                    Error::Canceled => LogLine::new(Tone::Warning, "Stopped"),
                    error => LogLine::of_error(&error, text, start),
                };
                let line = line.detail(excerpt(&masked));
                mark_problem(&self.editor, Some(&line), cx);
                self.log.push(line);
                self.shown = Shown::Log;
                cx.notify();
                false
            }
        }
    }

    /// Asks for a file for the visible result.
    pub fn export(&self, window: &mut Window, cx: &mut Context<Self>) {
        let answer = match self.shown {
            Shown::Answer(index) => self.answers.get(index),
            Shown::Log => None,
        };
        let (Some(answer), Some(session)) = (answer, &self.session) else {
            let help = "Run a statement that returns rows, and select its result.";
            notices::inform("There are no rows to export", help, window, cx);
            return;
        };
        let connections = self.connections.read(cx);
        let schema = self
            .id
            .as_ref()
            .and_then(|id| connections.open(id)?.default_schema())
            .map(|entry| entry.schema.name.clone());
        let (source, explanation) = if answer.rest.is_some() {
            (
                Source::Statement(session.clone(), answer.source.clone()),
                "Yorozu runs the statement again, and writes all rows of its result.".to_owned(),
            )
        } else {
            let rows = answer.grid.read(cx).rows(cx);
            (
                Source::Rows(
                    answer.columns.to_vec(),
                    rows.iter().map(|row| row.values.clone()).collect(),
                ),
                format!("The {} of the result.", format::count(answer.count, "row")),
            )
        };
        let request = Request {
            name: "result".to_owned(),
            explanation: explanation.into(),
            insert: Insert::Named(session.engine(), schema.unwrap_or_default()),
            source,
        };
        export::open(request, window, cx);
    }

    /// Shows the first rows, or the messages if no statement returned rows.
    fn show_answer(&mut self, cx: &mut Context<Self>) {
        self.shown = if self.answers.is_empty() {
            Shown::Log
        } else {
            Shown::Answer(0)
        };
        cx.notify();
    }

    /// Returns a statement without its passwords. A statement that failed can have a
    /// mistake before a password.
    fn mask(&self, sql: &str, has_failed: bool, cx: &App) -> String {
        match self.engine(cx) {
            Some(engine) if has_failed => mask_failed_statement(engine.dialect(), sql),
            Some(engine) => mask_secrets(engine.dialect(), sql),
            // The user deleted the connection, so nobody knows the language.
            None => String::new(),
        }
    }

    /// Adds a statement to the history. `masked` is its text without the passwords.
    fn remember(
        &self,
        masked: &str,
        collected: &Collected,
        duration: Duration,
        has_failed: bool,
        time: i64,
        cx: &mut Context<Self>,
    ) {
        let entry = self
            .id
            .as_ref()
            .and_then(|id| self.connections.read(cx).entry(id));
        let Some(entry) = entry else {
            return;
        };
        let run = Run {
            sql: masked.to_owned().into(),
            connection: entry.saved.id.clone(),
            connection_name: entry.saved.name.clone(),
            time,
            duration,
            rows: collected.row_count(),
            has_failed,
            place: None,
        };
        self.history.update(cx, |history, _| history.add(run));
    }

    /// Reads more rows of a result.
    pub(super) fn read_more(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(cursor) = self.answers.get_mut(index).and_then(|answer| {
            answer.is_reading = true;
            answer.rest.take()
        }) else {
            return;
        };
        let control = self.start("Reading more rows…", cx);
        let limit = Settings::get(cx).result_limit();
        let reading = cx.background_spawn(async move { more(cursor, limit, &control) });
        cx.spawn_in(window, async move |this, cx| {
            let (collected, result) = reading.await;
            let _ = this.update_in(cx, |this, window, cx| {
                this.finish(cx);
                this.add_more(index, collected, result, window, cx);
            });
        })
        .detach();
    }

    fn add_more(
        &mut self,
        index: usize,
        collected: Collected,
        result: Result<Outcome, Error>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(answer) = self.answers.get_mut(index) else {
            return;
        };
        answer.is_reading = false;
        let (source, elapsed) = (answer.source.clone(), answer.elapsed);
        let shown = answer.statement.clone();
        let mut last = index;
        for table in collected.tables {
            match table.columns {
                None => self.answers[last].add(table.rows, cx),
                Some(columns) => {
                    let (shown, source) = (shown.clone(), source.clone());
                    let answer =
                        Answer::new(shown, source, columns, table.rows, elapsed, window, cx);
                    last += 1;
                    self.answers.insert(last, answer);
                }
            }
        }
        match result {
            Ok(outcome) => self.answers[last].rest = outcome.rest,
            Err(error) => {
                self.answers[last].problem = Some(match error {
                    Error::Canceled => "Yorozu stopped the statement. Run it again to read more \
                                        rows."
                        .into(),
                    error => SharedString::from(error.to_string()),
                });
            }
        }
        cx.notify();
    }

    /// Shows how the server would run the statement at the cursor.
    pub(super) fn explain(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.is_running() {
            return;
        }
        let Some(connection) = self.open_connection(cx) else {
            return;
        };
        let selection = self.editor.read(cx).selected_range();
        let text = self.editor.read(cx).value();
        let Some(statement) = plan_script(connection.engine(), &text, selection, true)
            .into_iter()
            .next()
        else {
            return;
        };
        self.answers.clear();
        self.log.clear();
        self.shown = Shown::Log;
        mark_problem(&self.editor, None, cx);
        let control = self.start("Reading the plan…", cx);
        let session = self.session.clone();
        let follow_names = self.follow_names();
        cx.spawn_in(window, async move |this, cx| {
            let Some(session) =
                prepare_session(session, connection, control.clone(), &this, cx).await
            else {
                return;
            };
            let sql = statement.statement.text;
            let explaining = cx.background_spawn({
                let (session, sql) = (session.clone(), sql.clone());
                async move { session.explain(&sql, &control) }
            });
            let result = explaining.await;
            let _ = this.update(cx, |this, cx| {
                let masked = this.mask(&sql, result.is_err(), cx);
                let line = match result {
                    Ok(plan) => LogLine {
                        text: Some(plan.into()),
                        ..LogLine::new(Tone::Plain, "Plan")
                    },
                    Err(error) => LogLine::of_error(&error, &sql, statement.range.start),
                };
                let line = line.detail(excerpt(&masked));
                mark_problem(&this.editor, Some(&line), cx);
                this.log.push(line);
                this.finish(cx);
            });
            follow_names(session, false, cx);
        })
        .detach();
    }

    /// Ends the open transaction, and keeps or discards its changes.
    pub(super) fn end_transaction(&mut self, keeps_changes: bool, cx: &mut Context<Self>) {
        let Some(session) = self.session.clone().filter(|_| !self.is_running()) else {
            return;
        };
        if !session.is_in_transaction() {
            return;
        }
        let (label, done) = if keeps_changes {
            ("Committing…", "The changes are saved")
        } else {
            ("Rolling back…", "The changes are discarded")
        };
        self.start(label, cx);
        let ending = cx.background_spawn({
            let session = session.clone();
            async move {
                if keeps_changes {
                    session.commit()
                } else {
                    session.roll_back()
                }
            }
        });
        let follow_names = self.follow_names();
        cx.spawn(async move |this, cx| {
            let result = ending.await;
            let _ = this.update(cx, |this, cx| {
                let line = match result {
                    Ok(()) => LogLine::new(Tone::Good, done),
                    Err(error) => LogLine::new(Tone::Bad, error.to_string()),
                };
                this.log.push(line);
                this.shown = Shown::Log;
                this.finish(cx);
            });
            follow_names(session, false, cx);
        })
        .detach();
    }
}

/// Returns the session of the editor, and opens it for the first statement. The
/// transaction and the settings of the editor do not affect the other tabs.
async fn prepare_session(
    session: Option<Arc<Session>>,
    connection: Arc<Connection>,
    control: Control,
    this: &WeakEntity<SqlTab>,
    cx: &mut AsyncWindowContext,
) -> Option<Arc<Session>> {
    if session.is_some() {
        return session;
    }
    let opening = cx.background_spawn(async move { connection.open_session(&control) });
    let result = opening.await;
    this.update(cx, |this, cx| match result {
        Ok(session) => {
            let session = Arc::new(session);
            this.session = Some(session.clone());
            Some(session)
        }
        Err(error) => {
            this.log
                .push(LogLine::new(Tone::Bad, "Yorozu cannot connect").detail(error.to_string()));
            this.finish(cx);
            None
        }
    })
    .ok()
    .flatten()
}

/// Runs the statements until the first error. Returns whether one of them can have changed the
/// names in the database.
async fn run_all(
    session: Arc<Session>,
    statements: Vec<ScriptStatement>,
    limit: usize,
    control: Control,
    this: &WeakEntity<SqlTab>,
    cx: &mut AsyncWindowContext,
) -> bool {
    let dialect = session.engine().dialect();
    let mut changed_names = false;
    for batch in statements.chunk_by(|first, second| first.batch == second.batch) {
        for statement in (0..batch[0].repeat).flat_map(|_| batch) {
            let (session, control) = (session.clone(), control.clone());
            let sql = statement.statement.clone();
            let running = cx.background_spawn(async move {
                let time = format::now();
                let mut collected = Collected::default();
                let result = session.run(&sql, limit, &control, &mut |event| collected.add(event));
                Finished {
                    collected,
                    result,
                    time,
                }
            });
            let finished = running.await;
            changed_names |=
                finished.result.is_ok() && changes_names(dialect, &statement.statement.text);
            let can_continue = this.update_in(cx, |this, window, cx| {
                this.receive(statement, finished, window, cx)
            });
            if !can_continue.unwrap_or(false) {
                return changed_names;
            }
        }
    }
    changed_names
}

fn more(cursor: Cursor, limit: usize, control: &Control) -> (Collected, Result<Outcome, Error>) {
    let mut collected = Collected::default();
    let result = cursor.more(limit, control, &mut |event| collected.add(event));
    (collected, result)
}
