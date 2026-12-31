//! An editor for the text of a value.

use std::ops::Range;

use gpui_kit::{
    App, AppContext as _, Context, Entity, EventEmitter, FocusHandle, Focusable,
    InteractiveElement as _, IntoElement, ParentElement as _, Render, SharedString, Styled as _,
    Subscription, Window,
    component::{
        ActiveTheme as _, Disableable as _, Icon, Sizable as _,
        button::{Button, ButtonVariants as _},
        h_flex,
        highlighter::{Diagnostic, DiagnosticSeverity},
        input::{Editor, EditorState, InputEvent, RopeExt as _},
        v_flex,
    },
    div,
};
use yorozu_core::Data;

use crate::{
    actions::{AcceptCell, CancelCell, LINES_CONTEXT},
    assets::IconName,
    theme::CAPTION,
    ui::elements::{NARROW_BAR_PADDING, command_bar},
};

/// The syntax of the values comes from JavaScript.
const LANGUAGE: &str = "javascript";

/// Something that the owner of the editor has to know.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DataEditorEvent {
    /// The text changed. [`DataEditor::value`] tells whether it is a value.
    Change,
    /// The user finished the text. The owner closes the editor, or calls
    /// [`DataEditor::reject`].
    Accept(Data),
    /// The user wants to close the editor without a change.
    Cancel,
}

/// The editor with its buttons. ⌘Return accepts the value, and Escape cancels.
///
/// The text of a node or of a relationship contains only its properties, so the user can
/// neither see nor change the other parts.
pub struct DataEditor {
    editor: Entity<EditorState>,
    /// The text without a change of the user.
    initial: SharedString,
    value: Result<Data, Problem>,
    _subscription: Subscription,
}

/// Explains why the user cannot accept the text.
struct Problem {
    message: SharedString,
    /// The part of the text with the problem, in bytes.
    range: Option<Range<usize>>,
}

impl EventEmitter<DataEditorEvent> for DataEditor {}

impl Focusable for DataEditor {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.editor.focus_handle(cx)
    }
}

fn parse(text: &str) -> Result<Data, Problem> {
    Data::parse(text).map_err(|problem| Problem {
        message: problem.message.into(),
        range: Some(visible_range(text, problem.range)),
    })
}

/// Returns the part of the text to underline. A problem at the end of the text has no
/// character, so the mark is below the last visible one.
fn visible_range(text: &str, range: Range<usize>) -> Range<usize> {
    if !range.is_empty() {
        return range;
    }
    let before = text.get(..range.start).unwrap_or(text).trim_end();
    let last = before.chars().next_back().map_or(0, char::len_utf8);
    before.len() - last..before.len()
}

impl DataEditor {
    /// Shows the text of a value.
    pub fn new(value: &Data, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let text = value.to_pretty_text();
        let editor = cx.new(|cx| {
            EditorState::new(window, cx)
                .language(LANGUAGE)
                .line_number(true)
                .auto_close(true)
                .default_value(text.clone())
        });
        let subscription = cx.subscribe(&editor, |this, _, event, cx| {
            if matches!(event, InputEvent::Change) {
                this.read_text(cx);
                cx.emit(DataEditorEvent::Change);
            }
        });
        Self {
            value: parse(&text),
            initial: editor.read(cx).value(),
            editor,
            _subscription: subscription,
        }
    }

    /// Replaces the text with the text of another value.
    pub fn set_value(&mut self, value: &Data, window: &mut Window, cx: &mut Context<Self>) {
        let text = value.to_pretty_text();
        self.editor
            .update(cx, |editor, cx| editor.set_value(text, window, cx));
        self.initial = self.editor.read(cx).value();
        self.read_text(cx);
    }

    /// Returns the value, or `None` while the user cannot accept the text.
    pub fn value(&self) -> Option<&Data> {
        self.value.as_ref().ok()
    }

    /// Explains why the user cannot accept the text.
    pub fn problem(&self) -> Option<&SharedString> {
        self.value.as_ref().err().map(|problem| &problem.message)
    }

    /// Returns whether the user changed the text.
    pub fn is_changed(&self, cx: &App) -> bool {
        self.editor.read(cx).value() != self.initial
    }

    /// Shows why the owner does not accept the value. The user has to change the text
    /// before the next attempt.
    pub fn reject(&mut self, reason: impl Into<SharedString>, cx: &mut Context<Self>) {
        self.value = Err(Problem {
            message: reason.into(),
            range: None,
        });
        cx.notify();
    }

