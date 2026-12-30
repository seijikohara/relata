//! The menu of a cell.

use std::rc::Rc;

use gpui_kit::{App, Context, Entity, Focusable as _, WeakEntity, component::menu::PopupMenuItem};

use relata_core::Format;

use super::{TableTab, filters::equals};
use crate::{
    actions::{DeleteRows, DuplicateRows, EditCell, FollowReference, SetNull},
    ui::{
        elements::copy,
        exchange::{TEXT_FORMATS, copy_as},
        grid::{BuildMenu, Grid, Mark, RowMark},
    },
};

/// Creates the menu for the rows of a tab.
pub(super) fn build(
    tab: WeakEntity<TableTab>,
    grid: &Entity<Grid>,
    cx: &Context<TableTab>,
) -> BuildMenu {
    let focus = grid.focus_handle(cx);
    let grid = grid.downgrade();
    Rc::new(move |menu, target, _, cx: &mut App| {
        let is_editable = tab
            .read_with(cx, |tab, _| tab.changes().is_some())
            .unwrap_or_default();
        let is_deleted = target.row_mark == RowMark::Deleted;
        let can_change = is_editable && !is_deleted;
        let deletion = if is_deleted {
            "Keep the rows"
        } else {
            "Delete the rows"
        };
        let target_of_insert = tab
            .read_with(cx, |tab, _| tab.insert_target())
            .ok()
            .flatten()
            .map(|table| ("INSERT", Format::Insert(table)));
        let formats = TEXT_FORMATS.into_iter().chain(target_of_insert);
        let (tab, target) = (tab.clone(), target.clone());
        let (column, value) = (target.column_name.clone(), target.value.clone());
        let copied = target.value.to_string();
        let menu = menu
            .action_context(focus.clone())
            .menu_with_enable("Edit the value", Box::new(EditCell), can_change)
            .menu_with_enable("Set to NULL", Box::new(SetNull), can_change)
            .menu_with_enable(
                "Go to the referenced row",
                Box::new(FollowReference),
                target.mark == Some(Mark::Reference) && !target.value.is_null(),
            )
            .separator()
            .item(
                PopupMenuItem::new("Filter by this value").on_click(move |_, _, cx| {
                    let condition = equals(&column, &value);
                    let _ = tab.update(cx, |tab, cx| {
                        tab.filters
                            .update(cx, |filters, cx| filters.add_condition(condition, cx));
                    });
                }),
            )
            .item(
                PopupMenuItem::new("Copy the value").on_click(move |_, window, cx| {
                    copy(copied.clone(), "the value", window, cx);
                }),
            );
        copy_as(menu, &grid, formats)
            .separator()
            .menu_with_enable("Duplicate the rows", Box::new(DuplicateRows), is_editable)
            .menu_with_enable(deletion, Box::new(DeleteRows), is_editable)
    })
}
