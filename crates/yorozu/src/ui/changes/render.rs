//! The appearance of the sheet with the changes.

use gpui_kit::{
    AnyElement, App, Context, InteractiveElement as _, IntoElement, ParentElement as _, Render,
    Role, SharedString, StatefulInteractiveElement as _, Styled as _, TestSupportExt as _, Window,
    component::{
        ActiveTheme as _, Sizable as _, StyledExt as _,
        alert::AlertVariant,
        button::{Button, ButtonVariants as _},
        h_flex, v_flex,
    },
    div, list,
    prelude::FluentBuilder as _,
    px,
};
use yorozu_core::ChangeKind;

use super::{
    Conflict, Current, Description, Direction, End, FieldChange, Review, SHOWN_CHANGES, State,
    Subject, script,
};
use crate::{
    assets::IconName,
    format,
    theme::{BODY, CAPTION, pending_color},
    ui::{
        dialogs::{protection, review_height},
        elements::{
            alert, banner, button_caption, button_tag, caption, code_editor, copy, icon_button,
            readable,
        },
    },
};

const HEIGHT: f32 = 460.;
const LIST_WIDTH: f32 = 380.;
/// The number of parts that the list shows for each change.
const SHOWN_FIELDS: usize = 50;

const ATOMIC: &str = "The server applies all changes or none.";
const NOT_ATOMIC: &str =
    "The server applies the changes one after the other, and stops at the first failure.";
const UNDO: &str =
    "If Yorozu can restore the earlier content, it offers to undo the changes afterwards.";
const UNCLEAR: &str = "The server possibly has the changes. Close the sheet, and check the data. \
                       Then apply the changes again, or discard them.";
const UNCLEAR_UNDO: &str = "The server possibly has the earlier content again. Check the data \
                            before you undo the changes again.";
const NO_COMMANDS: &str = "The changes have no effect, so the server receives no command.";
/// The reason for the color of a change without a conflict. A message above the list contains
/// the error.
const REFUSED: &str = "The server refused the change.";
const STOPPED: &str = "The server stopped during the change.";

/// A part of a change with the present value after a conflict.
struct Line {
    field: FieldChange,
    now: Option<Now>,
}

/// The present value, or `None` if the server does not have the part.
struct Now(Option<String>);

impl Now {
    fn text(&self) -> String {
        match &self.0 {
            Some(value) => format!("The server has {value} now."),
            None => "The server does not have this part any more.".to_owned(),
        }
    }
}

/// Returns the parts of a change, and the other parts that another user changed.
fn lines(description: &Description, current: Option<&Current>) -> Vec<Line> {
    let mut values = match current {
        Some(Current::Values(values)) => values.clone(),
        _ => Vec::new(),
    };
    let fields = description.fields.iter().take(SHOWN_FIELDS);
    let mut lines: Vec<Line> = fields
        .map(|field| {
            let position = values.iter().position(|value| value.name == field.name);
            Line {
                field: field.clone(),
                now: position.map(|position| Now(values.remove(position).value)),
            }
        })
        .collect();
    lines.extend(values.into_iter().take(SHOWN_FIELDS).map(|value| Line {
        field: FieldChange {
            name: value.name,
            before: None,
            after: None,
        },
        now: Some(Now(value.value)),
    }));
    lines
}

/// Explains why there are no present values.
fn problem(conflict: &Conflict) -> Option<String> {
    match &conflict.current {
        Ok(Current::Values(_)) => None,
        Ok(Current::Missing) => Some("The server does not have it any more.".to_owned()),
        Err(reason) => Some(format!(
            "Yorozu could not read the present content: {reason}"
        )),
    }
}

fn kind_name(kind: ChangeKind) -> &'static str {
    match kind {
        ChangeKind::Insert => "Add",
        ChangeKind::Update => "Update",
        ChangeKind::Delete => "Delete",
    }
}

/// Returns the number of the parts that the list does not show.
fn hidden_parts(description: &Description) -> Option<String> {
    let hidden = description.fields.len().saturating_sub(SHOWN_FIELDS);
    (hidden > 0).then(|| format!("and {}", format::count(hidden, "more part")))
}

