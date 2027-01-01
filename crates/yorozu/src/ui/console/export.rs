//! Writes the result of a console to a file.

use std::{
    io::{BufWriter, Write},
    path::{Path, PathBuf},
    sync::Arc,
};

use gpui_kit::{
    AppContext as _, Context, FocusHandle, IntoElement, ParentElement as _, Render, SharedString,
    Styled as _, Text, Window,
    component::{
        Disableable as _, WindowExt as _,
        alert::AlertVariant,
        button::{Button, ButtonVariants as _},
        dialog::DialogEntrance,
        form::Field,
        h_flex, v_flex,
    },
    prelude::FluentBuilder as _,
    px,
};
use yorozu_core::{Data, Error, StoreKind, flush};

use super::{
    ConsoleTab,
    answers::{Answer, Content, View},
};
use crate::{
    assets::IconName,
    ui::{
        dialogs::{Explanation, choice, form},
        documents::json,
        elements::{boxed_alert, readable},
        exchange::export::{self, Insert, Request, Source},
        notices,
    },
};

const WIDTH: f32 = 480.;
/// The start of the name of an unfinished file.
const PREFIX: &str = ".yorozu-";
/// The permissions of a new file. The system removes the ones that the user does not want.
#[cfg(unix)]
const PERMISSIONS: u32 = 0o666;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum FileKind {
    /// One JSON value.
    Json,
    /// One JSON value in each line.
    Lines,
    Text,
}

impl FileKind {
    fn label(self) -> &'static str {
        match self {
            Self::Json => "JSON",
            Self::Lines => "NDJSON",
            Self::Text => "Text",
        }
    }

    fn extension(self) -> &'static str {
        match self {
            Self::Json => "json",
            Self::Lines => "ndjson",
            Self::Text => "txt",
        }
    }

    fn explanation(self, store: StoreKind) -> &'static str {
        match (self, store) {
            (Self::Json, StoreKind::MongoDb) => {
                "One value. The types of MongoDB have the names of Extended JSON, such as $oid."
            }
            (Self::Lines, StoreKind::MongoDb) => {
                "One document in each line. The types of MongoDB have the names of Extended JSON, \
                 such as $oid."
            }
            (Self::Json, StoreKind::Search) => "One value, as the server returned it.",
            (Self::Lines, StoreKind::Search) => "One value in each line.",
            (Self::Json, _) => "One value. Types without a form in JSON, such as dates, are texts.",
            (Self::Lines, _) => {
                "One value in each line. Types without a form in JSON, such as dates, are texts."
            }
            (Self::Text, _) => "The text without a change.",
        }
    }
}

/// The dialog that asks for the format and the file.
struct Export {
    value: Arc<Data>,
    store: StoreKind,
    explanation: SharedString,
    kinds: &'static [FileKind],
    kind: FileKind,
    is_running: bool,
    problem: Option<SharedString>,
    focus: FocusHandle,
}

impl ConsoleTab {
    /// Writes the selected result to a file. The visible view selects the format: a table
    /// becomes a table, and a tree becomes JSON.
    pub fn export(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (Some(answer), Some(store)) = (self.answer(), self.kind(cx)) else {
            let help = "Run a command that returns values, and select its result.";
            notices::inform("There is no result to export", help, window, cx);
            return;
        };
        let explanation = explanation(answer);
        if let Some((columns, rows)) = answer.table(cx) {
            let request = Request {
                name: "result".to_owned(),
                explanation,
                insert: Insert::No,
                source: Source::Rows(columns, rows),
            };
            return export::open(request, window, cx);
        }
        let kinds: &[FileKind] = match (&answer.content, answer.view) {
            (_, View::Text) => &[FileKind::Text],
            (Content::Documents(_), _) => &[FileKind::Json, FileKind::Lines],
            _ => &[FileKind::Json],
        };
        let Some(value) = answer.content.value() else {
            return;
        };
        open(
            Export {
                value,
                store,
                explanation,
                kinds,
                kind: kinds[0],
                is_running: false,
                problem: None,
                focus: cx.focus_handle(),
            },
            window,
            cx,
        );
    }
}

