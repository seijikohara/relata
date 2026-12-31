//! Runs the commands of a console.

use std::{ops::Range, sync::Arc, time::Duration};

use gpui_kit::{
    AppContext as _, AsyncWindowContext, Context, Focusable as _, Task, WeakEntity, Window,
};
use yorozu_core::{Access, Command, Control, Data, DataStore, Error, Place};

use super::{
    Activity, ConsoleEvent, ConsoleTab, Question, Shown,
    answers::{Answer, Collected, Content},
};
use crate::{
    format,
    model::Run,
    settings::Settings,
    ui::{
        graph::Source,
        sql::log::{LogLine, Tone, excerpt, mark_problem},
    },
};

/// The end of a command.
struct Finished {
    collected: Collected,
    result: Result<Duration, Error>,
    /// The start in seconds since 1970.
    time: i64,
}

/// Where the commands run.
#[derive(Clone)]
struct Destination {
    store: Arc<DataStore>,
    place: Option<Place>,
    limit: usize,
    control: Control,
}

impl Destination {
    /// Returns the database for more nodes of a graph.
    fn source(&self) -> Source {
        Source {
            store: self.store.clone(),
            place: self.place.clone(),
        }
    }
}

/// Returns whether the user has to decide before the commands run.
pub(super) fn needs_decision(store: &DataStore, commands: &[Command]) -> bool {
    is_refused(store, commands) || commands.iter().any(|command| command.danger.is_some())
}

/// Returns whether a protected connection refuses one of the commands.
pub(super) fn is_refused(store: &DataStore, commands: &[Command]) -> bool {
    let has_change = commands
        .iter()
        .any(|command| command.access == Access::Write);
    has_change && !store.allows_changes()
}

impl ConsoleTab {
    /// Runs the selected commands, or the command at the cursor.
    pub fn run_selection(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let selection = self.editor.read(cx).selected_range();
        self.plan(selection, window, cx);
    }

    /// Runs all commands of the editor.
    pub fn run_all(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let end = self.editor.read(cx).text().len();
        self.plan(0..end, window, cx);
    }

    /// Checks the commands before they run.
    fn plan(&mut self, selection: Range<usize>, window: &mut Window, cx: &mut Context<Self>) {
        if self.is_running() {
            return;
        }
        let Some(store) = self.open_store(cx) else {
            return;
        };
        let text = self.editor.read(cx).value();
        let commands = store.console().plan(&text, selection);
        let place = self.place(cx);
        self.question = None;
        if needs_decision(&store, &commands) {
            self.question = Some(Question {
                commands,
                place,
                text,
            });
        } else if !commands.is_empty() {
            self.execute(store, commands, place, window, cx);
        }
        cx.notify();
    }

    /// Runs the commands that the user confirmed.
    pub(super) fn run_anyway(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(store) = self.open_store(cx) else {
            return;
        };
        // The permission can end while the question is open.
        let is_allowed = |question: &mut Question| !is_refused(&store, &question.commands);
        if let Some(question) = self.question.take_if(is_allowed) {
            self.execute(store, question.commands, question.place, window, cx);
        }
        self.focus_handle(cx).focus(window, cx);
    }

    /// Returns the database. Asks the window to connect if it is closed.
    fn open_store(&self, cx: &mut Context<Self>) -> Option<Arc<DataStore>> {
        let id = self.id.clone()?;
        let store = self.store(cx);
        if store.is_none() {
            cx.emit(ConsoleEvent::Connect(id));
        }
        store
    }

    /// Stops the running command.
    pub(super) fn stop(&mut self) {
        if let Activity::Running { control, .. } = &self.activity {
            control.cancel();
        }
    }

    /// Runs the commands one after the other. An error stops the rest.
    fn execute(
        &mut self,
        store: Arc<DataStore>,
        commands: Vec<Command>,
        place: Option<Place>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.clear(cx);
        let destination = Destination {
            store,
            place,
            limit: Settings::get(cx).result_limit(),
            control: Control::default(),
        };
        let control = destination.control.clone();
        let task = cx.spawn_in(window, async move |this, cx| {
            let place = destination.place.clone();
            let has_changes = run_all(commands, destination, &this, cx).await;
            let _ = this.update(cx, |this, cx| {
                if let Some(place) = place.filter(|_| has_changes) {
                    this.find_created(&place, cx);
                }
                this.finish(cx);
            });
        });
        self.start("Running…", control, task, cx);
    }

    /// Reads the databases again if a change can have created the selected one.
    fn find_created(&self, place: &Place, cx: &mut Context<Self>) {
        if let Some(id) = self.id.clone().filter(|_| self.is_missing(place, cx)) {
            self.connections
                .update(cx, |connections, cx| connections.read_places(&id, None, cx));
        }
    }

    /// Removes the results of the previous commands.
    fn clear(&mut self, cx: &mut Context<Self>) {
        self.question = None;
        self.answers.clear();
        self.log.clear();
        self.shown = Shown::Log;
        mark_problem(&self.editor, None, cx);
    }

    fn start(
        &mut self,
        label: &'static str,
        control: Control,
        task: Task<()>,
        cx: &mut Context<Self>,
    ) {
        self.activity = Activity::Running {
            control,
            label,
            _task: task,
        };
        cx.notify();
    }

    fn finish(&mut self, cx: &mut Context<Self>) {
        self.activity = Activity::Idle;
        cx.notify();
    }

