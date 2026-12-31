//! The sheet that writes the documents into a file.

use std::{
    collections::HashSet,
    fs::File,
    io::{BufRead as _, BufReader, BufWriter, Seek as _, Write},
    path::{Path, PathBuf},
    sync::Arc,
};

use futures_channel::mpsc;
use futures_util::StreamExt as _;
use gpui_kit::{
    AppContext as _, Context, FocusHandle, IntoElement, ParentElement as _, Render, SharedString,
    Styled as _, Window,
    component::{
        ActiveTheme as _, Disableable as _, Sizable as _, WindowExt as _,
        button::{Button, ButtonVariants as _},
        dialog::DialogEntrance,
        h_flex,
        spinner::Spinner,
        switch::Switch,
        tab::{Tab, TabBar},
        v_flex,
    },
    div,
    prelude::FluentBuilder as _,
    px,
};
use tempfile::{Builder, NamedTempFile};
use yorozu_core::{
    Column, Control, Data, DataStore, DocumentQuery, Error, Exporter, Format, Kind, Mark, Place,
    StoreKind, Value, flush,
};

use super::{DocumentsTab, documents, json};
use crate::{
    format,
    theme::BODY,
    ui::{
        dialogs::{Explanation, hint, take_focus},
        notices,
    },
};

const WIDTH: f32 = 480.;
/// The number of documents that the app reads with one request.
const PAGE_SIZE: usize = 1_000;
/// The start of the name of an unfinished file.
const PREFIX: &str = ".yorozu-";
/// The part with the properties of a node or of a relationship.
const PROPERTIES: &str = "properties";
/// The start of the column for a property with the name of another column.
const PROPERTY_PREFIX: &str = "properties.";
const RELAXED: &str = "The file has relaxed Extended JSON. Usual numbers lose a part of their \
                       types, so a program can read a NumberLong as another type.";
const CANONICAL: &str = "The file has canonical Extended JSON. Each number has the name of its \
                         type, such as $numberInt.";
/// The permissions of a new file. The system removes the ones that the user does not want.
#[cfg(unix)]
const PERMISSIONS: u32 = 0o666;

/// The documents for the file.
#[derive(Clone)]
struct Source {
    store: Arc<DataStore>,
    place: Place,
    query: DocumentQuery,
    /// Whether JSON has the canonical form, which keeps the types of the numbers of MongoDB.
    is_canonical: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum FileKind {
    Json,
    Lines,
    Csv,
}

impl FileKind {
    const ALL: [Self; 3] = [Self::Json, Self::Lines, Self::Csv];

    fn label(self) -> &'static str {
        match self {
            Self::Json => "JSON",
            Self::Lines => "NDJSON",
            Self::Csv => "CSV",
        }
    }

    fn extension(self) -> &'static str {
        match self {
            Self::Json => "json",
            Self::Lines => "ndjson",
            Self::Csv => "csv",
        }
    }

    /// Returns whether JSON can keep the types of the numbers.
    fn has_canonical_form(self, store: StoreKind) -> bool {
        self != Self::Csv && store == StoreKind::MongoDb
    }

    fn explanation(self, store: StoreKind) -> &'static str {
        match (self, store) {
            (Self::Csv, StoreKind::Neo4j) => {
                "A column for each property. Lists are JSON. A missing property is empty. A \
                 property with the name of another column starts with “properties.”, such as \
                 properties.type."
            }
            (Self::Csv, _) => {
                "A column for each outer field. Lists and documents are JSON. A field without a \
                 value and null are both empty."
            }
            (Self::Json, StoreKind::MongoDb) => {
                "One array. The types of MongoDB have the names of Extended JSON, such as $oid."
            }
            (Self::Lines, StoreKind::MongoDb) => {
                "One document in each line. The types of MongoDB have the names of Extended JSON, \
                 such as $oid."
            }
            (Self::Json, StoreKind::Search) => {
                "One array. A document starts with _id. A document of an alias or of a data \
                 stream starts with _index."
            }
            (Self::Lines, StoreKind::Search) => {
                "One document in each line. A document starts with _id. A document of an alias or \
                 of a data stream starts with _index."
            }
            (Self::Json, _) => "One array. The types of Neo4j, such as dates, are texts.",
            (Self::Lines, _) => {
                "One object in each line. The types of Neo4j, such as dates, are texts."
            }
        }
    }
}

