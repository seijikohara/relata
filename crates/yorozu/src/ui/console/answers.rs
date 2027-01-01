//! What a database answered to the commands of a console.

use std::{
    collections::{HashMap, HashSet},
    sync::Arc,
    time::Duration,
};

use gpui_kit::{App, AppContext as _, Context, Entity, SharedString, Window};
use yorozu_core::{Column, Data, Kind, PlaceKind, Reply, Row, StoreKind, Value};

use super::ConsoleTab;
use crate::{
    format,
    ui::{
        data_tree::DataTree,
        documents::columns::Words,
        exchange::read_only_menu,
        graph::{Graph, GraphEvent, GraphView, Source, elements, graph_of},
        grid::{Grid, GridColumn, GridRow},
        sql::log::excerpt,
    },
};

/// The largest number of columns on the screen for documents with different fields. More
/// columns make the table slow, and nobody can read them. An export has all fields.
const MAX_COLUMNS: usize = 200;
/// The name of the column for documents without fields.
const VALUE_COLUMN: &str = "value";

/// How the console shows a result.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum View {
    /// A picture of the nodes and the relationships.
    Graph,
    /// A row for each node and each relationship.
    Elements,
    /// The parts of the values, with a line for each part.
    Tree,
    /// A row for each document or row.
    Table,
    /// One text with its line breaks.
    Text,
}

impl View {
    pub(super) fn label(self) -> &'static str {
        match self {
            Self::Graph => "Graph",
            Self::Elements => "Elements",
            Self::Tree => "Tree",
            Self::Table => "Table",
            Self::Text => "Text",
        }
    }
}

/// The values of a result.
#[derive(Clone, Debug)]
pub(super) enum Content {
    /// An array with the documents.
    Documents(Arc<Data>),
    Rows {
        columns: Arc<[String]>,
        rows: Arc<Vec<Vec<Data>>>,
    },
    Value(Arc<Data>),
    /// The plan of a command that did not run.
    Plan(Arc<Data>),
}

/// The result of a command. A command can have more than one result.
pub(super) struct Answer {
    /// The beginning of the command.
    pub command: SharedString,
    pub content: Content,
    /// The words of the product for the documents.
    pub words: Words,
    pub elapsed: Duration,
    /// The limit, if the database has more documents or rows.
    pub limit: Option<usize>,
    /// The number of the fields, if the table on the screen has only a part of them.
    pub fields: Option<usize>,
    /// The views that fit the values. The first one is the best.
    pub views: Vec<View>,
    pub view: View,
    pub tree: Option<Entity<DataTree>>,
    pub grid: Option<Entity<Grid>>,
    pub graph: Option<Entity<GraphView>>,
    /// The table with the elements of the graph.
    pub elements: Option<Entity<Grid>>,
}

/// A result without its elements on the screen.
#[derive(Debug)]
struct Part {
    values: Values,
    is_truncated: bool,
}

#[derive(Debug)]
enum Values {
    Documents(Vec<Data>),
    Rows(Arc<[String]>, Vec<Vec<Data>>),
    Value(Data),
}

/// The replies to a command.
#[derive(Debug, Default)]
pub(super) struct Collected {
    parts: Vec<Part>,
    pub messages: Vec<String>,
}

impl Collected {
    /// Adds a reply. The database sends a large result in several replies.
    pub fn add(&mut self, reply: Reply) {
        let last = self.parts.last_mut().filter(|part| !part.is_truncated);
        let values = match reply {
            Reply::Documents(more) => {
                if let Some(Part {
                    values: Values::Documents(documents),
                    ..
                }) = last
                {
                    documents.extend(more);
                    return;
                }
                Values::Documents(more)
            }
            Reply::Rows {
                columns,
                rows: more,
            } => {
                if let Some(Part {
                    values: Values::Rows(names, rows),
                    ..
                }) = last
                    && *names == columns
                {
                    rows.extend(more);
                    return;
                }
                Values::Rows(columns, more)
            }
            Reply::Value(value) => Values::Value(value),
            Reply::Message(message) => return self.messages.push(message),
            Reply::Truncated => {
                if let Some(part) = last {
                    part.is_truncated = true;
                }
                return;
            }
        };
        self.parts.push(Part {
            values,
            is_truncated: false,
        });
    }

