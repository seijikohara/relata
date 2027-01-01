//! A tab with the commands for a database without SQL, and their results.

mod answers;
mod examples;
mod export;
pub(in crate::ui) mod highlight;
mod render;
mod results;
mod run;

use std::{ops::Range, rc::Rc, sync::Arc};

use gpui_kit::{
    App, AppContext as _, Context, Entity, EventEmitter, FocusHandle, Focusable, SharedString,
    Subscription, Task, Window,
    component::{
        ActiveTheme as _,
        input::{
            EditorState, GutterDecoration, GutterDecorationCollection, InputEvent,
            highlight_contains,
        },
    },
    px,
};
use yorozu_core::{Command, Control, DataStore, DatabaseKind, Opens, Place, StoreKind};

use self::answers::Answer;
pub use self::answers::View;
use super::{
    Shell,
    data_tree::DataTree,
    graph::GraphView,
    grid::Grid,
    sql::{SUGGESTION_WIDTH, complete::Names, log::LogLine},
};
use crate::{
    model::{ConnectionId, Connections, History, drafts::Draft},
    settings::Settings,
};

/// The characters after which the editor shows suggestions, together with letters and
/// digits. A colon starts a label in Cypher, and a dollar sign an operator in MongoDB.
const TRIGGERS: [&str; 8] = [".", "_", ":", "$", "\"", "'", "`", PATH_SIGN];
/// The sign between the parts of a path. Only a request of a search engine has a path. In the
/// other languages, the sign starts a comment or divides numbers.
const PATH_SIGN: &str = "/";

/// What the window has to do for the console.
#[derive(Clone, Debug)]
pub enum ConsoleEvent {
    /// The text, the connection, or the database changed.
    Changed,
    Connect(ConnectionId),
}

/// The commands that wait for a decision of the user.
#[derive(Clone, Debug)]
struct Question {
    commands: Vec<Command>,
    /// The database for the commands, as the question names it.
    place: Option<Place>,
    /// The text of the editor. Another text ends the question.
    text: SharedString,
}

/// The commands that run now.
#[derive(Debug, Default)]
enum Activity {
    #[default]
    Idle,
    Running {
        control: Control,
        /// The text for the page without results.
        label: &'static str,
        /// Without the task, the answer of the database changes nothing.
        _task: Task<()>,
    },
}

/// The part of the results that the tab shows.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Shown {
    #[default]
    Log,
    Answer(usize),
}

pub struct ConsoleTab {
    connections: Entity<Connections>,
    history: Entity<History>,
    id: Option<ConnectionId>,
    /// The database for a command without a database.
    place: Option<Place>,
    title: SharedString,
    editor: Entity<EditorState>,
    /// The line at the left of the command that the Return key runs.
    mark: GutterDecorationCollection,
    /// The selection for which the line is correct.
    marked: Option<Range<usize>>,
    activity: Activity,
    question: Option<Question>,
    answers: Vec<Answer>,
    log: Vec<LogLine>,
    shown: Shown,
    _subscriptions: Vec<Subscription>,
}

impl EventEmitter<ConsoleEvent> for ConsoleTab {}

/// Opens a console with a text in a new tab, and runs all commands of the text. `place` is
/// the database for a command without a database.
///
/// The console asks the user first if a command changes something.
pub fn open_and_run(
    shell: &mut Shell,
    id: ConnectionId,
    place: Option<Place>,
    text: impl Into<SharedString>,
    window: &mut Window,
    cx: &mut Context<Shell>,
) {
    let draft = Draft {
        connection: Some(id),
        place,
        sql: text.into(),
    };
    shell.open_editor(draft.connection.clone(), draft.place.clone(), window, cx);
    let Some(tab) = shell.console().cloned() else {
        return;
    };
    tab.update(cx, |tab, cx| {
        tab.show(draft, window, cx);
        tab.run_all(window, cx);
    });
}