enum State {
    Idle,
    Running { control: Control, count: u64 },
    Failed(SharedString),
}

struct Export {
    source: Source,
    explanation: SharedString,
    /// The name of one document, such as "node".
    noun: &'static str,
    kind: FileKind,
    focus: FocusHandle,
    state: State,
}

fn file_error(path: &Path, reason: &std::io::Error) -> Error {
    Error::File {
        path: path.to_owned(),
        reason: reason.to_string(),
    }
}

/// Writes all documents of a query, and returns their number. The function blocks. A file with
/// the same name stays as it is until all documents are in the new file.
fn write(
    source: &Source,
    kind: FileKind,
    path: &Path,
    control: &Control,
    on_progress: &mut dyn FnMut(u64),
) -> Result<u64, Error> {
    let failed = |reason: std::io::Error| file_error(path, &reason);
    let folder = path.parent().unwrap_or(Path::new("."));
    let mut builder = Builder::new();
    builder.prefix(PREFIX);
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        builder.permissions(std::fs::Permissions::from_mode(PERMISSIONS));
    }
    let file = builder.tempfile_in(folder).map_err(failed)?;
    let count = match kind {
        FileKind::Csv => write_table(source, &file, path, control, on_progress)?,
        FileKind::Json | FileKind::Lines => {
            write_json(source, kind, &file, path, control, on_progress)?
        }
    };
    flush(file.as_file()).map_err(failed)?;
    if control.is_canceled() {
        return Err(Error::Canceled);
    }
    file.persist(path).map_err(|error| failed(error.error))?;
    Ok(count)
}

/// Reads all pages of a query.
fn read_all(
    source: &Source,
    control: &Control,
    on_progress: &mut dyn FnMut(u64),
    mut accept: impl FnMut(&Data) -> Result<(), Error>,
) -> Result<u64, Error> {
    let documents = documents(&source.store)?;
    let mut next: Option<Mark> = None;
    let mut count = 0;
    loop {
        let page = documents.page(&source.place, &source.query, next.as_ref(), control)?;
        for document in &page.documents {
            accept(&document.value)?;
        }
        count += page.documents.len() as u64;
        on_progress(count);
        if control.is_canceled() {
            return Err(Error::Canceled);
        }
        next = page.next;
        if next.is_none() {
            return Ok(count);
        }
    }
}

fn write_json(
    source: &Source,
    kind: FileKind,
    file: &NamedTempFile,
    path: &Path,
    control: &Control,
    on_progress: &mut dyn FnMut(u64),
) -> Result<u64, Error> {
    let failed = |reason: std::io::Error| file_error(path, &reason);
    let store = source.store.kind();
    let is_array = kind == FileKind::Json;
    let mut writer = BufWriter::new(file.as_file());
    let mut is_first = true;
    if is_array {
        writer.write_all(b"[").map_err(failed)?;
    }
    let count = read_all(source, control, on_progress, |document| {
        let line = if source.is_canonical {
            json::write(&json::canonical(document), store)
        } else {
            json::write(document, store)
        };
        let start = match (is_array, is_first) {
            (true, true) => "\n  ",
            (true, false) => ",\n  ",
            (false, _) => "",
        };
        let end = if is_array { "" } else { "\n" };
        is_first = false;
        write!(writer, "{start}{line}{end}").map_err(failed)
    })?;
    if is_array {
        let end = if is_first { "]\n" } else { "\n]\n" };
        writer.write_all(end.as_bytes()).map_err(failed)?;
    }
    writer.flush().map_err(failed)?;
    Ok(count)
}