    /// Returns the number of documents and rows for the history.
    pub fn row_count(&self) -> Option<u64> {
        let counts = self.parts.iter().map(|part| match &part.values {
            Values::Documents(documents) => documents.len(),
            Values::Rows(_, rows) => rows.len(),
            Values::Value(_) => 1,
        });
        (!self.parts.is_empty()).then(|| counts.sum::<usize>() as u64)
    }

    /// Returns the results of a command with a limit.
    pub fn into_contents(self, limit: usize) -> impl Iterator<Item = (Content, Option<usize>)> {
        self.parts.into_iter().map(move |part| {
            let content = match part.values {
                Values::Documents(documents) => {
                    Content::Documents(Arc::new(Data::Array(documents)))
                }
                Values::Rows(columns, rows) => Content::Rows {
                    columns,
                    rows: Arc::new(rows),
                },
                Values::Value(value) => Content::Value(Arc::new(value)),
            };
            (content, part.is_truncated.then_some(limit))
        })
    }
}

/// Returns the words for the documents in a result. A command can read several places, so only
/// the product selects the words.
fn words_of(store: StoreKind) -> Words {
    Words::of(store, PlaceKind::Collection)
}

impl Content {
    /// Returns the documents.
    pub fn documents(&self) -> Option<&[Data]> {
        match self {
            Self::Documents(documents) => match documents.as_ref() {
                Data::Array(documents) => Some(documents),
                _ => None,
            },
            _ => None,
        }
    }

    /// Returns the number of documents, rows, or values.
    pub fn count(&self) -> usize {
        match self {
            Self::Documents(documents) => documents.count().unwrap_or_default(),
            Self::Rows { rows, .. } => rows.len(),
            Self::Value(_) | Self::Plan(_) => 1,
        }
    }

    /// Describes the count, such as `3 documents`.
    pub fn count_text(&self, words: Words) -> Option<String> {
        match self {
            Self::Documents(_) => Some(format::count(self.count(), words.one)),
            Self::Rows { .. } => Some(format::count(self.count(), "row")),
            Self::Value(_) => None,
            Self::Plan(_) => Some("Plan".to_owned()),
        }
    }

    /// Returns the name of the tree.
    fn title(&self, words: Words) -> &'static str {
        match self {
            Self::Documents(_) => words.title,
            Self::Rows { .. } | Self::Value(_) => "Value",
            Self::Plan(_) => "Plan",
        }
    }

    /// Returns the value for the tree, and for a file with JSON.
    pub fn value(&self) -> Option<Arc<Data>> {
        match self {
            Self::Rows { rows, .. } => match rows.as_slice() {
                [row] if row.len() == 1 => Some(Arc::new(row[0].clone())),
                _ => None,
            },
            Self::Documents(value) | Self::Value(value) | Self::Plan(value) => Some(value.clone()),
        }
    }

    /// Returns the columns and the rows of the table. `max_fields` limits the columns for
    /// the fields of documents.
    pub fn table(&self, max_fields: usize) -> Option<(Vec<Column>, Vec<Row>)> {
        match self {
            Self::Documents(_) => {
                let documents = self.documents()?;
                let mut names = field_names(documents);
                names.truncate(max_fields);
                Some(table_of_documents(documents, &names))
            }
            Self::Rows { columns, rows } => {
                let of_column = |index: usize| rows.iter().map(move |row| row.get(index));
                let columns = columns
                    .iter()
                    .enumerate()
                    .map(|(index, name)| column(name, of_column(index)))
                    .collect();
                let rows = rows.iter();
                let rows = rows.map(|row| row.iter().map(Data::cell).collect());
                Some((columns, rows.collect()))
            }
            Self::Value(_) | Self::Plan(_) => None,
        }
    }

    /// Returns the nodes and the relationships in the values.
    fn graph(&self) -> Option<Graph> {
        match self {
            Self::Documents(documents) => graph_of([documents.as_ref()]),
            Self::Rows { rows, .. } => graph_of(rows.iter().flatten()),
            Self::Value(value) => graph_of([value.as_ref()]),
            Self::Plan(_) => None,
        }
    }

    fn views(&self) -> Vec<View> {
        let is_text = |value: &Data| matches!(value, Data::Text(_));
        match self {
            Self::Documents(_) => vec![View::Tree, View::Table],
            Self::Rows { .. } if self.value().is_some() => vec![View::Tree, View::Table],
            Self::Rows { .. } => vec![View::Table],
            Self::Value(value) if is_text(value) => vec![View::Text],
            Self::Value(_) | Self::Plan(_) => vec![View::Tree],
        }
    }
}

