//! The SQL editors of the window.

use std::time::Duration;

use gpui_kit::{App, AppContext as _, Context, SharedString, Window};
use relata_core::{Control, Object, Routine};

use super::{Content, Shell};
use crate::{
    model::{
        ConnectionId,
        drafts::{self, Draft},
    },
    ui::{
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
            .find(|entry| entry.open().is_some())
            .or_else(|| entries.first())?;
        Some(entry.saved.id.clone())
    }

    /// Opens an editor with a text. An empty editor in the selected tab takes
    /// the text.
    pub fn open_sql(
        &mut self,
        connection: Option<ConnectionId>,
        sql: impl Into<SharedString>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let draft = Draft {
            connection,
            sql: sql.into(),
        };
        match self.sql().cloned() {
            Some(tab) if tab.read(cx).is_empty(cx) && !draft.sql.is_empty() => {
                tab.update(cx, |tab, cx| tab.show(draft, window, cx));
            }
            _ => self.add_editor(draft, window, cx),
        }
    }

    fn add_editor(&mut self, draft: Draft, window: &mut Window, cx: &mut Context<Self>) {
        self.next_editor += 1;
        let (connections, history) = (self.connections.clone(), self.history.clone());
        let number = self.next_editor;
        let tab = cx.new(|cx| SqlTab::new(connections, history, number, draft, window, cx));
        cx.subscribe_in(&tab, window, |this, _, event, window, cx| match event {
            SqlEvent::Changed => this.save_editors_later(cx),
            SqlEvent::Connect(id) => this.connect(id, window, cx),
        })
        .detach();
        self.add_tab(Content::Sql(tab), window, cx);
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
                    let title = format!("Relata cannot read the function {name}");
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
                Content::Table(_) | Content::Compare(_) => None,
            })
            .filter(|draft| !draft.sql.trim().is_empty())
            .collect();
        drafts::save(&self.store, &drafts);
    }
}
