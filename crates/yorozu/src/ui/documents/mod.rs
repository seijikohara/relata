//! A tab with the documents of a collection, or with the parts of a graph.

use std::sync::Arc;

use gpui_kit::{
    Context, Entity, FocusHandle, Focusable, InteractiveElement as _, IntoElement,
    ParentElement as _, Render, Styled as _, Window, component::v_flex,
};
use yorozu_core::{DataStore, Place};

use super::elements::Placeholder;
use crate::{
    assets::IconName,
    model::{ConnectionId, Connections},
};

pub struct DocumentsTab {
    #[allow(
        dead_code,
        reason = "The content of the tab follows in the next commits."
    )]
    connections: Entity<Connections>,
    id: ConnectionId,
    #[allow(
        dead_code,
        reason = "The content of the tab follows in the next commits."
    )]
    store: Arc<DataStore>,
    place: Place,
    focus: FocusHandle,
}

impl Focusable for DocumentsTab {
    fn focus_handle(&self, _: &gpui_kit::App) -> FocusHandle {
        self.focus.clone()
    }
}

impl DocumentsTab {
    pub fn new(
        connections: Entity<Connections>,
        id: ConnectionId,
        store: Arc<DataStore>,
        place: Place,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        Self {
            connections,
            id,
            store,
            place,
            focus: cx.focus_handle(),
        }
    }

    /// Returns the connection that the content comes from.
    pub fn connection(&self) -> &ConnectionId {
        &self.id
    }

    /// Returns the place that the tab shows.
    pub fn place(&self) -> &Place {
        &self.place
    }

    /// Explains what the user loses if the tab closes now.
    pub fn unfinished_work(&self) -> Option<String> {
        None
    }

    /// Reads the content again.
    pub fn refresh(&mut self, _: &mut Window, _: &mut Context<Self>) {}

    /// Writes the content to a file.
    pub fn export(&mut self, _: &mut Window, _: &mut Context<Self>) {}

    /// Moves the keyboard focus to the condition.
    pub fn find(&mut self, _: &mut Window, _: &mut Context<Self>) {}

    /// Shows the changes that the database does not have yet.
    pub fn review(&mut self, _: &mut Window, _: &mut Context<Self>) {}

    /// Discards the changes that the database does not have yet.
    pub fn discard_pending(&mut self, _: &mut Window, _: &mut Context<Self>) {}
}

impl Render for DocumentsTab {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        v_flex()
            .size_full()
            .track_focus(&self.focus)
            .child(Placeholder::new(IconName::Braces, self.place.name().to_owned()).render(cx))
    }
}
