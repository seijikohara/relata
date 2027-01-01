//! The menu of a cell.

use std::rc::Rc;

use gpui_kit::{
    App, Context, Entity, Focusable as _, SharedString, WeakEntity, Window,
    component::menu::PopupMenuItem,
};
use yorozu_core::{Place, PlaceKind, StoreKind};

use super::{
    DocumentsEvent, DocumentsTab, commands,
    grid::{BuildMenu, Grid},
    json, values,
};
use crate::{
    actions::{DeleteRows, DuplicateRows, EditCell, SetNull},
    ui::{elements::copy, grid::RowMark},
};

/// Returns a command that changes the tab.
fn command(
    tab: &WeakEntity<DocumentsTab>,
    label: impl Into<SharedString>,
    run: impl Fn(&mut DocumentsTab, &mut Window, &mut Context<DocumentsTab>) + 'static,
) -> PopupMenuItem {
    let tab = tab.clone();
    PopupMenuItem::new(label).on_click(move |_, window, cx| {
        // The tab can be closed.
        let _ = tab.update(cx, |tab, cx| run(tab, window, cx));
    })
}

/// Creates the menu for the documents of a tab.
pub(super) fn build(
    tab: WeakEntity<DocumentsTab>,
    grid: &Entity<Grid>,
    cx: &Context<DocumentsTab>,
) -> BuildMenu {
    let focus = grid.focus_handle(cx);
    Rc::new(move |menu, target, _, cx: &mut App| {
        let Some(entity) = tab.upgrade() else {
            return menu;
        };
        let state = entity.read(cx);
        let (one, kind, place) = (state.words.one, state.store.kind(), state.place.kind);
        let is_deleted = target.mark == RowMark::Deleted;
        let can_delete = state.change_refusal(&target.key).is_none();
        let can_change = !is_deleted && can_delete;
        let can_add = state.refusals.insert.is_none();
        let null = if state.is_graph() {
            "Remove the property"
        } else {
            "Set to null"
        };
        let deletion = if is_deleted {
            format!("Keep the {one}s")
        } else {
            format!("Delete the {one}s")
        };
        let copied = |label: String, name: String, text: Rc<dyn Fn() -> String>| {
            PopupMenuItem::new(label).on_click(move |_, window, cx| copy(text(), &name, window, cx))
        };
        let (value, document) = (target.value.clone(), target.document.clone());
        let mut keys = state
            .content
            .columns
            .list()
            .iter()
            .filter(|column| column.is_key());
        let is_whole_key = keys.next() == Some(&target.column) && keys.next().is_none();
        let condition = commands::condition(
            kind,
            place,
            &target.column,
            is_whole_key,
            target.value.as_ref(),
        );
        let can_remove = can_change && state.accepts_null(&target.column);
        let graph = commands::graph(&target.document);
        let edited = target.key.clone();
        let menu = menu
            .action_context(focus.clone())
            .menu_with_enable("Edit the value", Box::new(EditCell), can_change)
            .item(
                command(&tab, format!("Edit the {one}"), move |tab, window, cx| {
                    if tab.settle(window, cx) {
                        tab.edit_document(&edited, window, cx);
                    }
                })
                .disabled(!can_change),
            )
            .menu_with_enable(null, Box::new(SetNull), can_remove)
            .separator()
            .item({
                let is_missing = condition.is_none();
                command(
                    &tab,
                    "Filter by this value".to_owned(),
                    move |tab, window, cx| {
                        if let Some(condition) = condition.clone() {
                            tab.filter_by(condition, window, cx);
                        }
                    },
                )
                .disabled(is_missing)
            });
        let menu = match graph {
            Some(text) => menu.item(command(
                &tab,
                "Show in graph".to_owned(),
                move |tab, _, cx| tab.show_in_graph(text.clone(), cx),
            )),
            None => menu,
        };
        let text = value.clone();
        let is_missing = value.is_none();
        let json_value = move || value.as_ref().map(|value| json::write(value, kind));
        let (display, strict) = (document.clone(), document);
        menu.separator()
            .item(
                copied(
                    "Copy the value".to_owned(),
                    "the value".to_owned(),
                    Rc::new(move || text.as_ref().map(values::copied_text).unwrap_or_default()),
                )
                .disabled(is_missing),
            )
            .item(
                copied(
                    "Copy the value as JSON".to_owned(),
                    "the value".to_owned(),
                    Rc::new(move || json_value().unwrap_or_default()),
                )
                .disabled(is_missing),
            )
            .item(copied(
                format!("Copy the {one}"),
                format!("the {one}"),
                Rc::new(move || display.to_pretty_text()),
            ))
            .item(copied(
                format!("Copy the {one} as JSON"),
                format!("the {one}"),
                Rc::new(move || json::write(&strict, kind)),
            ))
            .separator()
            .menu_with_enable(
                format!("Duplicate the {one}s"),
                Box::new(DuplicateRows),
                can_add,
            )
            .menu_with_enable(deletion, Box::new(DeleteRows), can_delete)
    })
}

impl DocumentsTab {
    /// Asks the window for a console that shows a part of the graph.
    fn show_in_graph(&self, text: String, cx: &mut Context<Self>) {
        debug_assert_eq!(self.store.kind(), StoreKind::Neo4j);
        let place = Place::new(PlaceKind::Database, [self.place.root()]);
        cx.emit(DocumentsEvent::RunText { place, text });
    }
}