/// Describes a change for VoiceOver.
fn label(description: &Description, lines: &[Line], problem: Option<&str>) -> String {
    let mut label = format!("{} {}", kind_name(description.kind), description.title);
    for Line { field, now } in lines {
        label.push_str(&format!("\n{}", field.name));
        if let Some(before) = &field.before {
            label.push_str(&format!(", before: {before}"));
        }
        if let Some(after) = &field.after {
            label.push_str(&format!(", after: {after}"));
        }
        if let Some(now) = now {
            label.push_str(&format!(". {}", now.text()));
        }
    }
    for text in hidden_parts(description)
        .as_deref()
        .into_iter()
        .chain(problem)
    {
        label.push_str(&format!("\n{text}"));
    }
    label
}

/// Shows a sentence that VoiceOver reads when it appears.
fn status(id: &'static str, text: impl Into<SharedString>) -> impl IntoElement {
    let text = text.into();
    div()
        .id(id)
        .role(Role::Status)
        .aria_label(text.clone())
        .test_support()
        .min_w_0()
        .child(text)
}

fn render_line(line: &Line, cx: &App) -> AnyElement {
    let theme = cx.theme();
    let value = |sign: &'static str, color, text: &Option<String>| {
        text.clone().map(|text| {
            h_flex()
                .items_start()
                .gap_1p5()
                .child(div().flex_none().text_color(color).child(sign))
                .child(div().flex_1().min_w_0().child(text))
        })
    };
    v_flex()
        .text_size(CAPTION)
        .child(
            div()
                .text_color(theme.muted_foreground)
                .child(line.field.name.clone()),
        )
        .children(value("−", theme.red, &line.field.before))
        .children(value("+", theme.green, &line.field.after))
        .children(
            line.now
                .as_ref()
                .map(|now| div().text_color(theme.red).child(now.text())),
        )
        .into_any_element()
}

impl<S: Subject> Review<S> {
    fn render_change(&self, index: usize, description: &Description, cx: &App) -> AnyElement {
        let theme = cx.theme();
        let color = match description.kind {
            ChangeKind::Insert => theme.green,
            ChangeKind::Update => pending_color(cx),
            ChangeKind::Delete => theme.red,
        };
        let (conflict, refusal) = match &self.state {
            State::Failed(failure) => {
                let mut conflicts = failure.conflicts.iter();
                let conflict = conflicts.find(|conflict| conflict.position == index);
                let refusal = match failure.end {
                    End::Incomplete => STOPPED,
                    End::Refused | End::Unclear => REFUSED,
                };
                (
                    conflict,
                    (failure.position == Some(index)).then_some(refusal),
                )
            }
            _ => (None, None),
        };
        let current = conflict.and_then(|conflict| conflict.current.as_ref().ok());
        let problem = match conflict {
            Some(conflict) => problem(conflict),
            None => refusal.map(str::to_owned),
        };
        let lines = lines(description, current);
        v_flex()
            .id(("change", index))
            .role(Role::ListItem)
            .aria_label(label(description, &lines, problem.as_deref()))
            .aria_position_in_set(index + 1)
            .aria_size_of_set(self.request.changes.len())
            .test_support()
            .w_full()
            .gap_1()
            .px_3()
            .py_2()
            .border_b_1()
            .border_color(theme.border)
            .when(conflict.is_some() || refusal.is_some(), |this| {
                this.bg(theme.red.opacity(0.07))
            })
            .child(
                h_flex()
                    .gap_2()
                    .text_size(BODY)
                    .child(button_tag(kind_name(description.kind), color))
                    .child(
                        div()
                            .min_w_0()
                            .truncate()
                            .font_medium()
                            .child(description.title.clone()),
                    ),
            )
            .children(lines.iter().map(|line| render_line(line, cx)))
            .children(hidden_parts(description).map(|text| button_caption(text, cx)))
            .children(problem.map(|problem| {
                div()
                    .text_size(CAPTION)
                    .text_color(theme.red)
                    .child(problem)
            }))
            .into_any_element()
    }