impl Focusable for ConsoleTab {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.editor.focus_handle(cx)
    }
}

impl ConsoleTab {
    pub fn new(
        connections: Entity<Connections>,
        history: Entity<History>,
        number: usize,
        draft: Draft,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let kind = kind_of(&connections, draft.connection.as_ref(), cx);
        let editor = cx.new(|cx| {
            let editor = EditorState::new(window, cx)
                .line_number(true)
                .auto_close(true)
                .placeholder("Write a command, and press ⌘Return to run it")
                .default_value(draft.sql);
            match kind {
                Some(kind) => editor.language(language(kind)),
                None => editor,
            }
        });
        let tab = cx.weak_entity();
        let names = Names {
            suggest: Box::new(move |text, offset, cx| {
                let tab = tab.upgrade()?;
                let tab = tab.read(cx);
                let place = tab.place(cx);
                let store = tab.store(cx)?;
                let is_path = text.get(..offset)?.ends_with(PATH_SIGN);
                if is_path && store.kind() != StoreKind::Search {
                    return None;
                }
                Some(store.console().suggest(text, offset, place.as_ref()))
            }),
            triggers: &TRIGGERS,
        };
        let mark = editor.update(cx, |editor, cx| {
            editor.set_highlighter_factory(highlight::factory(), cx);
            let completion = editor.lsp_mut();
            completion.completion_provider = Some(Rc::new(names));
            completion.set_completion_highlighter(Rc::new(highlight_contains));
            completion.completion_menu.max_width = px(SUGGESTION_WIDTH);
            editor.create_gutter_decorations_collection(Vec::new(), cx)
        });
        let subscriptions = vec![
            cx.subscribe(&editor, |this, _, event, cx| {
                if matches!(event, InputEvent::Change) {
                    this.marked = None;
                    let text = this.editor.read(cx).value();
                    this.question.take_if(|question| question.text != text);
                    this.mark_command(cx);
                    cx.emit(ConsoleEvent::Changed);
                    cx.notify();
                }
            }),
            // The editor has no event for a new position of the cursor.
            cx.observe(&editor, |this, _, cx| this.mark_command(cx)),
            cx.observe(&connections, |this, _, cx| {
                // Only an open connection knows where a command ends.
                this.marked = None;
                this.mark_command(cx);
                cx.notify();
            }),
            cx.observe_global::<Settings>(|_, cx| cx.notify()),
        ];
        let mut tab = Self {
            connections,
            history,
            id: draft.connection,
            place: draft.place,
            title: format!("Console {number}").into(),
            editor,
            mark,
            marked: None,
            activity: Activity::Idle,
            question: None,
            answers: Vec::new(),
            log: Vec::new(),
            shown: Shown::Log,
            _subscriptions: subscriptions,
        };
        tab.mark_command(cx);
        tab
    }

    /// Returns the connection that runs the commands.
    pub fn connection(&self) -> Option<&ConnectionId> {
        self.id.as_ref()
    }

    pub fn title(&self) -> SharedString {
        self.title.clone()
    }

    /// Returns the editor with the text.
    pub fn editor(&self) -> &Entity<EditorState> {
        &self.editor
    }

    /// Returns the content for the next start of the app.
    pub fn draft(&self, cx: &App) -> Draft {
        Draft {
            connection: self.id.clone(),
            place: self.place.clone(),
            sql: self.editor.read(cx).value(),
        }
    }

    /// Returns whether the editor has no text.
    pub fn is_empty(&self, cx: &App) -> bool {
        self.editor.read(cx).text().len() == 0
    }

    /// Returns whether the tab can take another text. The result of a running command
    /// belongs to the previous one.
    pub fn is_free(&self, cx: &App) -> bool {
        self.is_empty(cx) && !self.is_running()
    }

    /// Returns the titles of the messages about the commands.
    pub fn messages(&self) -> impl Iterator<Item = &SharedString> {
        self.log.iter().map(|line| &line.title)
    }

