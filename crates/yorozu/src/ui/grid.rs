//! The rows of a table or of a result, with cells that the user can select and
//! change.

use std::{cell::Cell, ops::Range, rc::Rc};

use gpui_kit::{
    AnyElement, App, AppContext as _, Context, Entity, EventEmitter, FocusHandle, Focusable,
    FontFeatures, InteractiveElement as _, IntoElement, MouseButton, ParentElement as _, Pixels,
    Render, SharedString, Styled as _, Subscription, WeakEntity, Window, anchored, canvas,
    component::{
        ActiveTheme as _, FocusableExt as _, Icon, Sizable as _, Size, StyledExt as _, h_flex,
        input::{Input, InputState},
        menu::{ContextMenuExt as _, PopupMenu, ShowContextMenu},
        table::{
            Column, ColumnFixed, ColumnSort, DataTable, TableDelegate, TableEvent, TableState,
        },
    },
    deferred, div,
    prelude::FluentBuilder as _,
    px,
};
use unicode_width::UnicodeWidthChar as _;
use yorozu_core::{Direction, Kind, Value};

use crate::{
    actions::{
        AcceptCell, CELL_CONTEXT, CancelCell, EditNextCell, EditPreviousCell, FollowReference,
    },
    assets::IconName,
    theme::{BODY, CAPTION, pending_color},
    ui::elements::readable,
};

const ROW_HEIGHT: f32 = 28.;
/// The height of a row that shows two values in a cell.
const DOUBLE_ROW_HEIGHT: f32 = 46.;
const HEADER_HEIGHT: f32 = 32.;
/// The average width of a character in the size of the body.
const CHARACTER_WIDTH: f32 = 7.2;
/// The average width of a capital letter or a digit in the size of the body.
const LARGE_CHARACTER_WIDTH: f32 = 8.2;
/// The width of a Japanese, Chinese, or Korean character in the size of the body.
const WIDE_CHARACTER_WIDTH: f32 = 13.;
const CELL_PADDING: f32 = 10.;
/// The space for the padding and the sort control of a header.
const HEADER_EXTRA: f32 = 46.;
/// The space for the mark of a key in a header.
pub const MARK_WIDTH: f32 = 18.;
/// The size of the type in a header, as a part of the size of the name.
const TYPE_SCALE: f32 = 0.85;
/// The text size for which the widths are correct.
const DEFAULT_TEXT_SIZE: f32 = 16.;
const COLUMN_WIDTHS: (f32, f32) = (80., 320.);
/// The number of rows that decide the width of a column.
const MEASURED_ROWS: usize = 100;
/// The part of a long text that a cell shows. The text system shapes the whole
/// text otherwise.
const VISIBLE_CHARACTERS: usize = 200;
/// The text of a cell for which the database creates the value.
const AUTOMATIC: &str = "default";

/// Adds the commands for a cell to a menu. The function must not read the grid,
/// because the grid is busy at that time.
pub type BuildMenu = Rc<dyn Fn(PopupMenu, &MenuTarget, &mut Window, &mut App) -> PopupMenu>;

/// The cell that a menu belongs to.
#[derive(Clone, Debug)]
pub struct MenuTarget {
    pub row: usize,
    pub column: usize,
    pub value: Value,
    pub column_name: SharedString,
    pub mark: Option<Mark>,
    pub row_mark: RowMark,
}

/// The meaning of a column.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mark {
    Key,
    Reference,
}

/// A column of the grid.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GridColumn {
    pub name: SharedString,
    pub type_name: SharedString,
    pub kind: Kind,
    pub mark: Option<Mark>,
    pub sort: Option<Direction>,
}

/// How a row differs from the database.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum RowMark {
    #[default]
    None,
    Added,
    Updated,
    Deleted,
}

/// A row of the grid.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct GridRow {
    pub values: Vec<Value>,
    pub mark: RowMark,
    /// The columns with new values.
    pub changed: Vec<usize>,
    /// The columns whose values the database chooses.
    pub automatic: Vec<usize>,
    /// The values below the first ones, for a comparison.
    pub second: Vec<(usize, Value)>,
}

