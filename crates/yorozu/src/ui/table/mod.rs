//! A tab with the rows and the structure of a table.

mod edits;
mod field;
mod files;
mod filters;
mod inspector;
mod menu;
mod render;
mod review;
mod selection;
mod structure;
mod trail;

use std::{collections::HashMap, sync::Arc, time::Duration};

use gpui_kit::{
    App, AppContext as _, Context, Entity, FocusHandle, Focusable, SharedString, Subscription,
    Window,
};
use yorozu_core::{
    ChangeSet, Column, Connection, Control, Direction, Error, Filter, Page, Position, Row,
    TableName, TableQuery, TableStructure,
};

pub use self::trail::{Link, Station};
use self::{
    field::Field, filters::Filters, inspector::Referrer, selection::Selected, trail::is_reference,
};
use super::grid::{Grid, GridColumn, GridEvent, Mark};
use crate::{
    model::{ConnectionId, Connections},
    settings::Settings,
};

/// The part of the table that the tab shows.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum View {
    #[default]
    Rows,
    Structure,
}

/// The number of rows that meet the conditions.
#[derive(Clone, Debug, Default)]
enum Count {
    #[default]
    Unknown,
    Counting(Control),
    Known(u64),
}

/// The rows that the app has read.
#[derive(Debug, Default)]
struct Content {
    columns: Vec<Column>,
    rows: Vec<Row>,
    /// The start of the next page.
    next: Option<Position>,
    elapsed: Duration,
}

/// The state of the last request to the server.
#[derive(Clone, Debug)]
enum Reading {
    /// The first page replaces all rows.
    First(Control),
    More(Control),
    Done,
    Failed(SharedString),
}

pub struct TableTab {
    connections: Entity<Connections>,
    id: ConnectionId,
    connection: Arc<Connection>,
    trail: Vec<Station>,
    current: usize,
    view: View,
    structure: Option<Arc<TableStructure>>,
    /// The CREATE statement, for the view of the structure.
    definition: Option<Result<SharedString, SharedString>>,
    order: Vec<(String, Direction)>,
    content: Content,
    reading: Reading,
    /// The number of the last request. An older answer has no use.
    request: u64,
    count: Count,
    /// The number of the last count. The pages that the user reads during a count do
    /// not change the result.
    count_request: u64,
    /// The changes that the database does not have yet. The tables of the trail
    /// keep their changes.
    changes: HashMap<TableName, ChangeSet>,
    /// What a sheet writes to the database now, and what the user loses if it stops.
    writing: Option<SharedString>,
    /// Why the user cannot change the rows.
    edit_problem: Option<SharedString>,
    field: Option<Field>,
    filters: Entity<Filters>,
    referrers: Vec<Referrer>,
    referrer_control: Control,
    grid: Entity<Grid>,
    _subscriptions: Vec<Subscription>,
}

impl Focusable for TableTab {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.grid.focus_handle(cx)
    }
}

impl TableTab {
    pub fn new(
        connections: Entity<Connections>,
        id: ConnectionId,
        connection: Arc<Connection>,
        table: TableName,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let grid = cx.new(|cx| Grid::new(table.name.clone(), window, cx).sortable(cx));
        let filters = cx.new(|_| Filters::default());
        let subscriptions = vec![
            cx.subscribe_in(&grid, window, Self::handle_grid),
            cx.subscribe_in(&filters, window, |this, _, event, window, cx| {
                this.set_filter(event.0.clone(), window, cx);
            }),
            cx.observe_global::<Settings>(|_, cx| cx.notify()),
        ];
        let menu = menu::build(cx.weak_entity(), &grid, cx);
        grid.update(cx, |grid, cx| grid.set_menu(menu, cx));
        let mut tab = Self {
            connections,
            id,
            connection,
            trail: vec![Station::first(table)],
            current: 0,
            view: View::Rows,
            structure: None,
            definition: None,
            order: Vec::new(),
            content: Content::default(),
            reading: Reading::Done,
            request: 0,
            count: Count::Unknown,
            count_request: 0,
            changes: HashMap::new(),
            writing: None,
            edit_problem: None,
            field: None,
            filters,
            referrers: Vec::new(),
            referrer_control: Control::default(),
            grid,
            _subscriptions: subscriptions,
        };
        tab.load(window, cx);
        tab
    }

