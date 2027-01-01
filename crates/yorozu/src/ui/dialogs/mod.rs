//! Dialogs that ask for settings or for a decision.

pub mod connection;
pub mod protection;
pub mod settings;

use std::rc::Rc;

use gpui_kit::{
    App, Div, Entity, FocusHandle, InteractiveElement as _, IntoElement, KeyDownEvent,
    ParentElement as _, Pixels, Rems, RenderOnce, Role, SharedString, Stateful,
    StatefulInteractiveElement, Styled as _, TestSupportExt as _, Window,
    component::{
        Disableable as _, Sizable as _, WindowExt as _,
        button::{Button, ButtonVariants as _},
        dialog::{self, DialogEntrance, DialogFooter, DialogId},
        form::{Field, Form},
        input::Input,
        radio::{Radio, RadioGroup},
    },
    div,
    prelude::FluentBuilder as _,
    px, relative, rems,
};

use super::elements::readable;
use crate::theme::BODY;

const WIDTH: f32 = 480.;
/// The space for the title, the buttons, and the edges of a dialog with changes.
const HEIGHT_AROUND_CHANGES: Rems = rems(8.5);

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
            let cancel = cancel.track_focus(&cancel_focus);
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
                        .child(button.track_focus(&button_focus)),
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

/// Returns the height of the changes in a review. The buttons below them stay in a low window.
pub fn review_height(height: f32, window: &Window) -> Pixels {
    let around = HEIGHT_AROUND_CHANGES.to_pixels(window.rem_size());
    px(height).min(window.viewport_size().height - around)
}

/// A paragraph in a dialog.
#[derive(Clone, IntoElement)]
pub struct Explanation(pub SharedString);

impl RenderOnce for Explanation {
    fn render(self, _: &mut Window, _: &mut App) -> impl IntoElement {
        div()
            .text_size(BODY)
            .line_height(relative(1.5))
            .child(readable(self.0))
    }
}

/// Returns a form with the text size of the other controls for the names of its fields.
pub fn form() -> Form {
    Form::new().large().label_text_size(BODY)
}

/// Returns a field with a name that VoiceOver reads.
pub fn named_field(name: impl Into<SharedString>) -> Field {
    let name = name.into();
    Field::new().label_fn(move |_, _| readable(name.clone()))
}

/// Adds an explanation that VoiceOver reads below a field.
pub fn explain(field: Field, id: &'static str, text: impl Into<SharedString>) -> Field {
    let text = text.into();
    field.description_fn(move |_, _| {
        div()
            .id(id)
            .role(Role::Label)
            .aria_label(text.clone())
            .test_support()
            .child(text.clone())
    })
}

/// Shows an input below its name. The input also has the name for VoiceOver.
pub fn input_field(name: impl Into<SharedString>, input: Input) -> Field {
    let name = name.into();
    named_field(name.clone()).child(input.aria_label(name))
}

/// Shows a choice between a few values. `name` is for VoiceOver.
///
/// `on_select` also gets the selected value when the user presses it again.
pub fn choice(
    id: &'static str,
    name: &'static str,
    values: impl IntoIterator<Item = impl Into<SharedString>>,
    selected: Option<usize>,
    on_select: impl Fn(&usize, &mut Window, &mut App) + 'static,
) -> Stateful<Div> {
    let on_select = Rc::new(on_select);
    let radios = values.into_iter().enumerate().map(|(index, value)| {
        let radio = Radio::new(index)
            .small()
            .text_size(BODY)
            .label(value.into());
        // The component ignores a press on the selected value.
        let on_select = (selected == Some(index)).then(|| on_select.clone());
        radio.when_some(on_select, |radio, on_select| {
            StatefulInteractiveElement::on_click(radio, move |_, window, cx| {
                on_select(&index, window, cx);
            })
        })
    });
    let group = RadioGroup::horizontal(id)
        .gap_x_4()
        .gap_y_1p5()
        .selected_index(selected)
        .children(radios)
        .on_change({
            let on_select = on_select.clone();
            move |index, window, cx| on_select(index, window, cx)
        });
    // The component `RadioGroup` has no name for VoiceOver.
    div()
        .id(SharedString::from(format!("{id}-options")))
        .role(Role::Group)
        .aria_label(name)
        .on_key_down(keep_return)
        .child(group)
}

/// Keeps the key Return for the selected value of a choice. The library would perform the
/// operation of the dialog.
fn keep_return(event: &KeyDownEvent, window: &mut Window, _: &mut App) {
    if event.keystroke.key == "enter" && !event.keystroke.modifiers.modified() {
        window.prevent_default();
    }
}