    /// Draws a row of the list. The row after the last shown change counts the others.
    fn render_row(&self, index: usize, cx: &App) -> AnyElement {
        if let Some(description) = self.descriptions.get(index) {
            return self.render_change(index, description, cx);
        }
        let hidden = self.request.changes.len().saturating_sub(SHOWN_CHANGES);
        let count = format::count(hidden, "more change");
        caption(format!("and {count}"), cx).p_3().into_any_element()
    }

    fn render_list(&self, cx: &mut Context<Self>) -> AnyElement {
        let rows = cx.processor(|this, index, _: &mut Window, cx| this.render_row(index, cx));
        div()
            .id("changes")
            .role(Role::List)
            .aria_label("Changes")
            .test_support()
            .flex_none()
            .w(px(LIST_WIDTH))
            .h_full()
            .border_r_1()
            .border_color(cx.theme().border)
            .child(list(self.rows.clone(), rows).size_full())
            .into_any_element()
    }

    /// Shows the commands, and explains how the server performs them.
    fn render_commands(&self, cx: &mut Context<Self>) -> AnyElement {
        let commands = &self.plan.commands;
        let kind = self.request.store.kind();
        let mut explanations = vec![if self.plan.is_atomic {
            ATOMIC
        } else {
            NOT_ATOMIC
        }];
        if self.direction == Direction::Apply {
            explanations.push(UNDO);
        }
        let copy_all = cx.listener(move |this, _, window, cx| {
            let text = script(&this.plan.commands, kind);
            copy(text, "the commands", window, cx);
        });
        let notes = self.plan.notes.iter().enumerate();
        let notes: Vec<_> = notes
            .map(|(index, note)| {
                button_caption(note.clone(), cx)
                    .id(("plan-note", index))
                    .role(Role::Status)
                    .aria_label(note.clone())
                    .test_support()
            })
            .collect();
        let border = cx.theme().border;
        v_flex()
            .flex_1()
            .min_w_0()
            .h_full()
            .child(
                h_flex()
                    .flex_none()
                    .justify_between()
                    .pl_3()
                    .pr_2()
                    .pt_1()
                    .child(caption(format::count(commands.len(), "command"), cx))
                    .when(!commands.is_empty(), |this| {
                        let button =
                            icon_button("copy-commands", IconName::Copy, "Copy the commands");
                        this.child(button.on_click(copy_all))
                    }),
            )
            .child(if commands.is_empty() {
                div()
                    .flex_1()
                    .p_3()
                    .text_size(BODY)
                    .child(readable(NO_COMMANDS))
                    .into_any_element()
            } else {
                let editor = code_editor(&self.editor)
                    .readonly(true)
                    .appearance(false)
                    .aria_label("Commands");
                div().flex_1().min_h_0().child(editor).into_any_element()
            })
            .child(
                v_flex()
                    .flex_none()
                    .px_3()
                    .py_2()
                    .border_t_1()
                    .border_color(border)
                    .children(self.note.clone().map(|note| caption(note, cx)))
                    .children(notes)
                    .children(
                        explanations
                            .into_iter()
                            .enumerate()
                            .map(|(index, text)| caption(text, cx).id(("explanation", index))),
                    ),
            )
            .into_any_element()
    }

    /// Returns the states that the user has to know before the next attempt.
    fn render_banners(&self, is_protected: bool, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let mut banners = Vec::new();
        if let State::Failed(failure) = &self.state {
            let failed = alert(
                "failure",
                IconName::CircleAlert,
                AlertVariant::Error,
                failure.message.clone(),
            );
            banners.push(failed.into_any_element());
            if failure.end == End::Unclear {
                let text = match self.direction {
                    Direction::Apply => UNCLEAR,
                    Direction::Undo => UNCLEAR_UNDO,
                };
                let unclear = alert(
                    "unclear-end",
                    IconName::TriangleAlert,
                    AlertVariant::Warning,
                    text,
                );
                banners.push(unclear.into_any_element());
            }
            if self.applied > 0 || self.has_part {
                banners.push(self.render_progress(cx));
            }
        }
        if is_protected {
            let text = "This connection is protected. Allow changes before you apply them.";
            let protected = alert("protected", IconName::Lock, AlertVariant::Warning, text);
            banners.push(protected.into_any_element());
        }
        banners
    }