/// Explains what the file contains.
fn explanation(answer: &Answer) -> SharedString {
    let content = match (answer.view, answer.content.count_text(answer.words)) {
        (View::Graph | View::Elements, _) => "The nodes and the relationships of the graph.".into(),
        (_, Some(count)) if !matches!(answer.content, Content::Plan(_)) => {
            format!("The {count} of the result.")
        }
        (_, Some(_)) => "The plan of the command.".into(),
        (_, None) => "The value of the result.".to_owned(),
    };
    match answer.limit {
        Some(_) => {
            format!("{content} The database has more. Raise the limit to export them.").into()
        }
        None => content.into(),
    }
}

fn open(export: Export, window: &mut Window, cx: &mut Context<ConsoleTab>) {
    let export = cx.new(|_| export);
    let first = export.read(cx).focus.clone();
    window.open_dialog(cx, move |dialog, _, _| {
        dialog
            .title("Export")
            .w(px(WIDTH))
            .entrance(DialogEntrance::FadeSlide)
            .overlay_closable(false)
            // The library calls this for the Return key while no button has the focus.
            .on_ok(|_, _, _| false)
            .child(export.clone())
    });
    first.focus(window, cx);
}

/// Writes a value. A file with the same name stays as it is until the new file is complete.
fn write(value: &Data, kind: FileKind, store: StoreKind, path: &Path) -> Result<(), Error> {
    let failed = |reason: std::io::Error| Error::File {
        path: path.to_owned(),
        reason: reason.to_string(),
    };
    let mut builder = tempfile::Builder::new();
    builder.prefix(PREFIX);
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        builder.permissions(std::fs::Permissions::from_mode(PERMISSIONS));
    }
    let folder = path.parent().unwrap_or(Path::new("."));
    let file = builder.tempfile_in(folder).map_err(failed)?;
    write_to(BufWriter::new(&file), value, kind, store).map_err(failed)?;
    flush(file.as_file()).map_err(failed)?;
    file.persist(path).map_err(|error| failed(error.error))?;
    Ok(())
}

fn write_to(
    mut output: impl Write,
    value: &Data,
    kind: FileKind,
    store: StoreKind,
) -> std::io::Result<()> {
    match (kind, value) {
        (FileKind::Text, Data::Text(text)) => output.write_all(text.as_bytes())?,
        (FileKind::Json, Data::Array(values)) if !values.is_empty() => {
            // A line for each value keeps the differences between two files small.
            for (index, value) in values.iter().enumerate() {
                let start = if index == 0 { "[\n" } else { ",\n" };
                write!(output, "{start}  {}", json::write(value, store))?;
            }
            output.write_all(b"\n]\n")?;
        }
        (FileKind::Lines, Data::Array(values)) => {
            for value in values {
                writeln!(output, "{}", json::write(value, store))?;
            }
        }
        (_, value) => writeln!(output, "{}", json::write(value, store))?,
    }
    output.flush()
}

impl Export {
    fn select_file(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        // The panel ignores a folder that does not exist.
        let folder = std::env::home_dir().unwrap_or_default().join("Downloads");
        let name = format!("result.{}", self.kind.extension());
        let selection = cx.prompt_for_new_path(&folder, Some(&name));
        cx.spawn_in(window, async move |this, cx| {
            if let Ok(Ok(Some(path))) = selection.await {
                let _ = this.update_in(cx, |this, window, cx| this.start(path, window, cx));
            }
        })
        .detach();
    }