/// Returns the names of the fields on the first level, in the order of the documents.
fn field_names(documents: &[Data]) -> Vec<&str> {
    let mut names = Vec::new();
    let mut known = HashSet::new();
    let mut add = |name| {
        if known.insert(name) {
            names.push(name);
        }
    };
    for document in documents {
        match document.fields() {
            Some(fields) => fields.iter().for_each(|(name, _)| add(name.as_str())),
            None => add(VALUE_COLUMN),
        }
    }
    names
}

/// Creates a table with a column for each name.
fn table_of_documents(documents: &[Data], names: &[&str]) -> (Vec<Column>, Vec<Row>) {
    let positions: HashMap<&str, usize> = names
        .iter()
        .enumerate()
        .map(|(position, name)| (*name, position))
        .collect();
    let mut cells: Vec<Vec<Option<&Data>>> = Vec::with_capacity(documents.len());
    for document in documents {
        let mut row = vec![None; names.len()];
        let mut set = |name: &str, value| {
            // The first value counts if a document has the name twice.
            if let Some(position) = positions.get(name) {
                row[*position].get_or_insert(value);
            }
        };
        match document.fields() {
            Some(fields) => fields.iter().for_each(|(name, value)| set(name, value)),
            None => set(VALUE_COLUMN, document),
        }
        cells.push(row);
    }
    let columns = names
        .iter()
        .enumerate()
        .map(|(index, name)| column(name, cells.iter().map(|row| row[index])))
        .collect();
    let rows = cells.into_iter().map(|row| {
        let row = row.into_iter();
        row.map(|value| value.map_or(Value::Null, Data::cell))
            .collect()
    });
    (columns, rows.collect())
}

/// Describes a column by its values. The database gives no type for a column.
fn column<'a>(name: &str, values: impl Iterator<Item = Option<&'a Data>>) -> Column {
    let mut type_name: Option<&str> = None;
    for value in values.flatten().filter(|value| **value != Data::Null) {
        match type_name {
            None => type_name = Some(value.type_name()),
            Some(known) if known == value.type_name() => {}
            Some(_) => {
                type_name = Some("Mixed");
                break;
            }
        }
    }
    let kind = match type_name {
        Some("Number") => Kind::Double,
        Some("Boolean") => Kind::Bool,
        Some("Object" | "Array") => Kind::Json,
        _ => Kind::Text,
    };
    Column {
        name: name.to_owned(),
        type_name: type_name.unwrap_or_default().to_owned(),
        kind,
    }
}

impl Answer {
    /// Creates the elements for a result. `command` is the text without its passwords, and
    /// `source` is the database of the command.
    pub fn new(
        command: &str,
        content: Content,
        limit: Option<usize>,
        elapsed: Duration,
        source: Source,
        window: &mut Window,
        cx: &mut Context<ConsoleTab>,
    ) -> Self {
        let words = words_of(source.store.kind());
        let mut views = content.views();
        let graph = content
            .graph()
            .map(|graph| cx.new(|cx| GraphView::new(graph, Some(source), cx)));
        if let Some(graph) = &graph {
            views.splice(0..0, [View::Graph, View::Elements]);
            cx.subscribe(graph, |this, graph, _: &GraphEvent, cx| {
                this.update_elements(&graph, cx);
            })
            .detach();
        }
        let mut answer = Self {
            command: excerpt(command).into(),
            elapsed,
            limit,
            fields: None,
            view: views[0],
            views,
            tree: None,
            grid: None,
            graph,
            elements: None,
            content,
            words,
        };
        answer.show(answer.view, window, cx);
        answer
    }