    /// Returns the connection of the rows.
    pub fn connection(&self) -> &ConnectionId {
        &self.id
    }

    /// Returns the table that the tab shows.
    pub fn table(&self) -> &TableName {
        &self.station().table
    }

    /// Returns the table with which the tab started.
    pub fn first_table(&self) -> &TableName {
        &self.trail[0].table
    }

    /// Returns the grid with the rows.
    pub fn grid(&self) -> &Entity<Grid> {
        &self.grid
    }

    fn station(&self) -> &Station {
        &self.trail[self.current]
    }

    /// Returns the rows that the tab shows.
    pub fn query(&self, cx: &App) -> TableQuery {
        TableQuery {
            filter: self.station().filter.clone(),
            order: self.order.clone(),
            page_size: Settings::get(cx).page_size(),
        }
    }

    fn is_reading(&self) -> bool {
        matches!(self.reading, Reading::First(_) | Reading::More(_))
    }

    fn stop_reading(&mut self) {
        if let Reading::First(control) | Reading::More(control) = &self.reading {
            control.cancel();
        }
        if let Count::Counting(control) = &self.count {
            control.cancel();
        }
        self.referrer_control.cancel();
    }

    /// Reads the structure and the first page again. A wrong text in the field
    /// stops the command.
    pub fn refresh(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.settle_field(window, cx) {
            self.reload(window, cx);
        }
    }

    /// Reads the structure and the first page again, because the app changed the
    /// rows. A field with a wrong text stays with its row.
    pub fn reload(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.settle_field(window, cx);
        self.structure = None;
        self.load(window, cx);
    }

    /// Reads the first page, and the structure if the app does not know it.
    fn load(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.stop_reading();
        self.count = Count::Unknown;
        self.count_request += 1;
        self.request += 1;
        let request = self.request;
        let control = Control::default();
        self.reading = Reading::First(control.clone());
        let (connection, table) = (self.connection.clone(), self.table().clone());
        let (structure, query) = (self.structure.clone(), self.query(cx));
        let reading = cx.background_spawn(async move {
            let session = connection.main();
            let structure = match structure {
                Some(structure) => structure,
                None => Arc::new(session.table(&table, &control)?),
            };
            let page = session.table_page(&structure, &query, None, &control);
            Ok::<_, Error>((structure, page))
        });
        cx.spawn_in(window, async move |this, cx| {
            let result = reading.await;
            // The tab can be closed.
            let _ = this.update_in(cx, |this, window, cx| {
                if this.request != request {
                    return;
                }
                match result {
                    Ok((structure, page)) => {
                        this.structure = Some(structure);
                        this.prepare_changes();
                        this.show_first_page(page, window, cx);
                    }
                    Err(error) => this.fail(&error, cx),
                }
            });
        })
        .detach();
        cx.notify();
    }

    fn show_first_page(
        &mut self,
        page: Result<Page, Error>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match page {
            Ok(page) => {
                let selected = self.selected(cx);
                self.reading = Reading::Done;
                self.content = Content {
                    columns: page.columns,
                    rows: page.rows,
                    next: page.next,
                    elapsed: page.elapsed,
                };
                let count = (self.content.rows.len(), self.content.next.is_some());
                self.trail[self.current].rows = Some(count);
                self.show_content(window, selected.as_ref(), cx);
                self.select_departure(cx);
            }
            Err(error) => self.fail(&error, cx),
        }
        self.update_filters(cx);
    }

    fn fail(&mut self, error: &Error, cx: &mut Context<Self>) {
        self.reading = match error {
            Error::Canceled => Reading::Done,
            error => Reading::Failed(error.to_string().into()),
        };
        cx.notify();
    }