    fn start(&mut self, path: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        self.is_running = true;
        self.problem = None;
        let writing = cx.background_spawn({
            let (value, kind, store) = (self.value.clone(), self.kind, self.store);
            let path = path.clone();
            async move { write(&value, kind, store, &path) }
        });
        cx.spawn_in(window, async move |this, cx| {
            let result = writing.await;
            let _ = this.update_in(cx, |this, window, cx| {
                this.is_running = false;
                match result {
                    Ok(()) => {
                        window.close_dialog(cx);
                        let name = path.file_name().unwrap_or_default().to_string_lossy();
                        let title = format!("Wrote the result to {name}");
                        let show =
                            move |_: &mut Window, cx: &mut gpui_kit::App| cx.reveal_path(&path);
                        notices::offer(title, "Show in Finder", show, window, cx);
                    }
                    Err(error) => this.problem = Some(error.to_string().into()),
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }
}

impl Render for Export {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let position = self.kinds.iter().position(|kind| *kind == self.kind);
        let kinds = self.kinds;
        let formats = (kinds.len() > 1).then(|| {
            choice(
                "format",
                "Format",
                kinds.iter().map(|kind| kind.label()),
                position,
                cx.listener(move |this, index: &usize, _, cx| {
                    this.kind = kinds[*index];
                    cx.notify();
                }),
            )
        });
        let problem = self.problem.clone();
        let has_choice = formats.is_some();
        let explanation = self.kind.explanation(self.store);
        v_flex()
            .gap_4()
            .child(Explanation(self.explanation.clone()))
            .child(
                form().child(
                    Field::new()
                        // The choice has the same name for VoiceOver.
                        .label_fn(move |_, _| match has_choice {
                            true => Text::new_inaccessible("Format".into()),
                            false => readable("Format"),
                        })
                        .children(formats)
                        .description_fn(move |_, _| readable(explanation)),
                ),
            )
            .when_some(problem, |this, problem| {
                let icon = IconName::CircleAlert;
                this.child(boxed_alert("failure", icon, AlertVariant::Error, problem))
            })
            .child(
                h_flex()
                    .justify_end()
                    .gap_2()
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
                            .disabled(self.is_running)
                            .on_click(
                                cx.listener(|this, _, window, cx| this.select_file(window, cx)),
                            ),
                    ),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn written(text: &str, kind: FileKind) -> String {
        let value = Data::parse(text).unwrap();
        let mut output = Vec::new();
        write_to(&mut output, &value, kind, StoreKind::MongoDb).unwrap();
        String::from_utf8(output).unwrap()
    }

    #[test]
    fn documents_become_json_or_lines() {
        let text = r#"[{_id: ObjectId("67"), a: 1}, {a: "あ\n"}]"#;
        let json = written(text, FileKind::Json);
        let values: serde_json::Value = serde_json::from_str(&json).unwrap();
        assert_eq!(values[0]["_id"]["$oid"], "67");
        assert_eq!(values[1]["a"], "あ\n");
        let lines = written(text, FileKind::Lines);
        let lines: Vec<_> = lines.lines().collect();
        assert_eq!(lines.len(), 2);
        for line in lines {
            serde_json::from_str::<serde_json::Value>(line).unwrap();
        }
        assert_eq!(written("[]", FileKind::Json), "[]\n");
        assert_eq!(written("[]", FileKind::Lines), "");
        assert_eq!(written(r#""a\nb""#, FileKind::Text), "a\nb");
    }

    #[test]
    fn a_failed_export_keeps_the_old_file() {
        let folder = tempfile::tempdir().unwrap();
        let file = folder.path().join("result.json");
        write(&Data::integer(1), FileKind::Json, StoreKind::Redis, &file).unwrap();
        assert_eq!(std::fs::read_to_string(&file).unwrap(), "1\n");
        let missing = folder.path().join("missing/result.json");
        let result = write(&Data::Null, FileKind::Json, StoreKind::Redis, &missing);
        assert!(matches!(result, Err(Error::File { .. })));
        assert_eq!(std::fs::read_dir(folder.path()).unwrap().count(), 1);
    }
}