/// Returns the outer fields of a document. The properties of a node are fields too. A property
/// with the name of a fixed part, such as `from`, gets the name `properties.from`.
fn outer_fields(document: &Data) -> Vec<(String, Data)> {
    let Data::Object(mut fields) = json::exported(document) else {
        return Vec::new();
    };
    if !matches!(document, Data::Node(_) | Data::Relationship(_)) {
        return fields;
    }
    let position = fields.iter().position(|(name, _)| name == PROPERTIES);
    let properties = position.map(|position| fields.remove(position).1);
    let fixed: HashSet<String> = fields.iter().map(|(name, _)| name.clone()).collect();
    if let Some(Data::Object(properties)) = properties {
        fields.extend(properties.into_iter().map(|(name, value)| {
            // A property can also have the longer name, so that one becomes even longer.
            let end = name.trim_start_matches(PROPERTY_PREFIX);
            if fixed.contains(end) {
                (format!("{PROPERTY_PREFIX}{name}"), value)
            } else {
                (name, value)
            }
        }));
    }
    fields
}

/// Returns the value for a cell of a CSV file.
fn cell(value: &Data, store: StoreKind) -> Value {
    match value {
        Data::Number(number) => Value::Decimal(number.clone()),
        Data::Array(_) | Data::Object(_) => Value::Json(json::write(value, store)),
        value => value.cell(),
    }
}

/// Writes a CSV file. The first line needs the fields of all documents, so the documents wait
/// in a second file.
fn write_table(
    source: &Source,
    file: &NamedTempFile,
    path: &Path,
    control: &Control,
    on_progress: &mut dyn FnMut(u64),
) -> Result<u64, Error> {
    let failed = |reason: std::io::Error| file_error(path, &reason);
    let folder = path.parent().unwrap_or(Path::new("."));
    // The system deletes a file without a name after the app closes it.
    let mut waiting: File = tempfile::tempfile_in(folder).map_err(failed)?;
    let mut names: Vec<String> = Vec::new();
    let mut known: HashSet<String> = HashSet::new();
    let mut writer = BufWriter::new(&waiting);
    let count = read_all(source, control, on_progress, |document| {
        let fields = outer_fields(document);
        for (name, _) in &fields {
            if !known.contains(name) {
                known.insert(name.clone());
                names.push(name.clone());
            }
        }
        writeln!(writer, "{}", Data::Object(fields).to_text()).map_err(failed)
    })?;
    writer.flush().map_err(failed)?;
    drop(writer);
    waiting.rewind().map_err(failed)?;

    let columns: Vec<Column> = names
        .iter()
        .map(|name| Column {
            name: name.clone(),
            type_name: String::new(),
            kind: Kind::Text,
        })
        .collect();
    let store = source.store.kind();
    let mut exporter =
        Exporter::new(&Format::Csv, &columns, BufWriter::new(file.as_file())).map_err(failed)?;
    for line in BufReader::new(waiting).lines() {
        if control.is_canceled() {
            return Err(Error::Canceled);
        }
        let document = Data::parse(&line.map_err(failed)?).map_err(Error::Syntax)?;
        let row = names.iter().map(|name| {
            document
                .get(name)
                .map_or(Value::Null, |value| cell(value, store))
        });
        exporter.write(&[row.collect()]).map_err(failed)?;
    }
    let mut writer = exporter.finish().map_err(failed)?;
    writer.flush().map_err(failed)?;
    Ok(count)
}

impl DocumentsTab {
    /// Asks for a file for all documents that meet the condition.
    pub fn export(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let query = self.content.query.clone().unwrap_or(DocumentQuery {
            filter: self.query.filter.clone(),
            sort: self.query.order.clone(),
            page_size: PAGE_SIZE,
        });
        let documents = format!("All {}s of {}", self.words.one, self.place.name());
        let documents = if query.filter.trim().is_empty() {
            documents
        } else {
            format!("{documents} that meet the condition")
        };
        let explanation = if self.pending.is_empty() {
            format!("{documents}, including those that the table did not load yet.")
        } else {
            format!("{documents}. The file does not contain the changes that you did not apply.")
        };
        let export = cx.new(|cx| Export {
            source: Source {
                store: self.store.clone(),
                place: self.place.clone(),
                query: DocumentQuery {
                    page_size: PAGE_SIZE,
                    ..query
                },
                is_canonical: false,
            },
            explanation: explanation.into(),
            noun: self.words.one,
            kind: FileKind::Json,
            focus: cx.focus_handle(),
            state: State::Idle,
        });
        let first = export.read(cx).focus.clone();
        window.open_dialog(cx, move |dialog, _, _| {
            dialog
                .title("Export")
                .w(px(WIDTH))
                .entrance(DialogEntrance::FadeSlide)
                .overlay_closable(false)
                // The library calls the function for the Return key while no button has the
                // focus.
                .on_ok(|_, _, _| false)
                .child(export.clone())
        });
        first.focus(window, cx);
    }
}