/// Something that the user did in the grid.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum GridEvent {
    /// The new order. The first column is the most important one.
    Sort(Vec<(usize, Direction)>),
    /// The user reached the last rows.
    NeedMore,
    Select,
    Follow(usize, usize),
    Edit(usize, usize),
    /// The user finished the field. The number is the distance to the column to
    /// edit next.
    Accept(Option<isize>),
    /// The user closed the field without a change.
    Cancel,
}

/// The grid.
pub struct Grid {
    table: Entity<TableState<Delegate>>,
    label: SharedString,
    row_height: f32,
    _subscriptions: [Subscription; 1],
}

struct Editing {
    row: usize,
    column: usize,
    input: Entity<InputState>,
    problem: Option<SharedString>,
}

struct Delegate {
    grid: WeakEntity<Grid>,
    columns: Vec<GridColumn>,
    rows: Vec<GridRow>,
    widths: Vec<Pixels>,
    has_more: bool,
    is_sortable: bool,
    menu: Option<BuildMenu>,
    /// The cell of the last right click, or the selected cell.
    pointed: (usize, usize),
    /// Identifies the anchor of the menu in the pointed cell.
    menu_anchor: FocusHandle,
    editing: Option<Editing>,
}

impl EventEmitter<GridEvent> for Grid {}

impl Focusable for Grid {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.table.focus_handle(cx)
    }
}

impl GridRow {
    /// Creates a row without changes.
    pub fn new(values: Vec<Value>) -> Self {
        Self {
            values,
            ..Self::default()
        }
    }
}

impl GridColumn {
    /// Creates the column of a result.
    pub fn of_result(column: &yorozu_core::Column) -> Self {
        Self {
            name: column.name.clone().into(),
            type_name: column.type_name.to_lowercase().into(),
            kind: column.kind,
            mark: None,
            sort: None,
        }
    }
}

/// Returns whether the values of a kind are numbers. They end at the right edge.
fn is_numeric(kind: Kind) -> bool {
    matches!(
        kind,
        Kind::Integer | Kind::Decimal | Kind::Float | Kind::Double
    )
}

/// Returns digits with the same width.
pub fn tabular_figures() -> FontFeatures {
    FontFeatures(std::sync::Arc::new(vec![("tnum".to_owned(), 1)]))
}

/// Returns about the width of a text in the size of the body.
pub fn text_width(text: &str) -> f32 {
    text.chars()
        .map(|character| match character {
            '0'..='9' | 'A'..='Z' => LARGE_CHARACTER_WIDTH,
            _ if character.width() == Some(2) => WIDE_CHARACTER_WIDTH,
            _ => CHARACTER_WIDTH,
        })
        .sum()
}

/// Returns the text of a value in one line.
pub fn cell_text(value: &Value) -> SharedString {
    if let Value::Bytes(bytes) = value {
        return crate::format::count(bytes.len(), "byte").into();
    }
    let text = value.to_string();
    let is_short = text.len() <= VISIBLE_CHARACTERS && !text.contains(['\n', '\r', '\t']);
    if is_short {
        return text.into();
    }
    text.chars()
        .take(VISIBLE_CHARACTERS)
        .map(|character| match character {
            '\n' | '\r' | '\t' => ' ',
            other => other,
        })
        .collect::<String>()
        .into()
}

impl Grid {
    pub fn new(
        label: impl Into<SharedString>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let delegate = Delegate::new(cx.weak_entity(), cx);
        let table = cx.new(|cx| {
            TableState::new(delegate, window, cx)
                .multiple(true)
                .cell_selectable(true)
                .col_selectable(false)
                .col_movable(false)
                .multi_sort(true)
        });
        let events = cx.subscribe(&table, |this, _, event, cx| match event {
            TableEvent::SelectCell(row, column) => {
                let cell = (*row, *column);
                this.table
                    .update(cx, |table, _| table.delegate_mut().pointed = cell);
                cx.emit(GridEvent::Select);
            }
            TableEvent::SelectRow(_) | TableEvent::ClearSelection => cx.emit(GridEvent::Select),
            TableEvent::DoubleClickedCell(row, column) => {
                cx.emit(GridEvent::Edit(*row, *column));
            }
            TableEvent::ColumnWidthsChanged(widths) => {
                let widths = widths.clone();
                this.table
                    .update(cx, |table, _| table.delegate_mut().widths = widths);
            }
            _ => {}
        });
        Self {
            table,
            label: label.into(),
            row_height: ROW_HEIGHT,
            _subscriptions: [events],
        }
    }

