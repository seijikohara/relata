//! The headers and the cells of the table.

use gpui_kit::{
    AnyElement, App, Context, Entity, InteractiveElement as _, IntoElement, MouseButton,
    ParentElement as _, SharedString, Styled as _, WeakEntity, Window, anchored,
    component::{
        ActiveTheme as _, Icon, Sizable as _, StyledExt as _, h_flex,
        input::Input,
        menu::{ContextMenuExt as _, PopupMenu},
        table::{Column as TableColumn, ColumnFixed, ColumnSort, TableDelegate, TableState},
    },
    deferred, div,
    prelude::FluentBuilder as _,
    px,
};
use yorozu_core::{Data, Direction};

use super::{
    grid::{CELL_PADDING, Delegate, Editing, Grid, GridEvent, Target},
    values,
};
use crate::{
    actions::{AcceptCell, CELL_CONTEXT, CancelCell, EditNextCell, EditPreviousCell},
    assets::IconName,
    theme::{BODY, CAPTION, pending_color},
    ui::{
        elements::readable,
        grid::{RowMark, header_label, menu_anchor, tabular_figures},
    },
};

/// The width that the user can give a column.
const MINIMUM_WIDTH: f32 = 40.;
const PROBLEM_WIDTH: f32 = 320.;

/// Returns a function that creates the menu for the pointed cell of a row.
pub(super) fn cell_menu(
    table: Entity<TableState<Delegate>>,
    row: usize,
) -> impl Fn(PopupMenu, &mut Window, &mut Context<PopupMenu>) -> PopupMenu {
    move |menu, window, cx| {
        table.update(cx, |table, cx| {
            table.delegate_mut().context_menu(row, menu, window, cx)
        })
    }
}

impl Delegate {
    pub fn new(grid: WeakEntity<Grid>, cx: &App) -> Self {
        Self {
            grid,
            headers: Vec::new(),
            rows: Vec::new(),
            has_more: false,
            menu: None,
            pointed: (0, 0),
            menu_anchor: cx.focus_handle(),
            editing: None,
        }
    }

    /// Reports an event outside the update of the table.
    fn emit(&self, event: GridEvent, cx: &mut App) {
        let grid = self.grid.clone();
        cx.defer(move |cx| {
            // The tab can be closed.
            let _ = grid.update(cx, |_, cx| cx.emit(event));
        });
    }

    fn render_field(&self, editing: &Editing, cx: &App) -> AnyElement {
        let theme = cx.theme();
        let report = |event: GridEvent| {
            let grid = self.grid.clone();
            move |cx: &mut App| {
                let _ = grid.update(cx, |_, cx| cx.emit(event.clone()));
            }
        };
        let accept = report(GridEvent::Accept(None));
        let next = report(GridEvent::Accept(Some(1)));
        let previous = report(GridEvent::Accept(Some(-1)));
        let cancel = report(GridEvent::Cancel);
        div()
            .size_full()
            .bg(theme.background)
            .key_context(CELL_CONTEXT)
            .on_action(move |_: &AcceptCell, _, cx| accept(cx))
            .on_action(move |_: &EditNextCell, _, cx| next(cx))
            .on_action(move |_: &EditPreviousCell, _, cx| previous(cx))
            .on_action(move |_: &CancelCell, _, cx| cancel(cx))
            // The table selects a range while the pointer moves with a pressed button.
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .child(
                Input::new(&editing.input)
                    .small()
                    .appearance(false)
                    .h_full()
                    .w_full()
                    .aria_label("Value"),
            )
            .children(editing.problem.clone().map(|problem| {
                deferred(
                    anchored().snap_to_window().child(
                        div()
                            .mt_1()
                            .max_w(px(PROBLEM_WIDTH))
                            .px_2()
                            .py_1()
                            .rounded(theme.radius)
                            .border_1()
                            .border_color(theme.red.opacity(0.5))
                            .bg(theme.popover)
                            .shadow_md()
                            .whitespace_normal()
                            .text_left()
                            .text_size(CAPTION)
                            .text_color(theme.red)
                            .child(readable(problem)),
                    ),
                )
            }))
            .into_any_element()
    }
}