    /// Selects a view, and creates its elements for the first time.
    pub fn show(&mut self, view: View, window: &mut Window, cx: &mut Context<ConsoleTab>) {
        if !self.views.contains(&view) {
            return;
        }
        self.view = view;
        match view {
            View::Tree if self.tree.is_none() => {
                let name = self.content.title(self.words);
                let value = self.content.value();
                self.tree = value.map(|value| cx.new(|cx| DataTree::new(name, value, cx)));
            }
            View::Table if self.grid.is_none() => {
                let fields = self.content.documents().map(field_names);
                self.fields = fields
                    .map(|fields| fields.len())
                    .filter(|count| *count > MAX_COLUMNS);
                self.grid = self
                    .content
                    .table(MAX_COLUMNS)
                    .map(|table| create_grid("Result", table, window, cx));
            }
            View::Elements if self.elements.is_none() => {
                self.elements = self.graph.as_ref().map(|graph| {
                    let table = elements(graph.read(cx).graph());
                    create_grid("Elements of the graph", table, window, cx)
                });
            }
            View::Graph | View::Elements | View::Tree | View::Table | View::Text => {}
        }
    }

    /// Returns the columns and the rows of the visible table for a file, with all fields.
    pub fn table(&self, cx: &App) -> Option<(Vec<Column>, Vec<Row>)> {
        match self.view {
            View::Graph | View::Elements => Some(elements(self.graph.as_ref()?.read(cx).graph())),
            View::Table => self.content.table(usize::MAX),
            View::Tree | View::Text => None,
        }
    }

    /// Explains that the result, or the table on the screen, is not complete.
    pub fn note(&self) -> Option<String> {
        let noun = match self.content {
            Content::Documents(_) => self.words.one,
            _ => "row",
        };
        let result = self.limit.map(|limit| {
            let limit = format::digits(limit);
            format!("Yorozu shows the first {limit} {noun}s. Raise the limit to read more.")
        });
        let fields = self.fields.filter(|_| self.view == View::Table);
        let table = fields.map(|count| {
            let (shown, count) = (format::digits(MAX_COLUMNS), format::digits(count));
            format!(
                "The table shows the first {shown} of {count} fields. An export has all fields."
            )
        });
        let notes: Vec<String> = result.into_iter().chain(table).collect();
        (!notes.is_empty()).then(|| notes.join(" "))
    }
}

fn create_grid(
    label: &'static str,
    (columns, rows): (Vec<Column>, Vec<Row>),
    window: &mut Window,
    cx: &mut Context<ConsoleTab>,
) -> Entity<Grid> {
    let columns = columns.iter().map(GridColumn::of_result).collect();
    let rows = rows.into_iter().map(GridRow::new).collect();
    cx.new(|cx| {
        let mut grid = Grid::new(label, window, cx);
        grid.set_content(columns, rows, false, cx);
        grid.set_menu(read_only_menu(cx.weak_entity()), cx);
        grid
    })
}