impl Export {
    fn select_file(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        // The panel ignores a folder that does not exist.
        let folder = std::env::home_dir().unwrap_or_default().join("Downloads");
        let name = format!("{}.{}", self.source.place.name(), self.kind.extension());
        let selection = cx.prompt_for_new_path(&folder, Some(&name));
        cx.spawn_in(window, async move |this, cx| {
            if let Ok(Ok(Some(path))) = selection.await {
                let _ = this.update_in(cx, |this, window, cx| this.start(path, window, cx));
            }
        })
        .detach();
    }

    fn start(&mut self, path: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        let control = Control::default();
        self.state = State::Running {
            control: control.clone(),
            count: 0,
        };
        let (source, kind, target) = (self.source.clone(), self.kind, path.clone());
        let (sender, mut progress) = mpsc::unbounded();
        let writing = cx.background_spawn(async move {
            write(&source, kind, &target, &control, &mut |count| {
                // Without a receiver, the sheet does not exist any more.
                let _ = sender.unbounded_send(count);
            })
        });
        cx.spawn_in(window, async move |this, cx| {
            while let Some(finished) = progress.next().await {
                let _ = this.update(cx, |this, cx| {
                    if let State::Running { count, .. } = &mut this.state {
                        *count = finished;
                    }
                    cx.notify();
                });
            }
            let result = writing.await;
            let _ = this.update_in(cx, |this, window, cx| {
                this.finish(result, path, window, cx);
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn finish(
        &mut self,
        result: Result<u64, Error>,
        path: PathBuf,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match result {
            Ok(count) => {
                window.close_dialog(cx);
                let name = path.file_name().unwrap_or_default().to_string_lossy();
                let count = format::count(count as usize, self.noun);
                let title = format!("Wrote {count} to {name}");
                let show = move |_: &mut Window, cx: &mut gpui_kit::App| cx.reveal_path(&path);
                notices::offer(title, "Show in Finder", show, window, cx);
            }
            Err(Error::Canceled) => self.state = State::Idle,
            Err(error) => self.state = State::Failed(error.to_string().into()),
        }
    }

    fn render_buttons(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let buttons = h_flex().justify_end().gap_2();
        if let State::Running { control, count } = &self.state {
            let control = control.clone();
            let count = format::count(*count as usize, self.noun);
            return buttons
                .child(Spinner::new().small())
                .child(
                    div()
                        .flex_1()
                        .text_size(BODY)
                        .child(format!("{count} read")),
                )
                .child(
                    Button::new("stop-export")
                        .outline()
                        .label("Stop")
                        .on_click(move |_, _, _| control.cancel()),
                );
        }
        buttons
            .child(
                Button::new("cancel-export")
                    .outline()
                    .label("Cancel")
                    .on_click(|_, window, cx| window.close_dialog(cx)),
            )
            .child(take_focus(
                Button::new("export-file")
                    .primary()
                    .label("Choose a file…")
                    .on_click(cx.listener(|this, _, window, cx| this.select_file(window, cx))),
                &self.focus,
            ))
    }
}

impl Render for Export {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let position = FileKind::ALL.iter().position(|kind| *kind == self.kind);
        let is_running = matches!(self.state, State::Running { .. });
        let store = self.source.store.kind();
        let is_canonical = self.source.is_canonical;
        let types = self.kind.has_canonical_form(store).then(|| {
            let effect = if is_canonical { CANONICAL } else { RELAXED };
            let keep_types = Switch::new("keep-types")
                .small()
                .label("Keep the types of the numbers")
                .checked(is_canonical)
                .disabled(is_running)
                .on_click(cx.listener(|this, checked: &bool, _, cx| {
                    this.source.is_canonical = *checked;
                    cx.notify();
                }));
            v_flex().gap_1().child(keep_types).child(hint(effect, cx))
        });
        let problem = match &self.state {
            State::Failed(problem) => Some(problem.clone()),
            _ => None,
        };
        v_flex()
            .gap_4()
            .child(Explanation(self.explanation.clone()))
            .child(
                v_flex()
                    .items_start()
                    .gap_2()
                    .child(
                        TabBar::new("format")
                            .segmented()
                            .small()
                            .selected_index(position.unwrap_or_default())
                            .when(!is_running, |this| {
                                this.on_click(cx.listener(|this, index: &usize, _, cx| {
                                    this.kind = FileKind::ALL[*index];
                                    cx.notify();
                                }))
                            })
                            .children(FileKind::ALL.map(|kind| Tab::new().label(kind.label()))),
                    )
                    .child(hint(self.kind.explanation(store), cx))
                    .children(types),
            )
            .children(problem.map(|problem| {
                div()
                    .text_size(BODY)
                    .text_color(cx.theme().red)
                    .child(problem)
            }))
            .child(self.render_buttons(cx))
    }
}

impl Drop for Export {
    fn drop(&mut self) {
        // The Escape key closes the sheet during the work too.
        if let State::Running { control, .. } = &self.state {
            control.cancel();
        }
    }
}

#[cfg(test)]
mod tests {
    use yorozu_core::{Node, Relationship};

    use super::*;

    #[test]
    fn the_properties_of_a_node_have_columns() {
        let node = Data::Node(Box::new(Node {
            id: "4:a:1".to_owned(),
            labels: vec!["Customer".to_owned()],
            properties: vec![("name".to_owned(), Data::text("Mina"))],
        }));
        let names: Vec<String> = outer_fields(&node)
            .into_iter()
            .map(|(name, _)| name)
            .collect();
        assert_eq!(names, ["elementId", "labels", "name"]);
    }

    #[test]
    fn a_property_with_the_name_of_a_fixed_part_has_its_own_column() {
        let property = |name: &str| (name.to_owned(), Data::text("mine"));
        let node = Data::Node(Box::new(Node {
            id: "4:a:1".to_owned(),
            labels: vec!["Customer".to_owned()],
            properties: ["labels", "elementId", "from", "properties.labels"]
                .map(property)
                .to_vec(),
        }));
        let relationship = Data::Relationship(Box::new(Relationship {
            id: "5:a:1".to_owned(),
            kind: "BOUGHT".to_owned(),
            start: "4:a:1".to_owned(),
            end: "4:a:2".to_owned(),
            properties: ["from", "to", "type", "elementId", "labels"]
                .map(property)
                .to_vec(),
        }));
        let columns = |document: &Data| {
            let fields = outer_fields(document).into_iter();
            fields.map(|(name, _)| name).collect::<Vec<_>>()
        };
        assert_eq!(
            columns(&node),
            [
                "elementId",
                "labels",
                "properties.labels",
                "properties.elementId",
                "from",
                "properties.properties.labels",
            ]
        );
        assert_eq!(
            columns(&relationship),
            [
                "elementId",
                "type",
                "from",
                "to",
                "properties.from",
                "properties.to",
                "properties.type",
                "properties.elementId",
                "labels",
            ]
        );
        let fields = Data::Object(outer_fields(&relationship));
        assert_eq!(fields.get("from"), Some(&Data::text("4:a:1")));
        assert_eq!(fields.get("properties.from"), Some(&Data::text("mine")));
    }

    #[test]
    fn a_cell_contains_json_for_a_list() {
        let list = Data::Array(vec![Data::typed("ObjectId", [Data::text("67")])]);
        assert_eq!(
            cell(&list, StoreKind::MongoDb),
            Value::Json(r#"[{"$oid": "67"}]"#.to_owned())
        );
        let id = Data::typed("ObjectId", [Data::text("67")]);
        assert_eq!(cell(&id, StoreKind::MongoDb), Value::Text("67".to_owned()));
    }
}
