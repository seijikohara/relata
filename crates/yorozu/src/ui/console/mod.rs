//! A tab with the commands for a database without SQL, and their results.

use gpui_kit::{
    App, AppContext as _, Context, Entity, EventEmitter, FocusHandle, Focusable, IntoElement,
    ParentElement as _, Render, SharedString, Styled as _, Subscription, Window,
    component::{
        input::{Editor, EditorState, InputEvent},
        v_flex,
    },
    div,
};
use yorozu_core::Place;

use super::Shell;
use crate::model::{ConnectionId, Connections, History, drafts::Draft};

/// What the window has to do for the console.
#[derive(Clone, Debug)]
pub enum ConsoleEvent {
    /// The text, the connection, or the database changed.
    Changed,
    Connect(ConnectionId),
}

pub struct ConsoleTab {
    #[allow(
        dead_code,
        reason = "The content of the tab follows in the next commits."
    )]
    connections: Entity<Connections>,
    #[allow(
        dead_code,
        reason = "The content of the tab follows in the next commits."
    )]
    history: Entity<History>,
    id: Option<ConnectionId>,
    /// The database for a command without a database.
    place: Option<Place>,
    title: SharedString,
    editor: Entity<EditorState>,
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
        let editor = cx.new(|cx| {
            EditorState::new(window, cx)
                .line_number(true)
                .auto_close(true)
                .default_value(draft.sql)
        });
        let subscriptions = vec![cx.subscribe(&editor, |_, _, event, cx| {
            if matches!(event, InputEvent::Change) {
                cx.emit(ConsoleEvent::Changed);
            }
        })];
        Self {
            connections,
            history,
            id: draft.connection,
            place: draft.place,
            title: format!("Console {number}").into(),
            editor,
            _subscriptions: subscriptions,
        }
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

    /// Replaces the text, the connection, and the database.
    pub fn show(&mut self, draft: Draft, window: &mut Window, cx: &mut Context<Self>) {
        self.id = draft.connection;
        self.place = draft.place;
        self.editor.update(cx, |editor, cx| {
            editor.replace_all(draft.sql, window, cx);
        });
        cx.emit(ConsoleEvent::Changed);
    }

    /// Runs all commands of the editor.
    pub fn run_all(&mut self, _: &mut Window, _: &mut Context<Self>) {}

    /// Explains what the user loses if the tab closes now.
    pub fn unfinished_work(&self) -> Option<String> {
        None
    }

    /// Writes the selected result to a file.
    pub fn export(&mut self, _: &mut Window, _: &mut Context<Self>) {}
}

impl Render for ConsoleTab {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        v_flex()
            .size_full()
            .child(div().flex_1().min_h_0().child(Editor::new(&self.editor)))
    }
}
