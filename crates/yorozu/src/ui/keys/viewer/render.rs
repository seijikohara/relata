//! The layout of the view of a value.

use gpui_kit::{
    AnyElement, Context, Entity, InteractiveElement as _, IntoElement, ParentElement as _, Render,
    Role, SharedString, StatefulInteractiveElement as _, Styled as _, TestSupportExt as _, Window,
    component::{
        ActiveTheme as _, Disableable as _, Sizable as _, StyledExt as _,
        alert::AlertVariant,
        button::{Button, ButtonVariants as _},
        h_flex,
        input::EditorState,
        scroll::Scrollbar,
        tab::{Tab, TabBar},
        v_flex,
    },
    div,
    prelude::FluentBuilder as _,
    px, uniform_list,
};

use super::{Content, Editing, Mode, Shown, View, Viewer, ViewerEvent};
use crate::{
    actions::{AcceptCell, CancelCell, LINES_CONTEXT},
    assets::IconName,
    theme::{BODY, CAPTION},
    ui::{
        elements::{
            NARROW_BAR_PADDING, alert, bar_end, caption, code_editor, command_bar, copy,
            icon_button, readable, top_bar,
        },
        keys::{bytes, hex, size},
    },
};

const HEADER_HEIGHT: f32 = 36.;
const HEX_LINE_HEIGHT: f32 = 20.;

impl Viewer {
    fn render_header(&self, shown: &Shown, cx: &mut Context<Self>) -> AnyElement {
        let is_bytes = matches!(shown.content, Content::Bytes(_));
        let length = match &shown.content {
            Content::Bytes(bytes) => Some(size(bytes.len() as u64)),
            Content::Json(_) => None,
        };
        let fixed = self.fixed();
        let is_editing = self.is_editing();
        top_bar(HEADER_HEIGHT, cx)
            .px_3()
            .child(
                div()
                    .min_w_0()
                    .truncate()
                    .text_size(BODY)
                    .font_semibold()
                    .child(readable(shown.label.clone())),
            )
            .children(length.map(|length| caption(length, cx).flex_none()))
            .child(
                bar_end()
                    .gap_x_2()
                    .when(is_bytes && !is_editing, |this| {
                        let selected = Mode::ALL.iter().position(|mode| *mode == self.mode);
                        this.child(
                            TabBar::new("value-form")
                                .segmented()
                                .small()
                                .selected_index(selected.unwrap_or_default())
                                .on_click(cx.listener(|this, index: &usize, window, cx| {
                                    this.set_mode(Mode::ALL[*index], window, cx);
                                }))
                                .children(Mode::ALL.map(|mode| Tab::new().label(mode.label()))),
                        )
                    })
                    .when(!is_editing, |this| {
                        this.child(
                            h_flex()
                                .flex_none()
                                .gap_0p5()
                                .child(
                                    icon_button("edit-value", IconName::Pencil, "Edit the value")
                                        .disabled(fixed.is_some())
                                        .when_some(fixed, |this, reason| this.tooltip(reason))
                                        .on_click(
                                            cx.listener(|_, _, _, cx| cx.emit(ViewerEvent::Edit)),
                                        ),
                                )
                                .child(
                                    icon_button("copy-value", IconName::Copy, "Copy the value")
                                        .on_click(cx.listener(|this, _, window, cx| {
                                            if let Some(text) = this.text() {
                                                copy(text, "the value", window, cx);
                                            }
                                        })),
                                )
                                .child(
                                    icon_button(
                                        "save-value",
                                        IconName::Download,
                                        "Save the whole value to a file",
                                    )
                                    .on_click(
                                        cx.listener(|_, _, _, cx| cx.emit(ViewerEvent::Save)),
                                    ),
                                ),
                        )
                    }),
            )
            .into_any_element()
    }

