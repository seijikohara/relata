//! The table with the documents. Every document can have other fields, and a field can have
//! values of several types.

use std::{
    ops::{Deref, Range},
    rc::Rc,
    sync::Arc,
};

use gpui_kit::{
    App, AppContext as _, Context, Entity, EventEmitter, FocusHandle, Focusable,
    InteractiveElement as _, IntoElement, ParentElement as _, Pixels, Render, SharedString,
    Styled as _, Subscription, WeakEntity, Window,
    component::{
        ActiveTheme as _, FocusableExt as _, Sizable as _, Size,
        input::{InputEvent, InputState},
        menu::{ContextMenuExt as _, PopupMenu},
        table::{DataTable, TableEvent, TableState},
    },
    div,
    prelude::FluentBuilder as _,
    px,
};
use yorozu_core::{Data, Direction, Document};

use super::{cells::cell_menu, columns::Column, pending::Key, selection::Selected, values};
use crate::ui::grid::{MARK_WIDTH, RowMark, open_at_anchor, text_width};

const ROW_HEIGHT: f32 = 28.;
const HEADER_HEIGHT: f32 = 32.;
pub(super) const CELL_PADDING: f32 = 10.;
/// The space for the padding, the gap, and the sort control of a header.
const HEADER_EXTRA: f32 = 52.;
/// The size of the type in a header, as a part of the size of the name.
const TYPE_SCALE: f32 = 0.85;
/// The text size for which the widths are correct.
const DEFAULT_TEXT_SIZE: f32 = 16.;
const COLUMN_WIDTHS: (f32, f32) = (80., 320.);
/// The largest width of an identifier. Only the end of an elementId of Neo4j is different, so
/// the column has to show all of its characters.
const IDENTIFIER_WIDTH: f32 = 340.;
/// The number of rows that decide the width and the type of a column.
const MEASURED_ROWS: usize = 100;

/// Adds the commands for a cell to a menu. The function must not read the grid, because the
/// grid is busy at that time.
pub type BuildMenu = Rc<dyn Fn(PopupMenu, &Target, &mut Window, &mut App) -> PopupMenu>;

/// The cell that a menu belongs to.
#[derive(Clone, Debug)]
pub struct Target {
    pub column: Column,
    /// `None` if the document does not have the field.
    pub value: Option<Data>,
    pub document: Body,
    pub key: Key,
    pub mark: RowMark,
}

/// A document in the table.
#[derive(Clone, Debug)]
pub struct Row {
    pub key: Key,
    /// The content with the changes of the user.
    pub value: Body,
    /// The document in the database, if the user changed it.
    pub before: Option<Arc<Document>>,
    pub mark: RowMark,
}

/// The content of a row. The rows share the documents, because a document can be large.
#[derive(Clone, Debug)]
pub enum Body {
    Stored(Arc<Document>),
    Changed(Arc<Data>),
}

impl Deref for Body {
    type Target = Data;

    fn deref(&self) -> &Data {
        match self {
            Self::Stored(document) => &document.value,
            Self::Changed(value) => value,
        }
    }
}

impl Body {
    /// Returns whether two rows share their content. The function does not compare the values.
    pub fn is_same(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Stored(one), Self::Stored(other)) => Arc::ptr_eq(one, other),
            (Self::Changed(one), Self::Changed(other)) => Arc::ptr_eq(one, other),
            _ => false,
        }
    }
}

/// Something that the user did in the grid.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum GridEvent {
    /// The new order of the columns. The first column is the most important one.
    Sort(Vec<(usize, Direction)>),
    /// The user reached the last rows.
    NeedMore,
    Select,
    Edit(usize, usize),
    /// The user changed the text of the field.
    Change,
    /// The user finished the field. The number is the distance to the column to edit next.
    Accept(Option<isize>),
    /// The user closed the field without a change.
    Cancel,
}

/// The table.
pub struct Grid {
    table: Entity<TableState<Delegate>>,
    label: SharedString,
    _subscription: Subscription,
}

pub(super) struct Header {
    pub column: Column,
    /// The type of the values, or an empty text for several types.
    pub type_name: SharedString,
    pub is_number: bool,
    pub sort: Option<Direction>,
    pub width: Pixels,
}

pub(super) struct Editing {
    pub row: usize,
    pub column: usize,
    pub input: Entity<InputState>,
    pub problem: Option<SharedString>,
    _subscription: Subscription,
}

pub(super) struct Delegate {
    pub grid: WeakEntity<Grid>,
    pub headers: Vec<Header>,
    pub rows: Vec<Row>,
    pub has_more: bool,
    pub menu: Option<BuildMenu>,
    /// The cell of the last right click, or the selected cell.
    pub pointed: (usize, usize),
    /// Identifies the anchor of the menu in the pointed cell.
    pub menu_anchor: FocusHandle,
    pub editing: Option<Editing>,
}

impl EventEmitter<GridEvent> for Grid {}

impl Focusable for Grid {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.table.focus_handle(cx)
    }
}

