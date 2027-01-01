//! A tab with an SQL editor and the results of its statements.

mod answers;
pub(in crate::ui) mod complete;
pub(in crate::ui) mod log;
mod render;
mod run;

use std::{ops::Range, rc::Rc, sync::Arc};

use gpui_kit::{
    App, AppContext as _, Context, Entity, EventEmitter, FocusHandle, Focusable, SharedString,
    Subscription, Window,
    component::{
        ActiveTheme as _,
        input::{
            EditorState, GutterDecoration, GutterDecorationCollection, InputEvent,
            highlight_contains,
        },
    },
    px,
};
use yorozu_core::{Control, Engine, Refusal, ScriptStatement, Session};
use yorozu_sql::{FormatOptions, KeywordCase, format, statement_at};

use self::{answers::Answer, complete::Names, log::LogLine};
use crate::{
    model::{ConnectionId, Connections, History, drafts::Draft},
    settings::Settings,
    ui::grid::Grid,
};

/// The widest list of suggestions. A condition of a join is long.
pub(in crate::ui) const SUGGESTION_WIDTH: f32 = 520.;
/// The characters after which the editor shows suggestions, together with
/// letters and digits.
const TRIGGERS: [&str; 5] = [".", "_", "\"", "`", "["];

/// What the window has to do for the editor.
#[derive(Clone, Debug)]
pub enum SqlEvent {
    /// The text or the connection changed.
    Changed,
    Connect(ConnectionId),
}

/// A decision that the user makes before the statements run.
#[derive(Clone, Debug)]
enum Question {
    /// Runs the statements although they are dangerous.
    Dangers(Vec<ScriptStatement>),
    Refused(Refusal),
}

/// The statements that run now.
#[derive(Clone, Debug, Default)]
enum Activity {
    #[default]
    Idle,
    Running {
        control: Control,
        /// The text for the page without results.
        label: &'static str,
    },
}

/// The part of the results that the tab shows.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Shown {
    #[default]
    Log,
    Answer(usize),
}

pub struct SqlTab {
    connections: Entity<Connections>,
    history: Entity<History>,
    id: Option<ConnectionId>,
    title: SharedString,
    editor: Entity<EditorState>,
    /// The line at the left of the statement that the Return key runs.
    mark: GutterDecorationCollection,
    /// The selection for which the line is correct.
    marked: Option<Range<usize>>,
    session: Option<Arc<Session>>,
    activity: Activity,
    question: Option<Question>,
    answers: Vec<Answer>,
    log: Vec<LogLine>,
    shown: Shown,
    _subscriptions: Vec<Subscription>,
}

impl EventEmitter<SqlEvent> for SqlTab {}

impl Focusable for SqlTab {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.editor.focus_handle(cx)
    }
}