    /// Shows the bytes in lines. GPUI Kit has no component for bytes.
    fn render_hex(&self, lines: usize, cx: &mut Context<Self>) -> AnyElement {
        let muted = cx.theme().muted_foreground;
        div()
            .id("hex")
            .role(Role::Document)
            .aria_label("The bytes as hexadecimal numbers")
            .test_support()
            .relative()
            .size_full()
            .font_family(cx.theme().mono_font_family.clone())
            .text_size(CAPTION)
            .child(
                uniform_list(
                    "hex-lines",
                    lines,
                    cx.processor(move |this, range: std::ops::Range<usize>, _, _| {
                        let View::Hex(bytes) = &this.view else {
                            return Vec::new();
                        };
                        range
                            .map(|index| {
                                let (position, numbers, characters) = hex::line(bytes, index);
                                h_flex()
                                    .id(("line", index))
                                    .h(px(HEX_LINE_HEIGHT))
                                    .px_3()
                                    .gap_4()
                                    .whitespace_nowrap()
                                    .child(div().text_color(muted).child(readable(position)))
                                    .child(div().w(px(360.)).flex_none().child(readable(numbers)))
                                    .child(div().text_color(muted).child(readable(characters)))
                            })
                            .collect()
                    }),
                )
                .track_scroll(&self.scroll)
                .size_full(),
            )
            .child(Scrollbar::vertical(&self.scroll))
            .into_any_element()
    }

    fn render_text_editor(
        editor: &Entity<EditorState>,
        problem: Option<&SharedString>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let hint = match problem {
            Some(problem) => div()
                .text_size(CAPTION)
                .text_color(cx.theme().red)
                .child(readable(problem.clone())),
            None => caption(bytes::LINES_HINT, cx),
        };
        v_flex()
            .size_full()
            .key_context(LINES_CONTEXT)
            .on_action(cx.listener(|_, _: &AcceptCell, _, cx| cx.emit(ViewerEvent::Accept)))
            .on_action(cx.listener(|this, _: &CancelCell, window, cx| this.cancel(window, cx)))
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .child(code_editor(editor).appearance(false).aria_label("Value")),
            )
            .child(
                command_bar(
                    h_flex().child(hint.min_w_0()),
                    h_flex()
                        .child(
                            Button::new("cancel-text")
                                .ghost()
                                .small()
                                .label("Cancel")
                                .tooltip_with_action(
                                    "Close the editor without a change",
                                    &CancelCell,
                                    Some(LINES_CONTEXT),
                                )
                                .on_click(
                                    cx.listener(|this, _, window, cx| this.cancel(window, cx)),
                                ),
                        )
                        .child(
                            Button::new("accept-text")
                                .primary()
                                .small()
                                .label("Done")
                                .tooltip_with_action(
                                    "Accept the value",
                                    &AcceptCell,
                                    Some(LINES_CONTEXT),
                                )
                                .on_click(cx.listener(|_, _, _, cx| cx.emit(ViewerEvent::Accept))),
                        ),
                )
                .px(NARROW_BAR_PADDING),
            )
            .into_any_element()
    }
}

impl Render for Viewer {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let content = match (&self.editing, &self.view) {
            (
                Some(Editing::Text {
                    editor, problem, ..
                }),
                _,
            ) => Self::render_text_editor(editor, problem.as_ref(), cx),
            (Some(Editing::Json { editor, .. }), _) => editor.clone().into_any_element(),
            (None, View::Tree(tree)) => tree.clone().into_any_element(),
            (None, View::Text(editor)) => code_editor(editor)
                .readonly(true)
                .appearance(false)
                .aria_label("Value")
                .into_any_element(),
            (None, View::Hex(bytes)) => self.render_hex(hex::count(bytes), cx),
            (None, View::None(reason)) => caption(reason.clone(), cx).p_3().into_any_element(),
        };
        let header = self
            .shown
            .clone()
            .map(|shown| self.render_header(&shown, cx));
        let note = self.note.clone().filter(|_| !self.is_editing());
        let loss = self.loss.clone().map(|loss| {
            alert(
                "value-problem",
                IconName::CircleAlert,
                AlertVariant::Error,
                loss,
            )
        });
        v_flex()
            .id("value")
            .track_focus(&self.focus)
            .size_full()
            .min_h_0()
            .children(header)
            .children(loss)
            .children(note.map(|note| caption(note, cx).flex_none().px_3().py_1p5()))
            .child(div().flex_1().min_h_0().child(content))
    }
}
