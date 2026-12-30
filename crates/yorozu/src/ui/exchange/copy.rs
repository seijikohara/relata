//! Copies the selected cells in several formats.

use std::rc::Rc;

use gpui_kit::{
    App, WeakEntity,
    component::menu::{PopupMenu, PopupMenuItem},
};
use yorozu_core::{Column, Exporter, Format, Row};

use crate::ui::{
    elements::copy,
    grid::{BuildMenu, Grid},
};

/// The formats that need no table.
pub const TEXT_FORMATS: [(&str, Format); 3] = [
    ("CSV", Format::Csv),
    ("JSON", Format::Json),
    ("Markdown", Format::Markdown),
];

/// Adds commands that copy the selected cells in a format.
pub fn copy_as(
    menu: PopupMenu,
    grid: &WeakEntity<Grid>,
    formats: impl IntoIterator<Item = (&'static str, Format)>,
) -> PopupMenu {
    formats.into_iter().fold(menu, |menu, (name, format)| {
        let grid = grid.clone();
        menu.item(
            PopupMenuItem::new(format!("Copy as {name}")).on_click(move |_, window, cx| {
                if let Some(text) = selected_text(&grid, &format, cx) {
                    copy(text, "the selected cells", window, cx);
                }
            }),
        )
    })
}

/// Creates the menu for rows that the user cannot change.
pub fn read_only_menu(grid: WeakEntity<Grid>) -> BuildMenu {
    Rc::new(move |menu, target, _, _| {
        let copied = target.value.to_string();
        let menu = menu.item(PopupMenuItem::new("Copy the value").on_click(
            move |_, window, cx| {
                copy(copied.clone(), "the value", window, cx);
            },
        ));
        copy_as(menu, &grid, TEXT_FORMATS)
    })
}

/// Writes the selected cells in a format.
fn selected_text(grid: &WeakEntity<Grid>, format: &Format, cx: &App) -> Option<String> {
    let grid = grid.upgrade()?;
    let grid = grid.read(cx);
    let (rows, range) = grid.selection(cx)?;
    let columns: Vec<Column> = grid.columns(cx)[range.clone()]
        .iter()
        .map(|column| Column {
            name: column.name.to_string(),
            type_name: column.type_name.to_string(),
            kind: column.kind,
        })
        .collect();
    let all = grid.rows(cx);
    let rows: Vec<Row> = rows
        .into_iter()
        .map(|row| all[row].values[range.clone()].to_vec())
        .collect();
    // The memory accepts every text.
    let mut exporter = Exporter::new(format, &columns, Vec::new()).ok()?;
    exporter.write(&rows).ok()?;
    String::from_utf8(exporter.finish().ok()?).ok()
}