/// Shows a value. A document without the field has an empty cell.
fn render_value(value: Option<&Data>, cx: &App) -> AnyElement {
    let muted = cx.theme().muted_foreground;
    let Some(value) = value else {
        return div().into_any_element();
    };
    let text = div().min_w_0().truncate().child(values::cell_text(value));
    match value {
        Data::Null => text.italic().text_color(muted).into_any_element(),
        Data::Text(content) if content.is_empty() => text.text_color(muted).into_any_element(),
        Data::Array(_) | Data::Object(_) => text.text_color(muted).into_any_element(),
        _ => text.into_any_element(),
    }
}

impl TableDelegate for Delegate {
    fn columns_count(&self, _: &App) -> usize {
        self.headers.len()
    }

    fn rows_count(&self, _: &App) -> usize {
        self.rows.len()
    }

    fn column(&self, index: usize, _: &App) -> TableColumn {
        let Some(header) = self.headers.get(index) else {
            return TableColumn::new("", "");
        };
        let sort = match header.sort {
            Some(Direction::Ascending) => ColumnSort::Ascending,
            Some(Direction::Descending) => ColumnSort::Descending,
            None => ColumnSort::Default,
        };
        // A property of a node can have the name of a special column.
        let label = header_label(header.column.title(), &header.type_name);
        TableColumn::new(index.to_string(), label)
            .width(header.width)
            .min_width(px(MINIMUM_WIDTH))
            .p_0()
            .when(header.is_number, TableColumn::text_right)
            .when(header.column.sort_name().is_some(), |this| this.sort(sort))
            .when(header.column.is_key() && index == 0, |this| {
                this.fixed(ColumnFixed::Left)
            })
    }

    fn perform_multi_sort(
        &mut self,
        columns: &[(SharedString, ColumnSort)],
        _: &mut Window,
        cx: &mut Context<TableState<Self>>,
    ) {
        let order = columns
            .iter()
            .filter_map(|(key, sort)| {
                let direction = match sort {
                    ColumnSort::Ascending => Direction::Ascending,
                    ColumnSort::Descending => Direction::Descending,
                    ColumnSort::Default => return None,
                };
                Some((key.parse().ok()?, direction))
            })
            .collect();
        self.emit(GridEvent::Sort(order), cx);
    }

    fn render_th(
        &mut self,
        index: usize,
        _: &mut Window,
        cx: &mut Context<TableState<Self>>,
    ) -> impl IntoElement {
        let theme = cx.theme();
        let Some(header) = self.headers.get(index) else {
            return div().into_any_element();
        };
        h_flex()
            .size_full()
            .min_w_0()
            .gap_1p5()
            .px(px(CELL_PADDING))
            .when(header.is_number, |this| this.justify_end())
            .when(header.column.is_key(), |this| {
                this.child(
                    Icon::new(IconName::KeyRound)
                        .xsmall()
                        .flex_none()
                        .text_color(theme.muted_foreground),
                )
            })
            .child(
                // The type disappears before the name in a narrow column.
                div()
                    .flex_none()
                    .max_w_full()
                    .truncate()
                    .text_size(BODY)
                    .font_medium()
                    .text_color(theme.foreground)
                    .child(header.column.title().to_owned()),
            )
            .child(
                div()
                    .min_w_0()
                    .flex_shrink_1()
                    .truncate()
                    .text_size(CAPTION)
                    .text_color(theme.muted_foreground)
                    .child(header.type_name.clone()),
            )
            .into_any_element()
    }

