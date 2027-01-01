//! The messages about the commands of an editor.

use std::time::Duration;

use gpui_kit::{
    AnyElement, App, Entity, Hsla, InteractiveElement as _, IntoElement as _, ParentElement as _,
    SharedString, Styled as _, Window,
    component::{
        ActiveTheme as _, Icon, Sizable as _, StyledExt as _,
        button::Button,
        h_flex,
        highlighter::{Diagnostic, DiagnosticSeverity},
        input::{EditorState, RopeExt as _},
        v_flex,
    },
    div,
    prelude::FluentBuilder as _,
};
use yorozu_core::{Error, Notice, ServerError};

use crate::{
    assets::IconName,
    format,
    theme::{BODY, CAPTION},
    ui::elements::{caption, code, readable},
};

/// The part of a statement that identifies it in the list.
const EXCERPT_LENGTH: usize = 120;

/// The importance of a message.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::ui) enum Tone {
    Good,
    Plain,
    Warning,
    Bad,
}

/// A line in the list of the messages.
#[derive(Clone, Debug)]
pub(in crate::ui) struct LogLine {
    pub tone: Tone,
    pub title: SharedString,
    /// The statement, or more information about the title.
    pub detail: SharedString,
    pub elapsed: Option<Duration>,
    /// The position of an error in the script, in bytes.
    pub position: Option<usize>,
    /// A long text in the font for code, such as a plan.
    pub text: Option<SharedString>,
}

impl LogLine {
    pub fn new(tone: Tone, title: impl Into<SharedString>) -> Self {
        Self {
            tone,
            title: title.into(),
            detail: SharedString::default(),
            elapsed: None,
            position: None,
            text: None,
        }
    }

    pub fn detail(mut self, detail: impl Into<SharedString>) -> Self {
        self.detail = detail.into();
        self
    }

    pub fn elapsed(mut self, elapsed: Duration) -> Self {
        self.elapsed = Some(elapsed);
        self
    }

    pub fn of_notice(notice: &Notice) -> Self {
        let tone = if notice.is_warning {
            Tone::Warning
        } else {
            Tone::Plain
        };
        Self::new(tone, notice.text.clone())
    }

    /// Describes an error. `start` is the position of the statement in the
    /// script. The line does not contain the statement, because it can have a password. The
    /// error has no password, although a server can repeat a part of the statement.
    pub fn of_error(error: &Error, statement: &str, start: usize) -> Self {
        let position = match error {
            Error::Server(error) => position(error, statement).map(|offset| start + offset),
            Error::Syntax(problem) => Some(start + problem.range.start),
            _ => None,
        };
        Self {
            position,
            ..Self::new(Tone::Bad, error.to_string())
        }
    }
}

/// Returns the byte of the statement at which the server found an error.
fn position(error: &ServerError, statement: &str) -> Option<usize> {
    if let Some(position) = error.position {
        let byte = statement.char_indices().nth(position);
        return Some(byte.map_or(statement.len(), |(byte, _)| byte));
    }
    // Without a line break, the line tells nothing.
    let line = error.line.filter(|_| statement.contains('\n'))?;
    let start = statement
        .split_inclusive('\n')
        .take(line)
        .map(str::len)
        .sum();
    Some(start)
}

/// Returns the beginning of a statement in one line. The screen shows it after the user
/// removed the statement from the editor, so the caller hides the passwords first.
pub(in crate::ui) fn excerpt(statement: &str) -> String {
    let mut excerpt = String::new();
    for word in statement.split_whitespace() {
        if excerpt.len() + word.len() > EXCERPT_LENGTH {
            excerpt.push('…');
            break;
        }
        if !excerpt.is_empty() {
            excerpt.push(' ');
        }
        excerpt.push_str(word);
    }
    excerpt
}