impl ConsoleTab {
    /// Adds the new elements of a graph to its table.
    fn update_elements(&mut self, graph: &Entity<GraphView>, cx: &mut Context<Self>) {
        let answer = self
            .answers
            .iter()
            .find(|answer| answer.graph.as_ref() == Some(graph));
        if let Some(grid) = answer.and_then(|answer| answer.elements.as_ref()) {
            let (_, rows) = elements(graph.read(cx).graph());
            let rows = rows.into_iter().map(GridRow::new).collect();
            grid.update(cx, |grid, cx| grid.set_rows(rows, false, cx));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn documents(text: &str) -> Vec<Data> {
        match Data::parse(text) {
            Ok(Data::Array(documents)) => documents,
            other => panic!("{other:?} is not an array"),
        }
    }

    #[test]
    fn replies_of_one_result_belong_together() {
        let columns: Arc<[String]> = ["a".to_owned()].into();
        let rows = |number: i64| Reply::Rows {
            columns: columns.clone(),
            rows: vec![vec![Data::integer(number)]],
        };
        let mut collected = Collected::default();
        collected.add(Reply::Documents(documents("[{a: 1}]")));
        collected.add(Reply::Documents(documents("[{a: 2}]")));
        collected.add(rows(1));
        collected.add(rows(2));
        collected.add(Reply::Truncated);
        collected.add(rows(3));
        collected.add(Reply::Message("Done".to_owned()));
        assert_eq!(collected.row_count(), Some(5));
        assert_eq!(collected.messages, ["Done"]);
        let contents: Vec<_> = collected
            .into_contents(2)
            .map(|(content, limit)| (content.count(), limit))
            .collect();
        assert_eq!(contents, [(2, None), (2, Some(2)), (1, None)]);
        assert_eq!(Collected::default().row_count(), None);
    }

    #[test]
    fn documents_with_different_fields_share_a_table() {
        let documents = documents("[{a: 1, b: \"x\"}, {c: [1], a: 2.5}, 7]");
        let (columns, rows) = table_of_documents(&documents, &field_names(&documents));
        let columns: Vec<_> = columns
            .iter()
            .map(|column| (column.name.as_str(), column.kind))
            .collect();
        let expected = [
            ("a", Kind::Double),
            ("b", Kind::Text),
            ("c", Kind::Json),
            ("value", Kind::Double),
        ];
        assert_eq!(columns, expected);
        assert_eq!(rows[1][1], Value::Null);
        assert_eq!(rows[1][2], Value::Json("[1]".to_owned()));
        assert_eq!(rows[2][3], Value::Integer(7));
    }

    #[test]
    fn only_the_table_on_the_screen_has_a_limited_number_of_columns() {
        let fields = (0..MAX_COLUMNS + 5).map(|index| (format!("f{index}"), Data::Null));
        let documents = Data::Array(vec![Data::Object(fields.collect())]);
        let content = Content::Documents(Arc::new(documents));
        for (limit, expected) in [(MAX_COLUMNS, MAX_COLUMNS), (usize::MAX, MAX_COLUMNS + 5)] {
            let (columns, rows) = content.table(limit).unwrap();
            assert_eq!((columns.len(), rows[0].len()), (expected, expected));
        }
    }

    #[test]
    fn a_result_has_the_words_of_its_product() {
        let documents = Content::Documents(Arc::new(Data::Array(documents("[{a: 1}, {a: 2}]"))));
        let value = Content::Value(Arc::new(Data::integer(1)));
        for (store, count, title) in [
            (StoreKind::DynamoDb, "2 items", "Items"),
            (StoreKind::MongoDb, "2 documents", "Documents"),
            (StoreKind::Search, "2 documents", "Documents"),
        ] {
            let words = words_of(store);
            assert_eq!(documents.count_text(words).as_deref(), Some(count));
            assert_eq!(documents.title(words), title);
            assert_eq!(
                (value.count_text(words), value.title(words)),
                (None, "Value")
            );
        }
    }

    #[test]
    fn the_values_select_the_views() {
        let one = |value: Data| Content::Rows {
            columns: ["n".to_owned()].into(),
            rows: Arc::new(vec![vec![value]]),
        };
        assert_eq!(one(Data::integer(1)).views(), [View::Tree, View::Table]);
        let text = Content::Value(Arc::new(Data::text("a\nb")));
        assert_eq!(text.views(), [View::Text]);
        let empty = Content::Rows {
            columns: ["n".to_owned()].into(),
            rows: Arc::default(),
        };
        assert_eq!(empty.views(), [View::Table]);
    }
}