    /// Returns the beginnings of the commands in the messages and in the results.
    pub fn excerpts(&self) -> Vec<String> {
        let messages = self.log.iter().map(|line| &line.detail);
        let results = self.answers.iter().map(|answer| &answer.command);
        messages.chain(results).map(ToString::to_string).collect()
    }

    /// Returns the view and the number of values of every result.
    pub fn results(&self) -> impl Iterator<Item = (View, usize)> {
        let answers = self.answers.iter();
        answers.map(|answer| (answer.view, answer.content.count()))
    }

    /// Returns the table of the selected result.
    pub fn grid(&self) -> Option<&Entity<Grid>> {
        let answer = self.answer()?;
        match answer.view {
            View::Elements => answer.elements.as_ref(),
            _ => answer.grid.as_ref(),
        }
    }

    /// Returns the picture of the selected result.
    pub fn graph(&self) -> Option<&Entity<GraphView>> {
        self.answer()?.graph.as_ref()
    }

    /// Returns the tree of the selected result.
    pub fn tree(&self) -> Option<&Entity<DataTree>> {
        self.answer()?.tree.as_ref()
    }

    /// Explains that the selected result is not complete.
    pub fn note(&self) -> Option<String> {
        self.answer()?.note()
    }

    fn answer(&self) -> Option<&Answer> {
        match self.shown {
            Shown::Answer(index) => self.answers.get(index),
            Shown::Log => None,
        }
    }

    /// Selects a view of the selected result.
    pub fn show_view(&mut self, view: View, window: &mut Window, cx: &mut Context<Self>) {
        if let Shown::Answer(index) = self.shown
            && let Some(answer) = self.answers.get_mut(index)
        {
            answer.show(view, window, cx);
            cx.notify();
        }
    }

    /// Replaces the text, the connection, and the database.
    pub fn show(&mut self, draft: Draft, window: &mut Window, cx: &mut Context<Self>) {
        // The running command belongs to the previous text.
        self.stop();
        self.activity = Activity::Idle;
        self.set_connection(draft.connection, cx);
        self.set_place(draft.place, cx);
        self.set_text(draft.sql, window, cx);
        cx.emit(ConsoleEvent::Changed);
    }

    fn set_text(&mut self, text: SharedString, window: &mut Window, cx: &mut Context<Self>) {
        self.editor.update(cx, |editor, cx| {
            editor.replace_all(text, window, cx);
        });
    }

    fn set_connection(&mut self, id: Option<ConnectionId>, cx: &mut Context<Self>) {
        if self.id == id || self.is_running() {
            return;
        }
        self.id = id;
        // The other connection has other databases.
        self.place = None;
        self.question = None;
        if let Some(kind) = self.kind(cx) {
            self.editor.update(cx, |editor, cx| {
                editor.set_highlighter(language(kind), cx);
            });
        }
        self.marked = None;
        self.mark_command(cx);
        cx.emit(ConsoleEvent::Changed);
        cx.notify();
    }

    /// Selects the database for the commands.
    pub fn set_place(&mut self, place: Option<Place>, cx: &mut Context<Self>) {
        if self.place == place || self.is_running() {
            return;
        }
        self.place = place;
        self.question = None;
        cx.emit(ConsoleEvent::Changed);
        cx.notify();
    }

    fn kind(&self, cx: &App) -> Option<StoreKind> {
        kind_of(&self.connections, self.id.as_ref(), cx)
    }

    /// Returns whether the database can explain a command. Redis has no such function.
    fn has_plans(&self, cx: &App) -> bool {
        self.kind(cx).is_some_and(|kind| kind != StoreKind::Redis)
    }

    /// Returns the open database.
    fn store(&self, cx: &App) -> Option<Arc<DataStore>> {
        let connections = self.connections.read(cx);
        Some(connections.store(self.id.as_deref()?)?.store.clone())
    }

