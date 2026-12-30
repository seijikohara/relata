//! A tab that compares two tables or two results.

mod render;
mod result;
mod source;

use std::sync::Arc;

use futures_util::future::join;
use gpui_kit::{
    AppContext as _, Context, Entity, EventEmitter, FocusHandle, Focusable, SharedString,
    Subscription, Window,
};
use yorozu_core::{
    Column, Control, Error, ResultSet, Row, RowComparison, TableComparison, TableStructure,
    compare_rows, compare_tables,
};

use self::{
    result::Shown,
    source::{Input, Source},
};
use super::{
    exchange::export::{self, Insert, Request},
    grid::Grid,
    notices,
};
use crate::model::{ConnectionId, Connections};

pub use self::source::Start;

/// The largest number of rows of a side. The app keeps all of them.
const ROW_LIMIT: usize = 100_000;

/// The part of the comparison that the tab shows.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum View {
    #[default]
    Rows,
    Structure,
}

/// Something that the window does for the tab.
pub enum CompareEvent {
    /// The user selected a connection that is not open.
    Connect(ConnectionId),
}

/// The rows of a side.
#[derive(Clone, Debug)]
struct Loaded {
    /// The structure, if the side is a table.
    structure: Option<TableStructure>,
    columns: Vec<Column>,
    rows: Vec<Row>,
    is_complete: bool,
}

impl Loaded {
    fn result_set(&self) -> ResultSet<'_> {
        ResultSet {
            columns: &self.columns,
            rows: &self.rows,
            is_complete: self.is_complete,
        }
    }
}

/// The rows of both sides, and what the app knows about them.
struct Content {
    sides: Arc<[Loaded; 2]>,
    /// The names of the sides at the time of the comparison.
    names: [String; 2],
    /// The names of the columns that both sides have.
    common: Vec<String>,
    /// The columns that identify a row.
    key: Vec<String>,
    rows: Result<Arc<RowComparison>, SharedString>,
    /// The differences between two tables.
    structure: Option<TableComparison>,
}

enum State {
    Idle,
    Reading(Control),
    Failed(SharedString),
}

pub struct CompareTab {
    connections: Entity<Connections>,
    inputs: [Input; 2],
    state: State,
    content: Option<Content>,
    view: View,
    shown: Shown,
    grid: Entity<Grid>,
    focus: FocusHandle,
    _subscriptions: Vec<Subscription>,
}

impl EventEmitter<CompareEvent> for CompareTab {}

impl Focusable for CompareTab {
    fn focus_handle(&self, _: &gpui_kit::App) -> FocusHandle {
        self.focus.clone()
    }
}

/// Selects the columns that identify a row, if the user did not select them.
fn default_key(sides: &[Loaded; 2], common: &[String]) -> Vec<String> {
    let is_common = |name: &String| {
        let mut names = common.iter();
        names.any(|common| common.eq_ignore_ascii_case(name))
    };
    let of_table = sides
        .iter()
        .filter_map(|side| side.structure.as_ref())
        .map(|table| &table.primary_key)
        .find(|key| !key.is_empty() && key.iter().all(is_common));
    // The first column of a result is usually its key.
    of_table
        .cloned()
        .unwrap_or_else(|| common.first().cloned().into_iter().collect())
}

fn common_columns(sides: &[Loaded; 2]) -> Vec<String> {
    let [left, right] = sides;
    let names = left.columns.iter().map(|column| &column.name);
    names
        .filter(|name| {
            let mut others = right.columns.iter();
            others.any(|other| other.name.eq_ignore_ascii_case(name))
        })
        .cloned()
        .collect()
}

/// Compares the rows. The function takes long for many rows.
fn compare(sides: &[Loaded; 2], key: &[String]) -> Result<Arc<RowComparison>, SharedString> {
    let [left, right] = sides;
    match compare_rows(left.result_set(), right.result_set(), key) {
        Ok(comparison) => Ok(Arc::new(comparison)),
        Err(error) => Err(error.to_string().into()),
    }
}

impl Content {
    /// Compares both sides. The function takes long for many rows.
    fn new(sides: [Loaded; 2], names: [String; 2], key: Option<Vec<String>>) -> Self {
        let common = common_columns(&sides);
        let key = key
            .filter(|key| key.iter().all(|name| common.contains(name)))
            .unwrap_or_else(|| default_key(&sides, &common));
        let rows = if common.is_empty() {
            Err("Both sides have no column with the same name.".into())
        } else {
            compare(&sides, &key)
        };
        let structure = match (&sides[0].structure, &sides[1].structure) {
            (Some(left), Some(right)) => Some(compare_tables(left, right)),
            _ => None,
        };
        Self {
            sides: Arc::new(sides),
            names,
            common,
            key,
            rows,
            structure,
        }
    }
}

impl CompareTab {
    pub fn new(
        connections: Entity<Connections>,
        start: [Start; 2],
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let subscriptions = vec![cx.observe_in(&connections, window, |this, _, window, cx| {
            this.update_tables(window, cx);
        })];
        let grid = cx.new(|cx| Grid::new("Differences", window, cx).with_two_values());
        let mut index = 0;
        let inputs = start.map(|start| {
            index += 1;
            Input::new(index - 1, start, window, cx)
        });
        let mut tab = Self {
            connections,
            inputs,
            state: State::Idle,
            content: None,
            view: View::Rows,
            shown: Shown::All,
            grid,
            focus: cx.focus_handle(),
            _subscriptions: subscriptions,
        };
        tab.update_tables(window, cx);
        tab
    }

    /// Returns the connection that gives the tab its color.
    pub fn connection(&self) -> Option<&ConnectionId> {
        self.inputs[0].id.as_ref()
    }

