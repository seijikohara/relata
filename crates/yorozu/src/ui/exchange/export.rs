//! The dialog that writes rows into a file.

use std::{
    path::{Path, PathBuf},
    sync::Arc,
};

use gpui_kit::{
    AppContext as _, Context, Entity, FocusHandle, Focusable, IntoElement, ParentElement as _,
    Render, SharedString, Styled as _, Window,
    component::{
        ActiveTheme as _, Sizable as _, WindowExt as _,
        button::{Button, ButtonVariants as _},
        dialog::DialogEntrance,
        form::Field,
        h_flex,
        input::{Input, InputState},
        spinner::Spinner,
        tab::{Tab, TabBar},
        v_flex,
    },
    div,
    prelude::FluentBuilder as _,
    px,
};
use yorozu_core::{
    Column, Connection, Control, Engine, Error, Format, InsertTarget, Row, Session, Statement,
    TableName, TableQuery, TableStructure, export_rows,
};

use crate::{
    format,
    theme::BODY,
    ui::{
        dialogs::{Explanation, form, input_field},
        notices,
    },
};

const WIDTH: f32 = 480.;

/// The rows for the file.
#[derive(Clone)]
pub enum Source {
    /// All rows of a table that meet the conditions.
    Table {
        connection: Arc<Connection>,
        table: Arc<TableStructure>,
        query: TableQuery,
    },
    /// The complete result of a statement. The database runs the statement again.
    Statement(Arc<Session>, Statement),
    /// Rows that the app has already.
    Rows(Vec<Column>, Vec<Row>),
}

/// The table of the INSERT statements.
#[derive(Clone)]
pub enum Insert {
    /// The rows do not belong to a table.
    No,
    Table(InsertTarget),
    /// The user enters the name of the table. The text is the schema.
    Named(Engine, String),
}

/// What the dialog writes.
#[derive(Clone)]
pub struct Request {
    /// The name of the file without an extension.
    pub name: String,
    /// Explains which rows the file contains.
    pub explanation: SharedString,
    pub insert: Insert,
    pub source: Source,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    Csv,
    Tsv,
    Json,
    Markdown,
    Insert,
}

impl Kind {
    const ALL: [Self; 5] = [
        Self::Csv,
        Self::Tsv,
        Self::Json,
        Self::Markdown,
        Self::Insert,
    ];

    fn label(self) -> &'static str {
        match self {
            Self::Csv => "CSV",
            Self::Tsv => "TSV",
            Self::Json => "JSON",
            Self::Markdown => "Markdown",
            Self::Insert => "INSERT",
        }
    }

    fn extension(self) -> &'static str {
        match self {
            Self::Csv => "csv",
            Self::Tsv => "tsv",
            Self::Json => "json",
            Self::Markdown => "md",
            Self::Insert => "sql",
        }
    }

    fn explanation(self) -> &'static str {
        match self {
            Self::Csv => "NULL is nothing between two commas. An empty text is \"\".",
            Self::Tsv => "NULL is nothing between two tabs. An empty text is \"\".",
            Self::Json => "An array with an object for each row.",
            Self::Markdown => "A table for a document or a pull request.",
            Self::Insert => "SQL statements that add the rows to a table.",
        }
    }
}

enum State {
    Idle,
    Running { control: Control, count: u64 },
    Failed(SharedString),
}

struct Export {
    request: Request,
    kinds: Vec<Kind>,
    kind: Kind,
    /// The name of the table for the INSERT statements.
    table: Entity<InputState>,
    focus: FocusHandle,
    state: State,
}

/// Asks for the format and the file.
pub fn open<T: 'static>(request: Request, window: &mut Window, cx: &mut Context<T>) {
    let table = cx.new(|cx| InputState::new(window, cx).default_value(request.name.clone()));
    let has_insert = !matches!(request.insert, Insert::No);
    let export = cx.new(|cx| Export {
        request,
        kinds: Kind::ALL
            .into_iter()
            .filter(|kind| *kind != Kind::Insert || has_insert)
            .collect(),
        kind: Kind::Csv,
        table,
        focus: cx.focus_handle(),
        state: State::Idle,
    });
    let first = export.focus_handle(cx);
    window.open_dialog(cx, move |dialog, _, _| {
        dialog
            .title("Export")
            .w(px(WIDTH))
            .entrance(DialogEntrance::FadeSlide)
            .overlay_closable(false)
            // The library calls this for the Return key while no button has the
            // focus.
            .on_ok(|_, _, _| false)
            .child(export.clone())
    });
    first.focus(window, cx);
}