    /// Lets the user sort the rows with the headers.
    pub fn sortable(self, cx: &mut Context<Self>) -> Self {
        self.table
            .update(cx, |table, _| table.delegate_mut().is_sortable = true);
        self
    }

    /// Shows two values in a cell.
    pub fn with_two_values(mut self) -> Self {
        self.row_height = DOUBLE_ROW_HEIGHT;
        self
    }

    /// Selects the commands for the menu of a cell.
    pub fn set_menu(&mut self, menu: BuildMenu, cx: &mut Context<Self>) {
        self.table
            .update(cx, |table, _| table.delegate_mut().menu = Some(menu));
    }

    /// Replaces the columns and the rows. The columns keep their widths if they
    /// are the same.
    pub fn set_content(
        &mut self,
        columns: Vec<GridColumn>,
        rows: Vec<GridRow>,
        has_more: bool,
        cx: &mut Context<Self>,
    ) {
        self.table.update(cx, |table, cx| {
            let delegate = table.delegate_mut();
            // A larger text needs wider columns.
            let scale = cx.theme().font_size / px(DEFAULT_TEXT_SIZE);
            let is_same = delegate.columns.len() == columns.len()
                && delegate
                    .columns
                    .iter()
                    .zip(&columns)
                    .all(|(old, new)| old.name == new.name);
            if !is_same || delegate.rows.is_empty() {
                delegate.widths = widths(&columns, &rows, scale);
            }
            delegate.columns = columns;
            delegate.rows = rows;
            delegate.has_more = has_more;
            table.refresh(cx);
            if !is_same {
                table.clear_selection(cx);
            }
        });
        cx.notify();
    }

    /// Replaces the rows after the user changed one of them.
    pub fn set_rows(&mut self, rows: Vec<GridRow>, has_more: bool, cx: &mut Context<Self>) {
        self.table.update(cx, |table, cx| {
            let has_other_count = table.delegate().rows.len() != rows.len();
            table.delegate_mut().rows = rows;
            table.delegate_mut().has_more = has_more;
            if has_other_count {
                table.refresh(cx);
            }
            cx.notify();
        });
    }

    /// Adds rows at the end.
    pub fn add_rows(&mut self, rows: impl IntoIterator<Item = GridRow>, cx: &mut Context<Self>) {
        self.table.update(cx, |table, cx| {
            table.delegate_mut().rows.extend(rows);
            table.refresh(cx);
        });
    }