    /// Returns the grid with the different rows.
    pub fn grid(&self) -> &Entity<Grid> {
        &self.grid
    }

    /// Returns the result in one line, or the reason why there is none.
    pub fn summary(&self) -> Option<SharedString> {
        if let State::Failed(problem) = &self.state {
            return Some(problem.clone());
        }
        let content = self.content.as_ref()?;
        Some(match &content.rows {
            Ok(rows) => result::summary(rows, &content.names).into(),
            Err(problem) => problem.clone(),
        })
    }

    fn is_reading(&self) -> bool {
        matches!(self.state, State::Reading(_))
    }

    fn stop(&self) {
        if let State::Reading(control) = &self.state {
            control.cancel();
        }
    }

    /// Reads both sides, and compares them.
    pub fn run(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.is_reading() {
            return;
        }
        let requests = [0, 1].map(|side| self.inputs[side].request(&self.connections, cx));
        let [left, right] = match requests {
            [Ok(left), Ok(right)] => [left, right],
            [Err(problem), _] | [_, Err(problem)] => {
                self.state = State::Failed(problem.into());
                cx.notify();
                return;
            }
        };
        let control = Control::default();
        self.state = State::Reading(control.clone());
        let names = self.names(cx);
        let key = self.content.as_ref().map(|content| content.key.clone());
        let other = control.clone();
        let left = cx.background_spawn(async move { left.read(&control) });
        let right = cx.background_spawn(async move { right.read(&other) });
        let comparing = cx.background_spawn(async move {
            let (left, right) = join(left, right).await;
            Ok(Content::new([left?, right?], names, key))
        });
        cx.spawn_in(window, async move |this, cx| {
            let result = comparing.await;
            let _ = this.update(cx, |this, cx| this.receive(result, cx));
        })
        .detach();
        cx.notify();
    }

    fn receive(&mut self, result: Result<Content, Error>, cx: &mut Context<Self>) {
        self.state = match result {
            Ok(content) => {
                if content.structure.is_none() {
                    self.view = View::Rows;
                }
                self.content = Some(content);
                self.show(Shown::All, cx);
                State::Idle
            }
            Err(Error::Canceled) => State::Idle,
            Err(error) => State::Failed(error.to_string().into()),
        };
        cx.notify();
    }

    /// Names the sides so that the user can distinguish them.
    fn names(&self, cx: &gpui_kit::App) -> [String; 2] {
        let connections = self.connections.read(cx);
        let [left, right] = &self.inputs;
        let connection = |input: &Input| {
            let entry = connections.entry(input.id.as_ref()?)?;
            Some(entry.saved.name.to_string())
        };
        let table = |input: &Input| match &input.source {
            Source::Table(table) => table.as_ref().map(ToString::to_string),
            Source::Sql => None,
        };
        let pairs = [
            (connection(left), connection(right)),
            (table(left), table(right)),
        ];
        let found = pairs.into_iter().find_map(|(left, right)| {
            let (left, right) = (left?, right?);
            (left != right).then_some([left, right])
        });
        found.unwrap_or_else(|| ["the left side".to_owned(), "the right side".to_owned()])
    }

    /// Shows the differences between the definitions of the tables.
    pub fn show_structure(&mut self, cx: &mut Context<Self>) {
        self.view = View::Structure;
        cx.notify();
    }

    /// Shows a part of the differences.
    fn show(&mut self, shown: Shown, cx: &mut Context<Self>) {
        self.shown = shown;
        if let Some(content) = &self.content
            && let Ok(comparison) = &content.rows
        {
            let columns = result::grid_columns(comparison, &content.sides[0]);
            let rows = result::grid_rows(comparison, &content.sides, &content.names, shown);
            self.grid
                .update(cx, |grid, cx| grid.set_content(columns, rows, false, cx));
        }
        cx.notify();
    }

    /// Adds a column to the key, or removes it. The rows stay the same.
    fn toggle_key(&mut self, name: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some(content) = &mut self.content else {
            return;
        };
        match content.key.iter().position(|key| key == name) {
            Some(position) => {
                content.key.remove(position);
            }
            None => content.key.push(name.to_owned()),
        }
        let (sides, key) = (content.sides.clone(), content.key.clone());
        let used = key.clone();
        let comparing = cx.background_spawn(async move { compare(&sides, &key) });
        cx.spawn_in(window, async move |this, cx| {
            let rows = comparing.await;
            let _ = this.update(cx, |this, cx| {
                // The user can have changed the key again.
                if let Some(content) = &mut this.content
                    && content.key == used
                {
                    content.rows = rows;
                    this.show(this.shown, cx);
                }
            });
        })
        .detach();
        cx.notify();
    }

    /// Asks for a file for the visible differences.
    pub fn export(&self, window: &mut Window, cx: &mut Context<Self>) {
        let content = self.content.as_ref();
        let Some((content, comparison)) =
            content.and_then(|content| Some((content, content.rows.as_ref().ok()?)))
        else {
            let help = "Compare two tables or two results first.";
            notices::inform("There are no rows to export", help, window, cx);
            return;
        };
        let (columns, rows) =
            result::file_rows(comparison, &content.sides, &content.names, self.shown);
        let count = crate::format::count(rows.len(), "row");
        let request = Request {
            name: "differences".to_owned(),
            explanation: format!(
                "{count} with a difference. The file has a column for each side, and the first \
                 column names the kind of the difference."
            )
            .into(),
            insert: Insert::No,
            source: export::Source::Rows(columns, rows),
        };
        export::open(request, window, cx);
    }
}

impl Drop for CompareTab {
    fn drop(&mut self) {
        self.stop();
    }
}
