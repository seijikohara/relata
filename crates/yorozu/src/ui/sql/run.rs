//! Runs the statements of an SQL editor.

use std::{ops::Range, sync::Arc, time::Duration};

use gpui_kit::{
    AppContext as _, AsyncWindowContext, Context, Focusable as _, SharedString, WeakEntity, Window,
    component::{
        highlighter::{Diagnostic, DiagnosticSeverity},
        input::RopeExt as _,
    },
};
use yorozu_core::{
    Connection, Control, Cursor, Error, Outcome, ScriptStatement, Session, plan_script,
};
use yorozu_sql::mask_secrets;

use super::{
    Activity, Question, Shown, SqlEvent, SqlTab,
    answers::{Answer, Collected, LogLine, Tone, excerpt},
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
        self.set_problem(None, cx);
        let limit = Settings::get(cx).result_limit();
        let session = self.session.clone();
        cx.spawn_in(window, async move |this, cx| {
            let Some(session) =
                prepare_session(session, connection, control.clone(), &this, cx).await
            else {
                return;
            };
            run_all(session, statements, limit, control, &this, cx).await;
            let _ = this.update(cx, |this, cx| this.finish(cx));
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

    /// Adds the results of a statement. Returns whether the next one can run.
    fn receive(
        &mut self,
        statement: &ScriptStatement,
        finished: Finished,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let Finished {
            collected,
            result,
            time,
        } = finished;
        let text = &statement.statement.text;
        let elapsed = result
            .as_ref()
            .map(|outcome| outcome.elapsed)
            .unwrap_or_default();
        self.remember(text, &collected, elapsed, result.is_err(), time, cx);
        let notices = collected.notices.iter().map(LogLine::of_notice);
        self.log.extend(notices);
        if collected.tables.is_empty() && result.is_ok() {
            let effect = self
                .engine(cx)
                .map(|engine| collected.effect(engine.dialect(), text));
            let line = LogLine::new(Tone::Good, effect.unwrap_or_default());
            self.log.push(line.detail(excerpt(text)).elapsed(elapsed));
        }
        for table in collected.tables {
            let columns = table.columns.unwrap_or_default();
            let source = statement.statement.clone();
            let answer = Answer::new(source, columns, table.rows, elapsed, window, cx);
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
                    Error::Canceled => LogLine::new(Tone::Warning, "Stopped").detail(excerpt(text)),
                    error => LogLine::of_error(&error, text, start),
                };
                self.set_problem(Some(&line), cx);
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

    /// Underlines the part of the text that caused an error.
    fn set_problem(&mut self, line: Option<&LogLine>, cx: &mut Context<Self>) {
        self.editor.update(cx, |editor, cx| {
            let text = editor.text().clone();
            let Some(diagnostics) = editor.diagnostics_mut() else {
                return;
            };
            diagnostics.reset(&text);
            if let Some((line, start)) = line.and_then(|line| Some((line, line.position?))) {
                let start = start.min(text.len());
                let word = text
                    .slice(start..)
                    .chars()
                    .take_while(|character| character.is_alphanumeric() || *character == '_')
                    .map(char::len_utf8)
                    .sum::<usize>();
                let end = (start + word.max(1)).min(text.len());
                let range = text.offset_to_position(start)..text.offset_to_position(end);
                diagnostics.push(
                    Diagnostic::new(range, line.title.clone())
                        .with_severity(DiagnosticSeverity::Error),
                );
            }
            cx.notify();
        });
    }

    /// Moves the cursor to an error.
    pub(super) fn go_to(&mut self, position: usize, window: &mut Window, cx: &mut Context<Self>) {
        self.editor.update(cx, |editor, cx| {
            let position = editor.text().offset_to_position(position);
            editor.set_cursor_position(position, window, cx);
            editor.focus(window, cx);
        });
    }

    /// Adds a statement to the history, without its passwords.
    fn remember(
        &self,
        sql: &str,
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
        let (Some(entry), Some(engine)) = (entry, self.engine(cx)) else {
            return;
        };
        let run = Run {
            sql: mask_secrets(engine.dialect(), sql).into(),
            connection: entry.saved.id.clone(),
            connection_name: entry.saved.name.clone(),
            time,
            duration,
            rows: collected.row_count(),
            has_failed,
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
        let mut last = index;
        for table in collected.tables {
            match table.columns {
                None => self.answers[last].add(table.rows, cx),
                Some(columns) => {
                    let answer =
                        Answer::new(source.clone(), columns, table.rows, elapsed, window, cx);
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
        self.set_problem(None, cx);
        let control = self.start("Reading the plan…", cx);
        let session = self.session.clone();
        cx.spawn_in(window, async move |this, cx| {
            let Some(session) =
                prepare_session(session, connection, control.clone(), &this, cx).await
            else {
                return;
            };
            let sql = statement.statement.text;
            let explaining = cx.background_spawn({
                let sql = sql.clone();
                async move { session.explain(&sql, &control) }
            });
            let result = explaining.await;
            let _ = this.update(cx, |this, cx| {
                let line = match result {
                    Ok(plan) => LogLine {
                        text: Some(plan.into()),
                        ..LogLine::new(Tone::Plain, "Plan").detail(excerpt(&sql))
                    },
                    Err(error) => LogLine::of_error(&error, &sql, statement.range.start),
                };
                this.set_problem(Some(&line), cx);
                this.log.push(line);
                this.finish(cx);
            });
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
        let ending = cx.background_spawn(async move {
            if keeps_changes {
                session.commit()
            } else {
                session.roll_back()
            }
        });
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

async fn run_all(
    session: Arc<Session>,
    statements: Vec<ScriptStatement>,
    limit: usize,
    control: Control,
    this: &WeakEntity<SqlTab>,
    cx: &mut AsyncWindowContext,
) {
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
            let can_continue = this.update_in(cx, |this, window, cx| {
                this.receive(statement, finished, window, cx)
            });
            if !can_continue.unwrap_or(false) {
                return;
            }
        }
    }
}

fn more(cursor: Cursor, limit: usize, control: &Control) -> (Collected, Result<Outcome, Error>) {
    let mut collected = Collected::default();
    let result = cursor.more(limit, control, &mut |event| collected.add(event));
    (collected, result)
}