    /// Returns the rows.
    pub fn rows<'a>(&self, cx: &'a App) -> &'a [GridRow] {
        &self.table.read(cx).delegate().rows
    }

    /// Returns the columns.
    pub fn columns<'a>(&self, cx: &'a App) -> &'a [GridColumn] {
        &self.table.read(cx).delegate().columns
    }

    /// Returns the cell with the keyboard focus.
    pub fn selected_cell(&self, cx: &App) -> Option<(usize, usize)> {
        let table = self.table.read(cx);
        table
            .selected_cell()
            .or_else(|| table.selected_row().map(|row| (row, 0)))
            .filter(|(row, _)| *row < table.delegate().rows.len())
    }

    /// Returns the rows and the columns of the selection.
    pub fn selection(&self, cx: &App) -> Option<(Vec<usize>, Range<usize>)> {
        let table = self.table.read(cx);
        let count = table.delegate().rows.len();
        if let Some((rows, columns)) = table.selected_cells() {
            return Some((rows.filter(|row| *row < count).collect(), columns));
        }
        let rows: Vec<usize> = table
            .selected_rows(cx)
            .into_iter()
            .filter(|row| *row < count)
            .collect();
        (!rows.is_empty()).then(|| (rows, 0..table.delegate().columns.len()))
    }

    /// Selects a cell, and scrolls to it.
    pub fn select(&mut self, row: usize, column: usize, cx: &mut Context<Self>) {
        self.table.update(cx, |table, cx| {
            table.set_selected_cell(row, column, cx);
            table.scroll_to_row(row, cx);
            table.scroll_to_col(column, cx);
        });
    }

    /// Removes the selection.
    pub fn clear_selection(&mut self, cx: &mut Context<Self>) {
        self.table.update(cx, |table, cx| table.clear_selection(cx));
    }

    /// Shows the order of the rows in the headers again, after the owner of the
    /// grid did not accept another order.
    pub fn restore_order(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let grid = cx.weak_entity();
        self.table.update(cx, |table, cx| {
            // The table reads the order of its columns only in this builder.
            let empty = TableState::new(Delegate::new(grid, cx), window, cx);
            *table = std::mem::replace(table, empty).multi_sort(true);
            cx.notify();
        });
    }

    /// Shows a field in a cell. Returns the first text of the field, which can
    /// differ from `text`.
    pub fn edit(
        &mut self,
        row: usize,
        column: usize,
        text: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> SharedString {
        self.select(row, column, cx);
        let input = cx.new(|cx| InputState::new(window, cx).default_value(text));
        let text = input.update(cx, |input, cx| {
            input.focus(window, cx);
            input.select_all(window, cx);
            input.value()
        });
        self.table.update(cx, |table, cx| {
            table.delegate_mut().editing = Some(Editing {
                row,
                column,
                input,
                problem: None,
            });
            cx.notify();
        });
        text
    }

    /// Returns the text of the field.
    pub fn field_text(&self, cx: &App) -> Option<SharedString> {
        let editing = self.table.read(cx).delegate().editing.as_ref()?;
        Some(editing.input.read(cx).value())
    }

    /// Moves the field to another row.
    pub fn move_field(&mut self, row: usize, cx: &mut Context<Self>) {
        self.table.update(cx, |table, cx| {
            if let Some(editing) = &mut table.delegate_mut().editing {
                editing.row = row;
            }
            cx.notify();
        });
    }

    /// Explains why the text of the field is not valid, and returns the focus to
    /// the field.
    pub fn reject(
        &mut self,
        problem: impl Into<SharedString>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.table.update(cx, |table, cx| {
            if let Some(editing) = &mut table.delegate_mut().editing {
                editing.problem = Some(problem.into());
                editing
                    .input
                    .update(cx, |input, cx| input.focus(window, cx));
            }
            cx.notify();
        });
    }

    /// Removes the field. If the field had the focus, the grid gets it.
    pub fn stop_editing(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let editing = self.table.update(cx, |table, cx| {
            cx.notify();
            table.delegate_mut().editing.take()
        });
        let had_focus =
            editing.is_some_and(|editing| editing.input.focus_handle(cx).is_focused(window));
        if had_focus {
            self.focus_handle(cx).focus(window, cx);
        }
    }
}

/// Returns the name of a header for VoiceOver, which does not read the parts of the header.
pub fn header_label(name: &str, type_name: &str) -> SharedString {
    if type_name.is_empty() {
        name.to_owned().into()
    } else {
        format!("{name}, {type_name}").into()
    }
}

/// Returns the width that shows the header and most of the values.
fn widths(columns: &[GridColumn], rows: &[GridRow], scale: f32) -> Vec<Pixels> {
    columns
        .iter()
        .enumerate()
        .map(|(index, column)| {
            let mark = if column.mark.is_some() {
                MARK_WIDTH
            } else {
                0.
            };
            let header = text_width(&column.name)
                + text_width(&column.type_name) * TYPE_SCALE
                + mark
                + HEADER_EXTRA;
            let content = rows
                .iter()
                .take(MEASURED_ROWS)
                .filter_map(|row| row.values.get(index))
                .map(|value| text_width(&cell_text(value)))
                .fold(0., f32::max);
            let content = content + 2. * CELL_PADDING;
            px(header.max(content).clamp(COLUMN_WIDTHS.0, COLUMN_WIDTHS.1) * scale)
        })
        .collect()
}

/// Returns a function that creates the menu for the pointed cell of a row.
fn cell_menu(
    table: Entity<TableState<Delegate>>,
    row: usize,
) -> impl Fn(PopupMenu, &mut Window, &mut Context<PopupMenu>) -> PopupMenu {
    move |menu, window, cx| {
        table.update(cx, |table, cx| {
            table.delegate_mut().context_menu(row, menu, window, cx)
        })
    }
}