/// Creates the header of a column from the first rows.
fn header(column: &Column, rows: &[Row], scale: f32) -> Header {
    let mut type_name = None;
    let mut is_mixed = false;
    let (mut numbers, mut others) = (0, 0);
    let mut content: f32 = 0.;
    for row in rows.iter().take(MEASURED_ROWS) {
        let Some(value) = column.value(&row.value) else {
            continue;
        };
        content = content.max(text_width(&values::cell_text(&value)));
        if *value == Data::Null {
            continue;
        }
        if values::is_number(&value) {
            numbers += 1;
        } else {
            others += 1;
        }
        let name = value.type_name().to_owned();
        is_mixed |= type_name.as_ref().is_some_and(|other| *other != name);
        type_name = Some(name);
    }
    let type_name = type_name.filter(|_| !is_mixed).unwrap_or_default();
    let mark = if column.is_key() { MARK_WIDTH } else { 0. };
    let title =
        text_width(column.title()) + text_width(&type_name) * TYPE_SCALE + mark + HEADER_EXTRA;
    let content = content + 2. * CELL_PADDING;
    let largest = match column {
        Column::Id | Column::From | Column::To => IDENTIFIER_WIDTH,
        Column::Labels | Column::Key(_) | Column::Field(_) => COLUMN_WIDTHS.1,
    };
    Header {
        column: column.clone(),
        type_name: type_name.into(),
        is_number: numbers > others,
        sort: None,
        width: px(title.max(content).clamp(COLUMN_WIDTHS.0, largest) * scale),
    }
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
                this.table.update(cx, |table, _| {
                    let headers = &mut table.delegate_mut().headers;
                    for (header, width) in headers.iter_mut().zip(widths) {
                        header.width = width;
                    }
                });
            }
            _ => {}
        });
        Self {
            table,
            label: label.into(),
            _subscription: events,
        }
    }

    /// Selects the commands for the menu of a cell.
    pub fn set_menu(&mut self, menu: BuildMenu, cx: &mut Context<Self>) {
        self.table
            .update(cx, |table, _| table.delegate_mut().menu = Some(menu));
    }

    /// Replaces the columns and the rows. The columns keep their widths if the new columns only
    /// follow the present ones. The selection follows its documents and its columns.
    pub fn set_content(
        &mut self,
        columns: &[Column],
        order: &[(String, Direction)],
        rows: Vec<Row>,
        has_more: bool,
        cx: &mut Context<Self>,
    ) {
        let selected = Selected::of(self, cx);
        self.table.update(cx, |table, cx| {
            // A larger text needs wider columns.
            let scale = cx.theme().font_size / px(DEFAULT_TEXT_SIZE);
            let delegate = table.delegate_mut();
            let count = delegate.headers.len();
            let continues = !delegate.rows.is_empty()
                && count <= columns.len()
                && delegate
                    .headers
                    .iter()
                    .zip(columns)
                    .all(|(old, new)| old.column == *new);
            if !continues {
                delegate.headers.clear();
            }
            let new = columns.iter().skip(delegate.headers.len());
            let new: Vec<Header> = new.map(|column| header(column, &rows, scale)).collect();
            delegate.headers.extend(new);
            for header in &mut delegate.headers {
                let name = header.column.sort_name();
                let mut order = order.iter();
                header.sort = order
                    .find(|(field, _)| Some(field.as_str()) == name)
                    .map(|(_, direction)| *direction);
            }
            delegate.rows = rows;
            delegate.has_more = has_more;
            table.refresh(cx);
            if !continues && count > 0 {
                table.clear_selection(cx);
            }
            cx.notify();
        });
        if let Some(selected) = selected {
            selected.restore(self, cx);
        }
        cx.notify();
    }

    /// Returns the rows.
    pub fn rows<'a>(&self, cx: &'a App) -> &'a [Row] {
        &self.table.read(cx).delegate().rows
    }

    /// Gives a row another key before the table gets the document with the key.
    pub(super) fn rename(&mut self, from: &Key, to: &Key, cx: &mut Context<Self>) {
        self.table.update(cx, |table, _| {
            let mut rows = table.delegate_mut().rows.iter_mut();
            if let Some(row) = rows.find(|row| row.key == *from) {
                row.key = to.clone();
            }
        });
    }

    /// Returns the column at a position.
    pub fn column(&self, index: usize, cx: &App) -> Option<Column> {
        let headers = &self.table.read(cx).delegate().headers;
        headers.get(index).map(|header| header.column.clone())
    }

    /// Returns the titles of the columns.
    pub fn titles(&self, cx: &App) -> Vec<String> {
        let headers = self.table.read(cx).delegate().headers.iter();
        headers
            .map(|header| header.column.title().to_owned())
            .collect()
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
        (!rows.is_empty()).then(|| (rows, 0..table.delegate().headers.len()))
    }

    /// Returns whether the selection has complete rows, and not single cells.
    pub(super) fn has_selected_rows(&self, cx: &App) -> bool {
        self.table.read(cx).selected_cells().is_none()
    }

    pub(super) fn clear_selection(&mut self, cx: &mut Context<Self>) {
        self.table.update(cx, |table, cx| table.clear_selection(cx));
    }

    /// Selects a cell, and scrolls to it.
    pub fn select(&mut self, row: usize, column: usize, cx: &mut Context<Self>) {
        self.table.update(cx, |table, cx| {
            table.set_selected_cell(row, column, cx);
            table.scroll_to_row(row, cx);
            table.scroll_to_col(column, cx);
        });
    }

    /// Shows the order of the documents in the headers again, after the order changed without
    /// the headers.
    pub fn restore_order(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let grid = cx.weak_entity();
        self.table.update(cx, |table, cx| {
            // The table reads the order of its columns only in the builder.
            let empty = TableState::new(Delegate::new(grid, cx), window, cx);
            *table = std::mem::replace(table, empty).multi_sort(true);
            cx.notify();
        });
    }

    /// Shows a field in a cell. Returns the first text of the field, which can differ from
    /// `text`.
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
        let changes = cx.subscribe(&input, |_, _, event, cx| {
            if matches!(event, InputEvent::Change) {
                cx.emit(GridEvent::Change);
            }
        });
        self.table.update(cx, |table, cx| {
            table.delegate_mut().editing = Some(Editing {
                row,
                column,
                input,
                problem: None,
                _subscription: changes,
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

    /// Returns the cell of the field.
    pub fn field_cell(&self, cx: &App) -> Option<(usize, usize)> {
        let editing = self.table.read(cx).delegate().editing.as_ref()?;
        Some((editing.row, editing.column))
    }

    /// Moves the field to another cell.
    pub fn move_field(&mut self, row: usize, column: usize, cx: &mut Context<Self>) {
        self.table.update(cx, |table, cx| {
            if let Some(editing) = &mut table.delegate_mut().editing {
                (editing.row, editing.column) = (row, column);
            }
            cx.notify();
        });
    }

    /// Explains why the text of the field is not valid, and returns the focus to the field.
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

    /// Returns the explanation of [`Self::reject`].
    pub fn problem(&self, cx: &App) -> Option<SharedString> {
        let editing = self.table.read(cx).delegate().editing.as_ref()?;
        editing.problem.clone()
    }

    /// Removes the field without a change of the focus.
    pub(super) fn remove_field(&mut self, cx: &mut Context<Self>) -> Option<Editing> {
        self.table.update(cx, |table, cx| {
            cx.notify();
            table.delegate_mut().editing.take()
        })
    }

    /// Removes the field. If the field had the focus, the grid gets it.
    pub fn stop_editing(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let editing = self.remove_field(cx);
        let had_focus =
            editing.is_some_and(|editing| editing.input.focus_handle(cx).is_focused(window));
        if had_focus {
            self.focus_handle(cx).focus(window, cx);
        }
    }
}

impl Render for Grid {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // A selected cell has a border that shows the focus.
        let selected = self.selected_cell(cx);
        let has_ring = selected.is_none();
        let table = self.table.clone();
        let content = div().id("documents-grid").size_full().min_h_0().child(
            DataTable::new(&self.table)
                .accessibility_label(self.label.clone())
                .with_size(Size::Size(px(ROW_HEIGHT)))
                .header_row_height(px(HEADER_HEIGHT))
                .bordered(false)
                .focus_ring(has_ring),
        );
        let content = content.when(selected.is_some(), |this| {
            let anchor = self.table.read(cx).delegate().menu_anchor.clone();
            this.on_action(open_at_anchor(anchor))
        });
        // Shift-F10 opens the menu here if the selected cell is not visible.
        content.context_menu(move |menu, window, cx| match selected {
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

    fn row(value: Data) -> Row {
        Row {
            key: Key::New(0),
            value: Body::Changed(Data::Object(vec![("a".to_owned(), value)]).into()),
            before: None,
            mark: RowMark::None,
        }
    }

    #[test]
    fn a_header_describes_the_first_values() {
        let column = Column::Field("a".to_owned());
        let of = |values: Vec<Data>| {
            let rows: Vec<Row> = values.into_iter().map(row).collect();
            let header = header(&column, &rows, 1.);
            (header.type_name.to_string(), header.is_number)
        };
        let numbers = of(vec![Data::integer(1), Data::Null, Data::integer(2)]);
        assert_eq!(numbers, ("Number".to_owned(), true));
        let mixed = of(vec![Data::integer(1), Data::text("b"), Data::text("c")]);
        assert_eq!(mixed, (String::new(), false));
        let wide = header(&column, &[row(Data::text("b".repeat(400)))], 1.);
        assert_eq!(wide.width, px(COLUMN_WIDTHS.1));
    }

    #[test]
    fn a_column_is_as_wide_as_its_characters() {
        let column = Column::Field("a".to_owned());
        let width = |text: String| header(&column, &[row(Data::text(text))], 1.).width;
        // A digit is wider than a letter, and a Japanese character is even wider.
        assert!(width("8".repeat(20)) > width("b".repeat(20)));
        assert!(width("港".repeat(20)) > width("8".repeat(20)));
    }
}