    /// Adds the results of a command. Returns whether the next one can run.
    fn receive(
        &mut self,
        command: &Command,
        destination: &Destination,
        finished: Finished,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let Finished {
            mut collected,
            result,
            time,
        } = finished;
        let masked = destination.store.console().mask_secrets(&command.text);
        let elapsed = result.as_ref().copied().unwrap_or_default();
        let rows = collected.row_count();
        let connections = self.connections.read(cx);
        let entry = self.id.as_ref().and_then(|id| connections.entry(id));
        if let Some(entry) = entry {
            let run = Run {
                sql: masked.clone().into(),
                connection: entry.saved.id.clone(),
                connection_name: entry.saved.name.clone(),
                time,
                duration: elapsed,
                rows,
                has_failed: result.is_err(),
                place: destination.place.clone(),
            };
            self.history.update(cx, |history, _| history.add(run));
        }
        let mut messages = std::mem::take(&mut collected.messages);
        if messages.is_empty() && rows.is_none() && result.is_ok() {
            messages.push("Done".to_owned());
        }
        for message in messages {
            let line = LogLine::new(Tone::Good, message).detail(excerpt(&masked));
            self.log.push(line.elapsed(elapsed));
        }
        for (content, limit) in collected.into_contents(destination.limit) {
            let source = destination.source();
            let answer = Answer::new(&masked, content, limit, elapsed, source, window, cx);
            self.answers.push(answer);
        }
        self.shown = if self.answers.is_empty() {
            Shown::Log
        } else {
            Shown::Answer(0)
        };
        cx.notify();
        match result {
            Ok(_) => true,
            Err(error) => {
                self.show_error(error, command, &masked, cx);
                false
            }
        }
    }

    /// Shows an error. `masked` is the text of the command without its passwords.
    fn show_error(
        &mut self,
        error: Error,
        command: &Command,
        masked: &str,
        cx: &mut Context<Self>,
    ) {
        let line = match error {
            Error::Canceled => LogLine::new(Tone::Warning, "Stopped"),
            error => LogLine::of_error(&error, &command.text, command.range.start),
        };
        let line = line.detail(excerpt(masked));
        mark_problem(&self.editor, Some(&line), cx);
        self.log.push(line);
        self.shown = Shown::Log;
        cx.notify();
    }

    /// Shows how the server would run the command at the cursor.
    pub(super) fn explain(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.is_running() || !self.has_plans(cx) {
            return;
        }
        let Some(store) = self.open_store(cx) else {
            return;
        };
        let selection = self.editor.read(cx).selected_range();
        let text = self.editor.read(cx).value();
        let commands = store.console().plan(&text, selection);
        let Some(command) = commands.into_iter().next() else {
            return;
        };
        self.clear(cx);
        let control = Control::default();
        let source = Source {
            store,
            place: self.place(cx),
        };
        let reading = cx.background_spawn({
            let (command, control, source) = (command.clone(), control.clone(), source.clone());
            async move {
                let console = source.store.console();
                console.explain(&command, source.place.as_ref(), &control)
            }
        });
        let task = cx.spawn_in(window, async move |this, cx| {
            let result = reading.await;
            let _ = this.update_in(cx, |this, window, cx| {
                this.show_plan(&command, result, source, window, cx);
                this.finish(cx);
            });
        });
        self.start("Reading the plan…", control, task, cx);
    }

    fn show_plan(
        &mut self,
        command: &Command,
        result: Result<Option<Data>, Error>,
        source: Source,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let masked = source.store.console().mask_secrets(&command.text);
        match result {
            Ok(Some(plan)) => {
                let content = Content::Plan(Arc::new(plan));
                let answer =
                    Answer::new(&masked, content, None, Duration::ZERO, source, window, cx);
                self.answers.push(answer);
                self.shown = Shown::Answer(0);
            }
            Ok(None) => {
                let line = LogLine::new(Tone::Plain, "The database has no plan for the command");
                self.log.push(line.detail(excerpt(&masked)));
            }
            Err(error) => self.show_error(error, command, &masked, cx),
        }
    }
}

/// Runs the commands until the first error. Returns whether one of them changed something.
async fn run_all(
    commands: Vec<Command>,
    destination: Destination,
    this: &WeakEntity<ConsoleTab>,
    cx: &mut AsyncWindowContext,
) -> bool {
    let mut has_changes = false;
    for command in &commands {
        let running = cx.background_spawn({
            let (command, destination) = (command.clone(), destination.clone());
            async move { run(&command, &destination) }
        });
        let finished = running.await;
        has_changes |= command.access == Access::Write && finished.result.is_ok();
        let can_continue = this.update_in(cx, |this, window, cx| {
            this.receive(command, &destination, finished, window, cx)
        });
        if !can_continue.unwrap_or(false) {
            break;
        }
    }
    has_changes
}

/// Runs a command. Only a change gets the permission.
fn run(command: &Command, destination: &Destination) -> Finished {
    let Destination {
        store,
        place,
        limit,
        control,
    } = destination;
    let time = format::now();
    let mut collected = Collected::default();
    let permit = match command.access {
        Access::Read => Ok(None),
        Access::Write => store.permit().map(Some),
    };
    let result = permit.and_then(|permit| {
        let mut add = |reply| collected.add(reply);
        let console = store.console();
        console.run(command, place.as_ref(), *limit, permit, control, &mut add)
    });
    Finished {
        collected,
        result,
        time,
    }
}
