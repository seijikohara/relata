//! The tabs that compare two sides.

use gpui_kit::{AppContext as _, Context, Window};

use super::{Content, Shell};
use crate::{
    model::Entry,
    ui::compare::{CompareEvent, CompareTab, Start},
};

impl Shell {
    /// Opens a comparison. The selected tab is the left side.
    pub fn open_comparison(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let start = self.sides(cx);
        let connections = self.connections.clone();
        let tab = cx.new(|cx| CompareTab::new(connections, start, window, cx));
        cx.subscribe_in(&tab, window, |this, _, event, window, cx| {
            let CompareEvent::Connect(id) = event;
            this.connect(id, window, cx);
        })
        .detach();
        self.add_tab(Content::Compare(tab), window, cx);
    }

    /// Finds the sides that the user probably wants to compare.
    fn sides(&self, cx: &Context<Self>) -> [Start; 2] {
        let left = if let Some(tab) = self.table() {
            let tab = tab.read(cx);
            Start {
                connection: Some(tab.connection().clone()),
                table: Some(tab.table().clone()),
                ..Start::default()
            }
        } else if let Some(tab) = self.sql() {
            let draft = tab.read(cx).draft(cx);
            Start {
                connection: draft.connection,
                sql: draft.sql,
                ..Start::default()
            }
        } else {
            Start {
                connection: self.connection_for_editor(cx),
                ..Start::default()
            }
        };
        let connections = self.connections.read(cx);
        let is_other = |entry: &&Entry| {
            entry.open().is_some() && Some(&entry.saved.id) != left.connection.as_ref()
        };
        let other = connections.entries().iter().find(is_other);
        let right = Start {
            connection: other
                .map(|entry| entry.saved.id.clone())
                .or_else(|| left.connection.clone()),
            // Without another connection, the user selects another table.
            table: left.table.clone().filter(|_| other.is_some()),
            sql: left.sql.clone(),
        };
        [left, right]
    }
}