/// Returns an element that identifies its cell for [`open_at_anchor`]. The element never gets
/// the focus.
pub fn menu_anchor(anchor: &FocusHandle) -> impl IntoElement {
    let anchor = anchor.clone();
    let mark = move |_, window: &mut Window, cx: &mut App| window.set_focus_handle(&anchor, cx);
    canvas(mark, |_, (), _, _| {}).absolute().size_0()
}

/// Returns the action that opens the menu of the cell with the anchor. The menu then starts
/// at the cell. Without a visible anchor, the grid handles the action.
pub fn open_at_anchor(anchor: FocusHandle) -> impl Fn(&ShowContextMenu, &mut Window, &mut App) {
    // The action returns to the grid if the cell cannot show a menu.
    let is_active = Cell::new(false);
    move |action, window, cx| {
        if anchor.is_rendered(window) && !is_active.replace(true) {
            anchor.dispatch_action(action, window, cx);
            is_active.set(false);
        } else {
            cx.propagate();
        }
    }
}

impl Delegate {
    fn new(grid: WeakEntity<Grid>, cx: &App) -> Self {
        Self {
            grid,
            columns: Vec::new(),
            rows: Vec::new(),
            widths: Vec::new(),
            has_more: false,
            is_sortable: false,
            menu: None,
            pointed: (0, 0),
            menu_anchor: cx.focus_handle(),
            editing: None,
        }
    }

    fn value(&self, row: usize, column: usize) -> Option<&Value> {
        self.rows.get(row)?.values.get(column)
    }

    /// Returns the value below the first one in a comparison.
    fn second(&self, row: usize, column: usize) -> Option<&Value> {
        let mut values = self.rows.get(row)?.second.iter();
        values
            .find(|(position, _)| *position == column)
            .map(|(_, value)| value)
    }

    /// Reports an event outside the update of the table.
    fn emit(&self, event: GridEvent, cx: &mut App) {
        let grid = self.grid.clone();
        cx.defer(move |cx| {
            // The tab can be closed.
            let _ = grid.update(cx, |_, cx| cx.emit(event));
        });
    }