    /// Returns the databases that the user can select, with the selected one.
    fn places(&self, cx: &App) -> Vec<Place> {
        let connections = self.connections.read(cx);
        let entries = self
            .id
            .as_deref()
            .and_then(|id| connections.store(id)?.places(None)?.entries.as_ref());
        let Some(entries) = entries else {
            return Vec::new();
        };
        let mut places: Vec<Place> = entries
            .iter()
            .map(|entry| &entry.place)
            .filter(|place| matches!(place.kind.opens(), Opens::Places | Opens::Keys))
            .cloned()
            .collect();
        let selected = self.place(cx);
        places.extend(selected.filter(|selected| !places.contains(selected)));
        places
    }

    /// Returns the database for a command without a database.
    pub fn place(&self, cx: &App) -> Option<Place> {
        let connections = self.connections.read(cx);
        self.place
            .clone()
            .or_else(|| connections.store(self.id.as_deref()?)?.default_place())
    }

    /// Returns whether the server creates a database with the first document.
    pub fn is_missing(&self, place: &Place, cx: &App) -> bool {
        let connections = self.connections.read(cx);
        let open = self.id.as_deref().and_then(|id| connections.store(id));
        open.is_some_and(|open| open.is_missing(place))
    }

    /// Returns what the commands that wait for a decision can destroy.
    pub fn question(&self) -> Vec<String> {
        let Some(question) = &self.question else {
            return Vec::new();
        };
        let commands = question.commands.iter();
        let mut texts: Vec<String> = commands
            .filter_map(|command| command.danger.clone())
            .collect();
        texts.dedup();
        if let Some(place) = question.place.as_ref().filter(|_| !texts.is_empty()) {
            let kind = place.kind.name().to_lowercase();
            texts.push(format!("The selected {kind} is {}.", place.name()));
        }
        texts
    }

    fn is_running(&self) -> bool {
        matches!(self.activity, Activity::Running { .. })
    }

    /// Explains what the user loses if the tab closes now.
    pub fn unfinished_work(&self) -> Option<String> {
        self.is_running().then(|| {
            "A command is running. Yorozu stops it. The database keeps the changes that it \
             made before."
                .to_owned()
        })
    }

    /// Draws a line at the left of the command that runs next.
    fn mark_command(&mut self, cx: &mut Context<Self>) {
        let selection = self.editor.read(cx).selected_range();
        if self.marked.as_ref() == Some(&selection) {
            return;
        }
        self.marked = Some(selection.clone());
        let range = if selection.is_empty() {
            let text = self.editor.read(cx).value();
            self.store(cx).and_then(|store| {
                let commands = store.console().plan(&text, selection);
                commands.into_iter().next().map(|command| command.range)
            })
        } else {
            Some(selection)
        };
        let color = cx.theme().primary;
        let marks = range
            .map(|range| GutterDecoration::new(range).with_color(color))
            .into_iter()
            .collect();
        self.mark.set(marks, cx);
    }
}

impl Drop for ConsoleTab {
    fn drop(&mut self) {
        self.stop();
    }
}

/// Returns the kind of a connection without SQL.
fn kind_of(
    connections: &Entity<Connections>,
    id: Option<&ConnectionId>,
    cx: &App,
) -> Option<StoreKind> {
    match connections.read(cx).entry(id?)?.saved.kind() {
        DatabaseKind::Store(kind) => Some(kind),
        _ => None,
    }
}

/// Returns the name of the language for the colors of the editor.
fn language(kind: StoreKind) -> &'static str {
    match kind {
        StoreKind::MongoDb => highlight::JAVASCRIPT,
        StoreKind::Neo4j => highlight::CYPHER,
        StoreKind::Redis => highlight::REDIS,
        StoreKind::Search => highlight::SEARCH,
        StoreKind::DynamoDb => highlight::PARTIQL,
        StoreKind::Cassandra => highlight::CQL,
    }
}