impl SqlTab {
    pub fn new(
        connections: Entity<Connections>,
        history: Entity<History>,
        number: usize,
        draft: Draft,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let editor = cx.new(|cx| {
            EditorState::new(window, cx)
                .language("sql")
                .line_number(true)
                .auto_close(true)
                .placeholder("Write SQL, and press ⌘Return to run the statement at the cursor")
                .default_value(draft.sql)
        });
        let tab = cx.weak_entity();
        let names = Names {
            suggest: Box::new(move |script, offset, cx| {
                let tab = tab.upgrade()?;
                let tab = tab.read(cx);
                let open = tab.connections.read(cx).open(tab.id.as_deref()?)?;
                Some(open.catalog.suggest(script, offset))
            }),
            triggers: &TRIGGERS,
        };
        let mark = editor.update(cx, |editor, cx| {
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
                    this.question = None;
                    this.mark_statement(cx);
                    cx.emit(SqlEvent::Changed);
                    cx.notify();
                }
            }),
            // The editor has no event for a new position of the cursor.
            cx.observe(&editor, |this, _, cx| this.mark_statement(cx)),
            cx.observe(&connections, |this, _, cx| this.check_connection(cx)),
            cx.observe_global::<Settings>(|_, cx| cx.notify()),
            // The transaction ends with the tab, and the names can wait for its end.
            cx.on_release(|this, cx| {
                if let (Some(id), Some(session)) = (this.id.take(), this.session.take()) {
                    this.connections.update(cx, |connections, cx| {
                        connections.follow_session(&id, session, false, cx);
                    });
                }
            }),
        ];
        let mut tab = Self {
            connections,
            history,
            id: draft.connection,
            title: format!("SQL {number}").into(),
            editor,
            mark,
            marked: None,
            session: None,
            activity: Activity::Idle,
            question: None,
            answers: Vec::new(),
            log: Vec::new(),
            shown: Shown::Log,
            _subscriptions: subscriptions,
        };
        tab.mark_statement(cx);
        tab
    }

    /// Returns the connection that runs the statements.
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

    /// Returns the titles of the messages about the statements.
    pub fn messages(&self) -> impl Iterator<Item = &SharedString> {
        self.log.iter().map(|line| &line.title)
    }

    /// Returns the beginnings of the statements in the messages and in the results.
    pub fn excerpts(&self) -> Vec<String> {
        let messages = self.log.iter().map(|line| &line.detail);
        let results = self.answers.iter().map(|answer| &answer.statement);
        messages.chain(results).map(ToString::to_string).collect()
    }

    /// Returns the grids with the results.
    pub fn grids(&self) -> impl Iterator<Item = &Entity<Grid>> {
        self.answers.iter().map(|answer| &answer.grid)
    }

    /// Returns the content for the next start of the app.
    pub fn draft(&self, cx: &App) -> Draft {
        Draft {
            connection: self.id.clone(),
            place: None,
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

    /// Replaces the text and the connection.
    pub fn show(&mut self, draft: Draft, window: &mut Window, cx: &mut Context<Self>) {
        self.set_connection(draft.connection, cx);
        self.editor.update(cx, |editor, cx| {
            editor.replace_all(draft.sql, window, cx);
        });
        cx.emit(SqlEvent::Changed);
    }

    fn engine(&self, cx: &App) -> Option<Engine> {
        let connections = self.connections.read(cx);
        connections.entry(self.id.as_deref()?)?.saved.engine()
    }

    /// Returns whether the user can select another connection. Another
    /// connection would end the open transaction.
    fn can_change_connection(&self) -> bool {
        !self.is_running() && !self.is_in_transaction()
    }

    fn set_connection(&mut self, id: Option<ConnectionId>, cx: &mut Context<Self>) {
        if self.id == id || !self.can_change_connection() {
            return;
        }
        self.id = id;
        self.session = None;
        self.question = None;
        self.marked = None;
        self.mark_statement(cx);
        cx.emit(SqlEvent::Changed);
        cx.notify();
    }

    /// Forgets the session of a connection that ended.
    fn check_connection(&mut self, cx: &mut Context<Self>) {
        let is_open = self
            .id
            .as_ref()
            .is_some_and(|id| self.connections.read(cx).open(id).is_some());
        if !is_open {
            self.session = None;
        }
        cx.notify();
    }

    fn is_running(&self) -> bool {
        matches!(self.activity, Activity::Running { .. })
    }

    fn is_in_transaction(&self) -> bool {
        self.session
            .as_ref()
            .is_some_and(|session| session.is_in_transaction())
    }

    /// Explains what the user loses if the tab closes now.
    pub fn unfinished_work(&self) -> Option<&'static str> {
        if self.is_running() {
            Some("A statement is running. Yorozu stops it, and the server discards its changes.")
        } else if self.is_in_transaction() {
            Some("A transaction is open. The server discards its changes.")
        } else {
            None
        }
    }

    /// Draws a line at the left of the statement that runs next.
    fn mark_statement(&mut self, cx: &mut Context<Self>) {
        let selection = self.editor.read(cx).selected_range();
        if self.marked.as_ref() == Some(&selection) {
            return;
        }
        self.marked = Some(selection.clone());
        let range = if selection.is_empty() {
            let text = self.editor.read(cx).value();
            self.engine(cx)
                .and_then(|engine| statement_at(engine.dialect(), &text, selection.start))
                .map(|statement| statement.range)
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

    /// Writes the selected text or the complete text in the standard layout.
    fn format(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(engine) = self.engine(cx) else {
            return;
        };
        let keyword_case = if Settings::get(cx).uppercase_keywords {
            KeywordCase::Upper
        } else {
            KeywordCase::Preserve
        };
        let options = FormatOptions {
            keyword_case,
            ..FormatOptions::default()
        };
        self.editor.update(cx, |editor, cx| {
            let selection = editor.selected_range();
            let text = editor.value();
            if selection.is_empty() {
                let formatted = format(engine.dialect(), &text, &options);
                editor.replace_all(formatted, window, cx);
            } else if let Some(selected) = text.get(selection) {
                editor.replace(format(engine.dialect(), selected, &options), window, cx);
            }
        });
    }
}

impl Drop for SqlTab {
    fn drop(&mut self) {
        if let Activity::Running { control, .. } = &self.activity {
            control.cancel();
        }
    }
}