/// Shows a message. A button shows the position of an error in the editor.
pub(in crate::ui) fn render_line(
    index: usize,
    line: &LogLine,
    editor: &Entity<EditorState>,
    cx: &App,
) -> AnyElement {
    let (icon, color) = appearance(line.tone, cx);
    let theme = cx.theme();
    let place = line.position.map(|position| {
        let text = editor.read(cx).value();
        let before = text.get(..position.min(text.len())).unwrap_or_default();
        let row = before.matches('\n').count() + 1;
        let column = before.rsplit('\n').next().unwrap_or_default();
        let label = format!("Line {row}, column {}", column.chars().count() + 1);
        let editor = editor.clone();
        Button::new(("position", index))
            .outline()
            .xsmall()
            .label(label)
            .tooltip("Show the position in the editor")
            .on_click(move |_, window, cx| go_to(&editor, position, window, cx))
    });
    h_flex()
        .id(("line", index))
        .items_start()
        .gap_3()
        .px_4()
        .py_2()
        .border_b_1()
        .border_color(theme.border.opacity(0.5))
        .child(
            div()
                .flex_none()
                .pt_0p5()
                .child(Icon::new(icon).small().text_color(color)),
        )
        .child(
            v_flex()
                .flex_1()
                .min_w_0()
                .gap_0p5()
                .child(
                    div()
                        .text_size(BODY)
                        .font_medium()
                        .when(line.tone == Tone::Bad, |this| this.text_color(color))
                        .child(readable(line.title.clone())),
                )
                .when(!line.detail.is_empty(), |this| {
                    this.child(
                        code(line.detail.clone(), cx)
                            .text_size(CAPTION)
                            .text_color(theme.muted_foreground),
                    )
                })
                .children(
                    line.text
                        .clone()
                        .map(|text| div().pt_2().child(code(text, cx).text_size(BODY))),
                ),
        )
        .children(place)
        .children(
            line.elapsed
                .map(|elapsed| caption(format::duration(elapsed), cx).flex_none()),
        )
        .into_any_element()
}

fn appearance(tone: Tone, cx: &App) -> (IconName, Hsla) {
    let theme = cx.theme();
    match tone {
        Tone::Good => (IconName::CircleCheck, theme.green),
        Tone::Plain => (IconName::ChevronRight, theme.muted_foreground),
        Tone::Warning => (IconName::TriangleAlert, theme.yellow),
        Tone::Bad => (IconName::CircleAlert, theme.red),
    }
}

/// Underlines the part of the text that caused an error.
pub(in crate::ui) fn mark_problem(
    editor: &Entity<EditorState>,
    line: Option<&LogLine>,
    cx: &mut App,
) {
    editor.update(cx, |editor, cx| {
        let text = editor.text().clone();
        let Some(diagnostics) = editor.diagnostics_mut() else {
            return;
        };
        diagnostics.reset(&text);
        if let Some((line, start)) = line.and_then(|line| Some((line, line.position?))) {
            let start = start.min(text.len());
            let word = text
                .slice(start..)
                .chars()
                .take_while(|character| character.is_alphanumeric() || *character == '_')
                .map(char::len_utf8)
                .sum::<usize>();
            let end = (start + word.max(1)).min(text.len());
            let range = text.offset_to_position(start)..text.offset_to_position(end);
            diagnostics.push(
                Diagnostic::new(range, line.title.clone()).with_severity(DiagnosticSeverity::Error),
            );
        }
        cx.notify();
    });
}

/// Moves the cursor to an error.
fn go_to(editor: &Entity<EditorState>, position: usize, window: &mut Window, cx: &mut App) {
    editor.update(cx, |editor, cx| {
        let position = editor.text().offset_to_position(position);
        editor.set_cursor_position(position, window, cx);
        editor.focus(window, cx);
    });
}

#[cfg(test)]
mod tests {
    use yorozu_core::SyntaxProblem;

    use super::*;

    fn error(position: Option<usize>, line: Option<usize>) -> Error {
        Error::Server(ServerError {
            code: String::new(),
            message: "no".to_owned(),
            detail: None,
            position,
            line,
        })
    }

    #[test]
    fn an_error_has_a_position_in_the_script() {
        let at = |position, line, statement| {
            LogLine::of_error(&error(position, line), statement, 10).position
        };
        assert_eq!(at(Some(2), None, "あいう"), Some(16));
        assert_eq!(at(Some(9), None, "SELECT"), Some(16));
        assert_eq!(at(None, Some(1), "SELECT 1,\nx"), Some(20));
        assert_eq!(at(None, Some(0), "SELECT x"), None);
        assert_eq!(at(None, None, "SELECT x"), None);

        let problem = SyntaxProblem {
            message: "no".to_owned(),
            range: 3..4,
        };
        let line = LogLine::of_error(&Error::Syntax(problem), "db.x", 10);
        assert_eq!(line.position, Some(13));
    }

    #[test]
    fn an_excerpt_has_one_line() {
        assert_eq!(excerpt("SELECT 1,\n    2"), "SELECT 1, 2");
        assert!(excerpt(&"word ".repeat(100)).ends_with("word…"));
    }
}