    fn read_text(&mut self, cx: &mut Context<Self>) {
        self.value = parse(&self.editor.read(cx).value());
        self.mark_problem(cx);
        cx.notify();
    }

    /// Underlines the part of the text with the problem.
    fn mark_problem(&self, cx: &mut Context<Self>) {
        let problem = self.value.as_ref().err();
        let mark = problem.and_then(|problem| Some((problem.range.clone()?, &problem.message)));
        self.editor.update(cx, |editor, cx| {
            let text = editor.text().clone();
            let Some(diagnostics) = editor.diagnostics_mut() else {
                return;
            };
            diagnostics.reset(&text);
            if let Some((range, message)) = mark {
                let range =
                    text.offset_to_position(range.start)..text.offset_to_position(range.end);
                diagnostics.push(
                    Diagnostic::new(range, message.clone())
                        .with_severity(DiagnosticSeverity::Error),
                );
            }
            cx.notify();
        });
    }

    /// Sends the value to the owner, or moves the cursor to the problem.
    fn accept(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        match &self.value {
            Ok(value) => cx.emit(DataEditorEvent::Accept(value.clone())),
            Err(problem) => {
                if let Some(range) = problem.range.clone() {
                    self.go_to(range.start, window, cx);
                }
            }
        }
    }

    fn go_to(&self, offset: usize, window: &mut Window, cx: &mut Context<Self>) {
        self.editor.update(cx, |editor, cx| {
            let position = editor.text().offset_to_position(offset);
            editor.set_cursor_position(position, window, cx);
            editor.focus(window, cx);
        });
    }

    fn render_problem(&self, problem: &Problem, cx: &mut Context<Self>) -> impl IntoElement {
        let red = cx.theme().red;
        let start = problem.range.as_ref().map(|range| range.start);
        let link = start.map(|start| {
            let line = self.editor.read(cx).text().offset_to_position(start).line + 1;
            Button::new("show-problem")
                .link()
                .xsmall()
                .label(format!("Line {line}"))
                .tooltip("Move the cursor to the problem")
                .on_click(cx.listener(move |this, _, window, cx| this.go_to(start, window, cx)))
        });
        h_flex()
            .flex_1()
            .min_w_0()
            .gap_1p5()
            .text_size(CAPTION)
            .text_color(red)
            .child(Icon::new(IconName::CircleAlert).xsmall().flex_none())
            .child(div().min_w_0().child(problem.message.clone()))
            .children(link)
    }
}

impl Render for DataEditor {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let problem = self.value.as_ref().err();
        let problem = problem.map(|problem| self.render_problem(problem, cx).into_any_element());
        let is_ready = self.value.is_ok();
        v_flex()
            .size_full()
            .key_context(LINES_CONTEXT)
            .on_action(cx.listener(|this, _: &AcceptCell, window, cx| this.accept(window, cx)))
            .on_action(cx.listener(|_, _: &CancelCell, _, cx| cx.emit(DataEditorEvent::Cancel)))
            .child(
                div().flex_1().min_h_0().child(
                    Editor::new(&self.editor)
                        .h_full()
                        .appearance(false)
                        .aria_label("Value"),
                ),
            )
            .child(
                command_bar(
                    h_flex().children(problem),
                    h_flex()
                        .child(
                            Button::new("cancel-value")
                                .ghost()
                                .small()
                                .label("Cancel")
                                .tooltip_with_action(
                                    "Close the editor without a change",
                                    &CancelCell,
                                    Some(LINES_CONTEXT),
                                )
                                .on_click(
                                    cx.listener(|_, _, _, cx| cx.emit(DataEditorEvent::Cancel)),
                                ),
                        )
                        .child(
                            Button::new("accept-value")
                                .primary()
                                .small()
                                .label("Done")
                                .disabled(!is_ready)
                                .tooltip_with_action(
                                    "Accept the value",
                                    &AcceptCell,
                                    Some(LINES_CONTEXT),
                                )
                                .on_click(
                                    cx.listener(|this, _, window, cx| this.accept(window, cx)),
                                ),
                        ),
                )
                .px(NARROW_BAR_PADDING),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_problem_has_a_visible_part() {
        let marked = |text: &'static str| {
            let problem = parse(text).err().unwrap();
            &text[problem.range.unwrap()]
        };
        assert_eq!(marked("{a: open}"), "open");
        assert_eq!(marked("[1, 2"), "2");
        assert_eq!(marked("{a: \"京\",\n  \n"), ",");
        assert_eq!(marked(""), "");
    }
}