    fn render_td(
        &mut self,
        row: usize,
        column: usize,
        _: &mut Window,
        cx: &mut Context<TableState<Self>>,
    ) -> impl IntoElement {
        if let Some(editing) = &self.editing
            && (editing.row, editing.column) == (row, column)
        {
            return self.render_field(editing, cx);
        }
        let (Some(content), Some(header)) = (self.rows.get(row), self.headers.get(column)) else {
            return div().into_any_element();
        };
        let value = header.column.value(&content.value);
        let theme = cx.theme();
        let pending = pending_color(cx);
        let is_updated = content.mark == RowMark::Updated
            && content
                .before
                .as_ref()
                .is_some_and(|before| header.column.value(&before.value) != value);
        let is_changed = is_updated || content.mark == RowMark::Added;
        let is_number = value.as_deref().is_some_and(values::is_number);
        h_flex()
            .id("cell")
            .size_full()
            .min_w_0()
            .px(px(CELL_PADDING))
            .text_size(BODY)
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(move |table, _, _, cx| {
                    table.delegate_mut().pointed = (row, column);
                    // The commands of the menu change the selection.
                    let is_selected = table.selected_cells().is_some_and(|(mut rows, columns)| {
                        rows.any(|selected| selected == row) && columns.contains(&column)
                    });
                    if !is_selected {
                        table.set_selected_cell(row, column, cx);
                    }
                }),
            )
            .map(|this| {
                if is_number {
                    this.justify_end().font_features(tabular_figures())
                } else {
                    this.justify_start()
                }
            })
            .when(is_changed, |this| this.bg(pending.opacity(0.13)))
            .when(is_updated || (is_changed && column == 0), |this| {
                this.relative().child(
                    div()
                        .absolute()
                        .left_0()
                        .top_0()
                        .bottom_0()
                        .w(px(2.))
                        .bg(pending),
                )
            })
            .when(content.mark == RowMark::Deleted, |this| {
                this.line_through()
                    .text_color(theme.muted_foreground)
                    .bg(pending.opacity(0.06))
            })
            .child(render_value(value.as_deref(), cx))
            .when(self.pointed == (row, column), |this| {
                this.child(menu_anchor(&self.menu_anchor))
            })
            // The table does not open its own menu for a cell that the user can select.
            .context_menu(cell_menu(cx.entity(), row))
            .into_any_element()
    }

    fn cell_label(&self, row: usize, column: usize, _: &App) -> Option<SharedString> {
        let (row, header) = (self.rows.get(row)?, self.headers.get(column)?);
        Some(match header.column.value(&row.value) {
            Some(value) => values::cell_text(&value),
            None => "No field".into(),
        })
    }

    fn cell_text(&self, row: usize, column: usize, _: &App) -> String {
        let cell = self.rows.get(row).zip(self.headers.get(column));
        let value = cell.and_then(|(row, header)| header.column.value(&row.value));
        // A cell of a spreadsheet has one line.
        value.map_or_else(String::new, |value| match &*value {
            Data::Array(_) | Data::Object(_) => value.to_text(),
            value => values::copied_text(value),
        })
    }

    fn context_menu(
        &mut self,
        row: usize,
        menu: PopupMenu,
        window: &mut Window,
        cx: &mut Context<TableState<Self>>,
    ) -> PopupMenu {
        let column = if self.pointed.0 == row {
            self.pointed.1
        } else {
            0
        };
        let (Some(build), Some(content), Some(header)) = (
            self.menu.clone(),
            self.rows.get(row),
            self.headers.get(column),
        ) else {
            return menu;
        };
        let value = header.column.value(&content.value);
        let target = Target {
            column: header.column.clone(),
            value: value.map(std::borrow::Cow::into_owned),
            document: content.value.clone(),
            key: content.key.clone(),
            mark: content.mark,
        };
        build(menu, &target, window, cx)
    }

    fn render_empty(
        &mut self,
        _: &mut Window,
        _: &mut Context<TableState<Self>>,
    ) -> impl IntoElement {
        // The tab explains why there are no rows.
        div()
    }

    fn has_more(&self, _: &App) -> bool {
        self.has_more
    }

    fn load_more(&mut self, _: &mut Window, cx: &mut Context<TableState<Self>>) {
        if std::mem::take(&mut self.has_more) {
            self.emit(GridEvent::NeedMore, cx);
        }
    }
}