    fn render_value(&self, value: &Value, is_automatic: bool, cx: &App) -> AnyElement {
        let muted = cx.theme().muted_foreground;
        let text = |text: SharedString| div().min_w_0().truncate().child(text);
        if is_automatic {
            return text(AUTOMATIC.into())
                .italic()
                .text_color(muted)
                .into_any_element();
        }
        match value {
            Value::Null => text("NULL".into())
                .italic()
                .text_color(muted)
                .into_any_element(),
            Value::Bytes(_) => text(cell_text(value)).text_color(muted).into_any_element(),
            _ => text(cell_text(value)).into_any_element(),
        }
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
            // The table selects a range while the pointer moves with a pressed
            // button.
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
                            .max_w(px(320.))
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

impl TableDelegate for Delegate {
    fn columns_count(&self, _: &App) -> usize {
        self.columns.len()
    }

    fn rows_count(&self, _: &App) -> usize {
        self.rows.len()
    }

    fn column(&self, index: usize, _: &App) -> Column {
        let Some(column) = self.columns.get(index) else {
            return Column::new("", "");
        };
        let sort = match column.sort {
            Some(Direction::Ascending) => ColumnSort::Ascending,
            Some(Direction::Descending) => ColumnSort::Descending,
            None => ColumnSort::Default,
        };
        // Two columns of a result can have the same name.
        Column::new(
            index.to_string(),
            header_label(&column.name, &column.type_name),
        )
        .width(self.widths.get(index).copied().unwrap_or(px(120.)))
        .min_width(px(40.))
        .p_0()
        .when(is_numeric(column.kind), Column::text_right)
        .when(self.is_sortable, |this| this.sort(sort))
        .when(column.mark == Some(Mark::Key) && index == 0, |this| {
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
        let Some(column) = self.columns.get(index) else {
            return div().into_any_element();
        };
        let icon = column.mark.map(|mark| match mark {
            Mark::Key => IconName::KeyRound,
            Mark::Reference => IconName::Link,
        });
        h_flex()
            .size_full()
            .min_w_0()
            .gap_1p5()
            .px(px(CELL_PADDING))
            .when(is_numeric(column.kind), |this| this.justify_end())
            .children(icon.map(|icon| {
                Icon::new(icon)
                    .xsmall()
                    .flex_none()
                    .text_color(theme.muted_foreground)
            }))
            .child(
                // The type disappears before the name in a narrow column.
                div()
                    .flex_none()
                    .max_w_full()
                    .truncate()
                    .text_size(BODY)
                    .font_medium()
                    .text_color(theme.foreground)
                    .child(column.name.clone()),
            )
            .child(
                div()
                    .min_w_0()
                    .flex_shrink_1()
                    .truncate()
                    .text_size(CAPTION)
                    .text_color(theme.muted_foreground)
                    .child(column.type_name.clone()),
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
        let (Some(content), Some(description)) = (self.rows.get(row), self.columns.get(column))
        else {
            return div().into_any_element();
        };
        let Some(value) = content.values.get(column) else {
            return div().into_any_element();
        };
        let theme = cx.theme();
        let pending = pending_color(cx);
        let is_changed = content.mark == RowMark::Added || content.changed.contains(&column);
        let is_reference = description.mark == Some(Mark::Reference) && !value.is_null();
        let is_right = is_numeric(description.kind);
        let second = self
            .second(row, column)
            .map(|value| self.render_value(value, false, cx));
        let first = self.render_value(value, content.automatic.contains(&column), cx);
        let grid = self.grid.clone();
        h_flex()
            .id("cell")
            .group("cell")
            .size_full()
            .min_w_0()
            .gap_1()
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
            .when(is_right, |this| {
                this.justify_end().font_features(tabular_figures())
            })
            .when(is_changed, |this| this.bg(pending.opacity(0.13)))
            .when(
                is_changed && (content.mark == RowMark::Updated || column == 0),
                |this| {
                    this.relative().child(
                        div()
                            .absolute()
                            .left_0()
                            .top_0()
                            .bottom_0()
                            .w(px(2.))
                            .bg(pending),
                    )
                },
            )
            .when(content.mark == RowMark::Deleted, |this| {
                this.line_through()
                    .text_color(theme.muted_foreground)
                    .bg(pending.opacity(0.06))
            })
            .child(match second {
                Some(second) => div()
                    .min_w_0()
                    .child(div().text_color(theme.red).child(first))
                    .child(div().text_color(theme.green).child(second))
                    .into_any_element(),
                None => first,
            })
            .when(is_reference, |this| {
                this.child(
                    div()
                        .id("follow")
                        .flex_none()
                        .invisible()
                        .group_hover("cell", |style| style.visible())
                        .cursor_pointer()
                        .rounded(theme.radius)
                        .hover(|style| style.bg(theme.secondary))
                        .child(
                            Icon::new(IconName::ArrowRight)
                                .xsmall()
                                .text_color(theme.link),
                        )
                        .on_mouse_down(MouseButton::Left, {
                            let grid = grid.clone();
                            move |_, _, cx| {
                                cx.stop_propagation();
                                follow(&grid, row, column, cx);
                            }
                        }),
                )
                .on_mouse_down(MouseButton::Left, move |event, _, cx| {
                    if event.modifiers.platform {
                        cx.stop_propagation();
                        follow(&grid, row, column, cx);
                    }
                })
            })
            .when(self.pointed == (row, column), |this| {
                this.child(menu_anchor(&self.menu_anchor))
            })
            // The table does not open its own menu for a cell that the user can select.
            .context_menu(cell_menu(cx.entity(), row))
            .into_any_element()
    }

    fn cell_label(&self, row: usize, column: usize, _: &App) -> Option<SharedString> {
        let value = self.value(row, column).map(cell_text)?;
        if self.rows[row].automatic.contains(&column) {
            return Some(AUTOMATIC.into());
        }
        Some(match self.second(row, column) {
            Some(second) => format!("{value}, {}", cell_text(second)).into(),
            None => value,
        })
    }

    fn cell_text(&self, row: usize, column: usize, _: &App) -> String {
        let text = |value: Option<&Value>| match value {
            None | Some(Value::Null) => String::new(),
            Some(value) => value.to_string(),
        };
        let first = text(self.value(row, column));
        match self.second(row, column) {
            Some(second) => format!("{first} → {}", text(Some(second))),
            None => first,
        }
    }

    fn context_menu(
        &mut self,
        row: usize,
        menu: PopupMenu,
        window: &mut Window,
        cx: &mut Context<TableState<Self>>,
    ) -> PopupMenu {
        let Some(build) = self.menu.clone() else {
            return menu;
        };
        let column = if self.pointed.0 == row {
            self.pointed.1
        } else {
            0
        };
        let (Some(value), Some(description)) = (self.value(row, column), self.columns.get(column))
        else {
            return menu;
        };
        let target = MenuTarget {
            row,
            column,
            value: value.clone(),
            column_name: description.name.clone(),
            mark: description.mark,
            row_mark: self.rows[row].mark,
        };
        build(menu, &target, window, cx)
    }

    fn render_empty(
        &mut self,
        _: &mut Window,
        _: &mut Context<TableState<Self>>,
    ) -> impl IntoElement {
        // The owner of the grid explains why there are no rows.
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

fn follow(grid: &WeakEntity<Grid>, row: usize, column: usize, cx: &mut App) {
    let _ = grid.update(cx, |_, cx| cx.emit(GridEvent::Follow(row, column)));
}

impl Render for Grid {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let grid = cx.weak_entity();
        // A selected cell has a border that shows the focus.
        let selected = self.selected_cell(cx);
        let has_ring = selected.is_none();
        let table = self.table.clone();
        div()
            .id("grid")
            .size_full()
            .min_h_0()
            .on_action(move |_: &FollowReference, _, cx| {
                let cell = grid.upgrade().and_then(|grid| {
                    let grid = grid.read(cx);
                    grid.selected_cell(cx)
                });
                if let Some((row, column)) = cell {
                    follow(&grid, row, column, cx);
                }
            })
            .child(
                DataTable::new(&self.table)
                    .accessibility_label(self.label.clone())
                    .with_size(Size::Size(px(self.row_height)))
                    .header_row_height(px(HEADER_HEIGHT))
                    .bordered(false)
                    .focus_ring(has_ring),
            )
            .when(selected.is_some(), |this| {
                let anchor = self.table.read(cx).delegate().menu_anchor.clone();
                this.on_action(open_at_anchor(anchor))
            })
            // Shift-F10 opens the menu here if the selected cell is not visible.
            .context_menu(move |menu, window, cx| match selected {
                Some((row, _)) if window.last_input_was_keyboard() => {
                    cell_menu(table.clone(), row)(menu, window, cx)
                }
                _ => menu,
            })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_cell_shows_one_short_line() {
        let text = |value: Value| cell_text(&value).to_string();
        assert_eq!(text(Value::Text("a\nb\tc".to_owned())), "a b c");
        assert_eq!(text(Value::Text("é".repeat(500))).chars().count(), 200);
        assert_eq!(text(Value::Bytes(vec![0; 12])), "12 bytes");
        assert_eq!(text(Value::Text(String::new())), "");
    }

    #[test]
    fn a_column_is_as_wide_as_its_content() {
        let column = |name: &str| GridColumn {
            name: name.to_owned().into(),
            type_name: SharedString::default(),
            kind: Kind::Text,
            mark: None,
            sort: None,
        };
        let row = |text: &str| GridRow::new(vec![Value::Text(text.to_owned())]);
        let width = |name: &str, text: &str| widths(&[column(name)], &[row(text)], 1.)[0];
        assert_eq!(width("a", "b"), px(COLUMN_WIDTHS.0));
        assert!(width("a", &"b".repeat(20)) > width("a", &"b".repeat(15)));
        // A digit is wider than a letter, and a Japanese character is even wider.
        assert!(width("a", &"8".repeat(20)) > width("a", &"b".repeat(20)));
        assert!(width("a", &"港".repeat(20)) > width("a", &"8".repeat(20)));
        assert_eq!(width("a", &"b".repeat(400)), px(COLUMN_WIDTHS.1));
    }
}
