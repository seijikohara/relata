//! Dialogs that ask for settings or for a decision.

pub mod connection;
pub mod protection;
pub mod settings;

use std::rc::Rc;

use gpui_kit::{
    App, Div, Entity, FocusHandle, InteractiveElement as _, IntoElement, ParentElement as _,
    RenderOnce, SharedString, Styled as _, Window,
    component::{
        ActiveTheme as _, Disableable as _, StyledExt as _, WindowExt as _,
        button::{Button, ButtonVariants as _},
        dialog::{self, DialogEntrance, DialogFooter, DialogId},
        v_flex,
    },
    div, px, relative,
};

use crate::theme::{BODY, CAPTION};

const WIDTH: f32 = 480.;

/// The words and the behavior of a dialog.
#[derive(Clone)]
pub struct Dialog {
    title: SharedString,
    button: SharedString,
    is_dangerous: bool,
    width: f32,
    /// Returns whether the button works.
    is_ready: Rc<dyn Fn(&App) -> bool>,
    /// Returns whether the operation runs. The dialog cannot close then.
    is_running: Rc<dyn Fn(&App) -> bool>,
}

impl Dialog {
    /// `button` is the verb on the button that performs the operation.
    pub fn new(title: impl Into<SharedString>, button: impl Into<SharedString>) -> Self {
        Self {
            title: title.into(),
            button: button.into(),
            is_dangerous: false,
            width: WIDTH,
            is_ready: Rc::new(|_| true),
            is_running: Rc::new(|_| false),
        }
    }

    /// Marks an operation that loses data.
    pub fn dangerous(mut self) -> Self {
        self.is_dangerous = true;
        self
    }

    pub fn width(mut self, width: f32) -> Self {
        self.width = width;
        self
    }

    /// Disables the button while the fields are not complete.
    pub fn ready_when(mut self, is_ready: impl Fn(&App) -> bool + 'static) -> Self {
        self.is_ready = Rc::new(is_ready);
        self
    }

    /// Keeps the dialog open while the operation runs, because the user has to
    /// see the result.
    pub fn open_while(mut self, is_running: impl Fn(&App) -> bool + 'static) -> Self {
        self.is_running = Rc::new(is_running);
        self
    }

    /// Opens the dialog. The dialog closes if `perform` returns `true`.
    ///
    /// `field` has the focus first. Without a field, the button has it, or
    /// "Cancel" if the operation loses data.
    ///
    /// The Return key in a field performs the operation, but not if the operation
    /// loses data.
    pub fn open(
        self,
        content: impl IntoElement + Clone + 'static,
        field: Option<FocusHandle>,
        perform: impl Fn(&mut Window, &mut App) -> bool + 'static,
        window: &mut Window,
        cx: &mut App,
    ) -> DialogId {
        let (button_focus, cancel_focus) = (cx.focus_handle(), cx.focus_handle());
        let first = field.unwrap_or_else(|| {
            if self.is_dangerous {
                cancel_focus.clone()
            } else {
                button_focus.clone()
            }
        });
        let perform = Rc::new(perform);
        let id = window.open_dialog(cx, move |dialog, _, cx| {
            let (is_ready, is_dangerous) = (self.is_ready.clone(), self.is_dangerous);
            let (is_idle, is_running) = (!(self.is_running)(cx), self.is_running.clone());
            let (on_key, on_click) = (perform.clone(), perform.clone());
            let button = Button::new("perform")
                .label(self.button.clone())
                .disabled(!is_ready(cx) || !is_idle)
                .on_click(move |_, window, cx| {
                    if on_click(window, cx) {
                        window.close_dialog(cx);
                    }
                });
            let button = if is_dangerous {
                button.danger()
            } else {
                button.primary()
            };
            let cancel = Button::new("cancel")
                .outline()
                .label("Cancel")
                .disabled(!is_idle)
                .on_click(|_, window, cx| window.close_dialog(cx));
            let cancel = take_focus(cancel, &cancel_focus);
            dialog
                .title(self.title.clone())
                .w(px(self.width))
                .entrance(DialogEntrance::FadeSlide)
                .child(content.clone())
                .close_button(is_idle)
                .on_cancel({
                    let is_running = is_running.clone();
                    move |_, _, cx| !is_running(cx)
                })
                // The library calls this for the Return key while no button has the
                // focus.
                .on_ok(move |_, window, cx| {
                    !is_dangerous && is_ready(cx) && !is_running(cx) && on_key(window, cx)
                })
                // The buttons have their own handlers. The wrappers of the library
                // ignore the keyboard, so Return on "Cancel" would perform the
                // operation.
                .footer(
                    DialogFooter::new()
                        .child(cancel)
                        .child(take_focus(button, &button_focus)),
                )
        });
        // The library would focus the first control.
        first.focus(window, cx);
        id
    }

    /// Asks for a decision without fields.
    pub fn confirm(
        self,
        explanation: impl Into<SharedString>,
        perform: impl Fn(&mut Window, &mut App) + 'static,
        window: &mut Window,
        cx: &mut App,
    ) -> DialogId {
        self.open(
            Explanation(explanation.into()),
            None,
            move |window, cx| {
                perform(window, cx);
                true
            },
            window,
            cx,
        )
    }
}

/// Performs an operation. If it discards unfinished work, the user has to
/// confirm it first. Returns the dialog with the question.
pub fn ask_to_discard(
    verb: &str,
    work: Option<String>,
    perform: impl Fn(&mut Window, &mut App) + 'static,
    window: &mut Window,
    cx: &mut App,
) -> Option<DialogId> {
    match work {
        Some(work) => Some(
            Dialog::new(format!("{verb} and discard the changes?"), verb.to_owned())
                .dangerous()
                .confirm(work, perform, window, cx),
        ),
        None => {
            perform(window, cx);
            None
        }
    }
}

/// Keeps a sheet open during its work, because the user has to see the result.
/// The Escape key and the button in the corner do nothing in this time.
pub fn keep_open<T: 'static>(
    dialog: dialog::Dialog,
    sheet: &Entity<T>,
    is_running: fn(&T) -> bool,
    cx: &App,
) -> dialog::Dialog {
    let is_closable = !is_running(sheet.read(cx));
    let sheet = sheet.clone();
    dialog
        .close_button(is_closable)
        .on_cancel(move |_, _, cx| !is_running(sheet.read(cx)))
}

/// Lets a dialog give the first focus to a button.
///
/// The key that opened the dialog can still be down. Its release must not click
/// the button.
pub fn take_focus(button: Button, focus: &FocusHandle) -> Button {
    button
        .track_focus(focus)
        .capture_key_down(|event, window, _| {
            if event.is_held && matches!(event.keystroke.key.as_str(), "enter" | "space") {
                window.prevent_default();
            }
        })
}

/// A paragraph in a dialog.
#[derive(Clone, IntoElement)]
pub struct Explanation(pub SharedString);

impl RenderOnce for Explanation {
    fn render(self, _: &mut Window, _: &mut App) -> impl IntoElement {
        div()
            .text_size(BODY)
            .line_height(relative(1.5))
            .child(self.0)
    }
}

/// Shows a field with its label.
pub fn field(label: impl Into<SharedString>, input: impl IntoElement) -> Div {
    v_flex()
        .gap_1p5()
        .child(div().text_size(BODY).font_medium().child(label.into()))
        .child(input)
}

/// Shows the explanation of an option below it.
pub fn hint(text: impl Into<SharedString>, cx: &App) -> Div {
    div()
        .text_size(CAPTION)
        .line_height(relative(1.4))
        .text_color(cx.theme().muted_foreground)
        .child(text.into())
}