    /// Explains that the server performed only a part of the changes.
    fn render_progress(&self, cx: &mut Context<Self>) -> AnyElement {
        let remaining = self.request.changes.len();
        let total = format::count(self.applied + remaining, "change");
        let (applied, rest) = (
            format::digits(self.applied),
            format::count(remaining, "change"),
        );
        let verb = match self.direction {
            Direction::Apply => "applied",
            Direction::Undo => "reverted",
        };
        let part = match self.has_part {
            true => " and a part of the next one",
            false => "",
        };
        let text = match self.applied {
            0 => format!("The server {verb} only a part of the first change."),
            _ => format!(
                "The server {verb} {applied} of {total}{part}. The sheet shows the remaining \
                 {rest}."
            ),
        };
        let undo = match (self.direction, &self.undo) {
            (Direction::Apply, Some(undo)) if !undo.is_empty() => {
                let label = format!("Undo {}…", format::count(undo.len(), "change"));
                let button = Button::new("undo-changes").outline().small().label(label);
                Some(button.on_click(cx.listener(|this, _, window, cx| {
                    this.review_undo(window, cx);
                })))
            }
            _ => None,
        };
        let content = h_flex()
            .flex_1()
            .min_w_0()
            .gap_2()
            .justify_between()
            .child(status("progress", text))
            .children(undo);
        let yellow = cx.theme().yellow;
        banner(IconName::TriangleAlert, yellow, content, cx).into_any_element()
    }

    fn render_buttons(&self, is_protected: bool, cx: &mut Context<Self>) -> AnyElement {
        let count = format::count(self.request.changes.len(), "change");
        let label = SharedString::from(match self.direction {
            Direction::Apply => format!("Apply {count}"),
            Direction::Undo => format!("Undo {count}"),
        });
        let apply = Button::new("apply-changes").primary().label(label);
        let (close, perform) = match &self.state {
            State::Running(control) => {
                let control = control.clone();
                let stop = Button::new("stop-changes")
                    .outline()
                    .label("Stop")
                    .on_click(move |_, _, _| control.cancel());
                (stop, Some(apply.loading(true)))
            }
            State::Idle | State::Failed(_) => {
                let close = Button::new("close-changes")
                    .outline()
                    .label("Close")
                    .on_click(cx.listener(|this, _, window, cx| this.close(window, cx)));
                let perform = if !self.can_send() {
                    None
                } else if is_protected {
                    let button = Button::new("allow-changes")
                        .primary()
                        .icon(IconName::LockOpen)
                        .label("Allow changes…")
                        .on_click(cx.listener(|this, _, window, cx| {
                            let Self { request, .. } = this;
                            let (connections, id) = (&request.connections, &request.id);
                            protection::allow_changes(connections, id, window, cx);
                        }));
                    Some(button)
                } else {
                    let perform = cx.listener(|this, _, window, cx| this.perform(window, cx));
                    Some(apply.on_click(perform))
                };
                (close, perform)
            }
        };
        let can_discard = self.direction == Direction::Apply
            && !self.is_running()
            && self.end() != Some(End::Incomplete);
        h_flex()
            .gap_2()
            .when(can_discard, |this| {
                let discard = Button::new("discard-changes")
                    .outline()
                    .label("Discard…")
                    .on_click(cx.listener(|this, _, window, cx| this.ask_to_discard(window, cx)));
                this.child(discard)
            })
            .child(div().flex_1())
            .child(close.track_focus(&self.focus[0]))
            .children(perform.map(|perform| perform.track_focus(&self.focus[1])))
            .into_any_element()
    }
}

impl<S: Subject> Render for Review<S> {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let is_protected = !self.request.store.allows_changes() && self.can_send();
        v_flex()
            .gap_4()
            .child(
                v_flex()
                    .h(review_height(HEIGHT, window))
                    .border_1()
                    .border_color(cx.theme().border)
                    .rounded(cx.theme().radius)
                    .overflow_hidden()
                    .children(self.render_banners(is_protected, cx))
                    .child(
                        h_flex()
                            .flex_1()
                            .min_h_0()
                            .items_start()
                            .child(self.render_list(cx))
                            .child(self.render_commands(cx)),
                    ),
            )
            .child(self.render_buttons(is_protected, cx))
    }
}
