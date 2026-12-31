//! The SQL editors and the consoles of the window.

use std::time::Duration;

use gpui_kit::{App, AppContext as _, Context, SharedString, Window};
use yorozu_core::{Control, DatabaseKind, Object, Place, Routine};

use super::{Content, Shell};
use crate::{
    model::{
        ConnectionId,
        drafts::{self, Draft},
    },
    ui::{
        console::{ConsoleEvent, ConsoleTab},
        notices,
        sql::{SqlEvent, SqlTab},
    },
};

/// The time without a change after which the app saves the texts.
const SAVE_DELAY: Duration = Duration::from_millis(500);

impl Shell {
    /// Shows the texts of the previous start again.
    pub(super) fn restore_editors(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        for draft in drafts::load(&self.store) {
            self.add_editor(draft, window, cx);
        }
    }

    /// Returns the connection that a new editor probably needs.
    pub(super) fn connection_for_editor(&self, cx: &App) -> Option<ConnectionId> {
        if let Some(entry) = self.current_connection(cx) {
            return Some(entry.saved.id.clone());
        }
        let entries = self.connections.read(cx).entries();
        let entry = entries
            .iter()
            .find(|entry| entry.is_open())
            .or_else(|| entries.first())?;
        Some(entry.saved.id.clone())
    }

    /// Opens an empty SQL editor, or an empty console for a database without SQL. `place` is
    /// the database for the commands of the console.
    pub fn open_editor(
        &mut self,
        connection: Option<ConnectionId>,
        place: Option<Place>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let draft = Draft {
            connection,
            place,
            sql: SharedString::default(),
        };
        self.add_editor(draft, window, cx);
    }

    /// Opens an editor with a text. See [`Self::open_draft`].
    pub fn open_sql(
        &mut self,
        connection: Option<ConnectionId>,
        sql: impl Into<SharedString>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let draft = Draft {
            connection,
            place: None,
            sql: sql.into(),
        };
        self.open_draft(draft, window, cx);
    }

    /// Opens an editor with a text. An empty editor in the selected tab takes the text,
    /// unless it runs something: the user would lose the result.
    ///
    /// A text without a database uses the database that the user selected in the console
    /// of the selected tab.
    pub fn open_draft(&mut self, mut draft: Draft, window: &mut Window, cx: &mut Context<Self>) {
        let is_console = self.needs_console(&draft, cx);
        if let Some(tab) = self.console().map(|tab| tab.read(cx))
            && is_console
            && draft.place.is_none()
            && tab.connection() == draft.connection.as_ref()
        {
            draft.place = tab.draft(cx).place;
        }
        match (self.sql().cloned(), self.console().cloned()) {
            _ if draft.sql.is_empty() => self.add_editor(draft, window, cx),
            (Some(tab), _) if !is_console && tab.read(cx).is_free(cx) => {
                tab.update(cx, |tab, cx| tab.show(draft, window, cx));
            }
            (_, Some(tab)) if is_console && tab.read(cx).is_free(cx) => {
                tab.update(cx, |tab, cx| tab.show(draft, window, cx));
            }
            _ => self.add_editor(draft, window, cx),
        }
    }

    /// Returns whether a text belongs to a console, and not to an SQL editor.
    fn needs_console(&self, draft: &Draft, cx: &App) -> bool {
        let connections = self.connections.read(cx);
        let entry = draft
            .connection
            .as_ref()
            .and_then(|id| connections.entry(id));
        match entry {
            Some(entry) => matches!(entry.saved.kind(), DatabaseKind::Store(_)),
            // The user can have deleted the connection.
            None => draft.place.is_some(),
        }
    }

    fn add_editor(&mut self, draft: Draft, window: &mut Window, cx: &mut Context<Self>) {
        self.next_editor += 1;
        let (connections, history) = (self.connections.clone(), self.history.clone());
        let number = self.next_editor;
        let content = if self.needs_console(&draft, cx) {
            let tab = cx.new(|cx| ConsoleTab::new(connections, history, number, draft, window, cx));
            cx.subscribe_in(&tab, window, |this, _, event, window, cx| match event {
                ConsoleEvent::Changed => this.save_editors_later(cx),
                ConsoleEvent::Connect(id) => this.connect(id, window, cx),
            })
            .detach();
            Content::Console(tab)
        } else {
            let tab = cx.new(|cx| SqlTab::new(connections, history, number, draft, window, cx));
            cx.subscribe_in(&tab, window, |this, _, event, window, cx| match event {
                SqlEvent::Changed => this.save_editors_later(cx),
                SqlEvent::Connect(id) => this.connect(id, window, cx),
            })
            .detach();
            Content::Sql(tab)
        };
        self.add_tab(content, window, cx);
        self.save_editors_later(cx);
    }

    /// Opens an editor with the statement that creates a function.
    pub(in crate::ui) fn open_routine(
        &mut self,
        id: &ConnectionId,
        routine: &Routine,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(open) = self.connections.read(cx).open(id) else {
            return;
        };
        let (connection, id) = (open.connection.clone(), id.clone());
        let name = routine.name.clone();
        let routine = routine.clone();
        let reading = cx.background_spawn(async move {
            let object = Object::Routine(&routine);
            connection
                .main()
                .create_statement(&object, &Control::default())
        });
        cx.spawn_in(window, async move |this, cx| {
            let result = reading.await;
            let _ = this.update_in(cx, |this, window, cx| match result {
                Ok(definition) => this.open_sql(Some(id), definition, window, cx),
                Err(error) => {
                    let title = format!("Yorozu cannot read the function {name}");
                    notices::show_error(title, error.to_string(), window, cx);
                }
            });
        })
        .detach();
    }

    fn save_editors_later(&mut self, cx: &mut Context<Self>) {
        let timer = cx.background_executor().timer(SAVE_DELAY);
        self.saving = Some(cx.spawn(async move |this, cx| {
            timer.await;
            let _ = this.update(cx, |this, cx| this.save_editors(cx));
        }));
    }

    /// Saves the texts of all editors for the next start.
    pub(super) fn save_editors(&mut self, cx: &App) {
        self.saving = None;
        let drafts: Vec<Draft> = self
            .tabs
            .iter()
            .filter_map(|tab| match &tab.content {
                Content::Sql(tab) => Some(tab.read(cx).draft(cx)),
                Content::Console(tab) => Some(tab.read(cx).draft(cx)),
                _ => None,
            })
            .filter(|draft| !draft.sql.trim().is_empty())
            .collect();
        drafts::save(&self.store, &drafts);
    }
}