    /// Adds the next page.
    fn load_more(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (Some(position), Some(structure), Reading::Done) = (
            self.content.next.clone(),
            self.structure.clone(),
            &self.reading,
        ) else {
            return;
        };
        self.request += 1;
        let request = self.request;
        let control = Control::default();
        self.reading = Reading::More(control.clone());
        let (connection, query) = (self.connection.clone(), self.query(cx));
        let reading = cx.background_spawn(async move {
            let session = connection.main();
            session.table_page(&structure, &query, Some(&position), &control)
        });
        cx.spawn_in(window, async move |this, cx| {
            let result = reading.await;
            let _ = this.update_in(cx, |this, window, cx| {
                if this.request != request {
                    return;
                }
                match result {
                    Ok(page) => {
                        let selected = this.selected(cx);
                        this.reading = Reading::Done;
                        this.content.rows.extend(page.rows);
                        this.content.next = page.next;
                        this.show_content(window, selected.as_ref(), cx);
                    }
                    Err(error) => this.fail(&error, cx),
                }
            });
        })
        .detach();
        cx.notify();
    }

    /// Passes the rows to the grid. `selected` is the selection before the rows changed.
    fn show_content(
        &mut self,
        window: &mut Window,
        selected: Option<&Selected>,
        cx: &mut Context<Self>,
    ) {
        let columns = self.grid_columns();
        let rows = self.grid_rows();
        // The new rows are the last ones, so the user asks for the next page.
        let has_more = self.content.next.is_some() && !self.has_new_rows();
        self.grid.update(cx, |grid, cx| {
            grid.set_content(columns, rows, has_more, cx);
        });
        if let Some(selected) = selected {
            self.follow_selection(selected, cx);
        }
        self.place_field(window, cx);
        self.update_referrers(cx);
        cx.notify();
    }

    fn grid_columns(&self) -> Vec<GridColumn> {
        let structure = self.structure.as_deref();
        self.content
            .columns
            .iter()
            .map(|column| {
                let definition = structure.and_then(|structure| structure.column(&column.name));
                let mark = structure.and_then(|structure| {
                    if structure.primary_key.contains(&column.name) {
                        Some(Mark::Key)
                    } else if is_reference(structure, &column.name) {
                        Some(Mark::Reference)
                    } else {
                        None
                    }
                });
                let sort = self
                    .order
                    .iter()
                    .find(|(name, _)| *name == column.name)
                    .map(|(_, direction)| *direction);
                GridColumn {
                    type_name: definition
                        .map_or(&column.type_name, |definition| &definition.type_name)
                        .to_lowercase()
                        .into(),
                    mark,
                    sort,
                    ..GridColumn::of_result(column)
                }
            })
            .collect()
    }

    fn handle_grid(
        &mut self,
        _: &Entity<Grid>,
        event: &GridEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match event {
            GridEvent::Sort(order) => {
                if !self.settle_field(window, cx) {
                    self.grid
                        .update(cx, |grid, cx| grid.restore_order(window, cx));
                    return;
                }
                let columns = &self.content.columns;
                self.order = order
                    .iter()
                    .filter_map(|(index, direction)| {
                        Some((columns.get(*index)?.name.clone(), *direction))
                    })
                    .collect();
                self.load(window, cx);
            }
            GridEvent::NeedMore => self.load_more(window, cx),
            GridEvent::Select => {
                self.leave_field(window, cx);
                self.update_referrers(cx);
                cx.notify();
            }
            GridEvent::Follow(row, column) => {
                let link = self.structure.as_deref().and_then(|structure| {
                    trail::reference(structure, self.content.rows.get(*row)?, *column)
                });
                if let Some(link) = link {
                    self.follow(*row, &link, window, cx);
                }
            }
            GridEvent::Edit(row, column) => self.edit_cell(*row, *column, window, cx),
            GridEvent::Accept(step) => self.accept_field(*step, window, cx),
            GridEvent::Cancel => self.cancel_field(window, cx),
        }
    }