/// Writes the file. The function blocks.
fn write(
    source: &Source,
    format: &Format,
    path: &Path,
    control: &Control,
    on_progress: &mut dyn FnMut(u64),
) -> Result<u64, Error> {
    match source {
        // The tab can read rows during the export, so the export has its own
        // session.
        Source::Table {
            connection,
            table,
            query,
        } => connection.open_session(control)?.export_table(
            table,
            query,
            format,
            path,
            control,
            on_progress,
        ),
        Source::Statement(session, statement) => {
            session.export(statement, format, path, control, on_progress)
        }
        Source::Rows(columns, rows) => export_rows(columns, rows, format, path),
    }
}

impl Focusable for Export {
    fn focus_handle(&self, _: &gpui_kit::App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Export {
    fn format(&self, cx: &gpui_kit::App) -> Format {
        match self.kind {
            Kind::Csv => Format::Csv,
            Kind::Tsv => Format::Tsv,
            Kind::Json => Format::Json,
            Kind::Markdown => Format::Markdown,
            Kind::Insert => Format::Insert(match &self.request.insert {
                Insert::Table(target) => target.clone(),
                Insert::Named(engine, schema) => InsertTarget::new(
                    *engine,
                    TableName {
                        schema: schema.clone(),
                        name: self.table.read(cx).value().trim().to_owned(),
                    },
                ),
                Insert::No => unreachable!("the dialog does not offer the format"),
            }),
        }
    }

    fn select_file(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        // The panel ignores a folder that does not exist.
        let folder = std::env::home_dir().unwrap_or_default().join("Downloads");
        let name = format!("{}.{}", self.request.name, self.kind.extension());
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
        let (source, format, target) = (self.request.source.clone(), self.format(cx), path.clone());
        super::follow(
            move |on_progress| write(&source, &format, &target, &control, on_progress),
            window,
            cx,
            |this, finished| {
                if let State::Running { count, .. } = &mut this.state {
                    *count = finished;
                }
            },
            move |this, result, window, cx| match result {
                Ok(count) => {
                    window.close_dialog(cx);
                    let name = path.file_name().unwrap_or_default().to_string_lossy();
                    let title = format!("Wrote {} to {name}", format::count(count as usize, "row"));
                    let show = move |_: &mut Window, cx: &mut gpui_kit::App| cx.reveal_path(&path);
                    notices::offer(title, "Show in Finder", show, window, cx);
                }
                Err(Error::Canceled) => this.state = State::Idle,
                Err(error) => this.state = State::Failed(error.to_string().into()),
            },
        );
        cx.notify();
    }

    fn render_buttons(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let buttons = h_flex().justify_end().gap_2();
        if let State::Running { control, count } = &self.state {
            let control = control.clone();
            return buttons
                .child(Spinner::new().small())
                .child(
                    div()
                        .flex_1()
                        .text_size(BODY)
                        .child(format!("{} written", format::count(*count as usize, "row"))),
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
            .child(
                Button::new("export-file")
                    .primary()
                    .track_focus(&self.focus)
                    .label("Choose a file…")
                    .on_click(cx.listener(|this, _, window, cx| this.select_file(window, cx))),
            )
    }
}

impl Render for Export {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let position = self.kinds.iter().position(|kind| *kind == self.kind);
        let needs_name =
            self.kind == Kind::Insert && matches!(self.request.insert, Insert::Named(..));
        let formats = TabBar::new("format")
            .segmented()
            .small()
            .selected_index(position.unwrap_or_default())
            .on_click(cx.listener(|this, index: &usize, _, cx| {
                this.kind = this.kinds[*index];
                cx.notify();
            }))
            .children(self.kinds.iter().map(|kind| Tab::new().label(kind.label())));
        v_flex()
            .gap_4()
            .child(Explanation(self.request.explanation.clone()))
            .child(
                form()
                    .child(
                        Field::new()
                            .label("Format")
                            .child(formats)
                            .description(self.kind.explanation()),
                    )
                    .child(
                        input_field("Name of the table", Input::new(&self.table))
                            .visible(needs_name),
                    ),
            )
            .when_some(
                match &self.state {
                    State::Failed(problem) => Some(problem.clone()),
                    _ => None,
                },
                |this, problem| {
                    this.child(
                        div()
                            .text_size(BODY)
                            .text_color(cx.theme().red)
                            .child(problem),
                    )
                },
            )
            .child(self.render_buttons(cx))
    }
}

impl Drop for Export {
    fn drop(&mut self) {
        // The Escape key closes the dialog during the work too.
        if let State::Running { control, .. } = &self.state {
            control.cancel();
        }
    }
}