    fn update_filters(&mut self, cx: &mut Context<Self>) {
        let columns = self.structure.iter().flat_map(|structure| {
            let columns = structure.columns.iter();
            columns.map(|column| (column.name.clone().into(), column.kind))
        });
        let (columns, applied) = (columns.collect(), self.station().filter.clone());
        self.filters
            .update(cx, |filters, cx| filters.show(columns, applied, cx));
    }

    /// Selects other rows of the same table. A wrong text in the field stops the
    /// command.
    pub fn set_filter(&mut self, filter: Filter, window: &mut Window, cx: &mut Context<Self>) {
        if self.station().filter == filter {
            return;
        }
        if !self.settle_field(window, cx) {
            self.update_filters(cx);
            return;
        }
        let station = &mut self.trail[self.current];
        station.filter = filter;
        // The conditions of the reference are not the conditions of the rows any
        // more.
        station.arrival = None;
        station.departure.clear();
        self.trail.truncate(self.current + 1);
        self.load(window, cx);
    }

    /// Goes from a row to the rows at the end of a link.
    fn follow(&mut self, row: usize, link: &Link, window: &mut Window, cx: &mut Context<Self>) {
        if !self.settle_field(window, cx) {
            return;
        }
        if let (Some(structure), Some(row)) = (&self.structure, self.content.rows.get(row)) {
            self.trail[self.current].departure = trail::key_of(structure, row);
        }
        self.trail.truncate(self.current + 1);
        self.trail.push(Station::at(link));
        self.arrive(self.current + 1, window, cx);
    }

    /// Returns to a station of the trail.
    fn go_to(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        let is_other = index < self.trail.len() && index != self.current;
        if is_other && self.settle_field(window, cx) {
            self.arrive(index, window, cx);
        }
    }

    /// Returns to the previous station.
    pub fn go_back(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(index) = self.current.checked_sub(1) {
            self.go_to(index, window, cx);
        }
    }

    fn arrive(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        self.current = index;
        self.view = View::Rows;
        self.structure = None;
        self.definition = None;
        self.order.clear();
        self.content = Content::default();
        self.referrers.clear();
        self.show_content(window, None, cx);
        self.load(window, cx);
        self.grid.focus_handle(cx).focus(window, cx);
    }

    /// Selects the row from which the user left the table. An open field keeps
    /// its selection.
    fn select_departure(&mut self, cx: &mut Context<Self>) {
        if self.field.is_some() {
            return;
        }
        let Some(structure) = self.structure.clone() else {
            return;
        };
        let departure = &self.station().departure;
        let position = self
            .content
            .rows
            .iter()
            .position(|row| !departure.is_empty() && trail::key_of(&structure, row) == *departure)
            // A new station has few rows, so the first one is a good start.
            .or_else(|| (self.current > 0 && !self.content.rows.is_empty()).then_some(0));
        if let Some(row) = position {
            self.grid.update(cx, |grid, cx| grid.select(row, 0, cx));
        }
    }

    /// Counts the rows that meet the conditions.
    fn count(&mut self, cx: &mut Context<Self>) {
        let Some(structure) = self.structure.clone() else {
            return;
        };
        let control = Control::default();
        self.count = Count::Counting(control.clone());
        let (connection, filter) = (self.connection.clone(), self.station().filter.clone());
        self.count_request += 1;
        let request = self.count_request;
        let counting = cx.background_spawn(async move {
            let session = connection.main();
            session.count_rows(&structure, &filter, &control)
        });
        cx.spawn(async move |this, cx| {
            let result = counting.await;
            let _ = this.update(cx, |this, cx| {
                if this.count_request != request {
                    return;
                }
                this.count = match result {
                    Ok(count) => Count::Known(count),
                    Err(error) => {
                        log::warn!("The rows cannot be counted: {error}");
                        Count::Unknown
                    }
                };
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    /// Selects the rows or the structure.
    pub fn show(&mut self, view: View, cx: &mut Context<Self>) {
        self.view = view;
        if view == View::Structure {
            self.read_definition(cx);
        }
        cx.notify();
    }
}

impl Drop for TableTab {
    fn drop(&mut self) {
        self.stop_reading();
    }
}
