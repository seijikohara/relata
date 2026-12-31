//! The dialogs that ask for the name or the password of a connection.

use std::time::Duration;

use gpui_kit::{
    App, AppContext as _, Context, Entity, Focusable as _, IntoElement, ParentElement as _, Render,
    SharedString, Styled as _, Subscription, Window,
    component::{
        input::{Input, InputContentType, InputState},
        v_flex,
    },
};

use super::{Dialog, Explanation, form, input_field};
use crate::model::{ConnectionId, Connections};

/// The time after which a protected connection rejects changes again.
const CHANGE_TIME: Duration = Duration::from_secs(15 * 60);

/// A paragraph above one field.
struct Question {
    explanation: SharedString,
    label: SharedString,
    input: Entity<InputState>,
    is_password: bool,
    _subscription: Subscription,
}

impl Question {
    fn new(
        explanation: String,
        label: &'static str,
        is_password: bool,
        window: &mut Window,
        cx: &mut App,
    ) -> (Entity<Self>, Entity<InputState>) {
        let input = cx.new(|cx| InputState::new(window, cx).masked(is_password));
        let question = cx.new(|cx| Self {
            explanation: explanation.into(),
            label: label.into(),
            is_password,
            _subscription: cx.observe(&input, |_, _, cx| cx.notify()),
            input: input.clone(),
        });
        (question, input)
    }
}

impl Render for Question {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let input = Input::new(&self.input);
        let input = if self.is_password {
            input.content_type(InputContentType::Password).mask_toggle()
        } else {
            input
        };
        v_flex()
            .gap_4()
            .child(Explanation(self.explanation.clone()))
            .child(form().child(input_field(self.label.clone(), input)))
    }
}

/// Asks whether a protected connection accepts changes for some minutes.
pub fn allow_changes(
    connections: &Entity<Connections>,
    id: &ConnectionId,
    window: &mut Window,
    cx: &mut App,
) {
    let Some(entry) = connections.read(cx).entry(id) else {
        return;
    };
    let name = entry.saved.name.clone();
    let minutes = CHANGE_TIME.as_secs() / 60;
    let explanation = format!(
        "“{name}” is protected, so Yorozu rejects statements that can change data. Enter the \
         name of the connection to allow changes for {minutes} minutes."
    );
    let (question, input) = Question::new(explanation, "Name of the connection", false, window, cx);
    let focus = input.focus_handle(cx);
    let is_same = move |cx: &App| input.read(cx).value().trim() == name.trim();
    let (connections, id) = (connections.clone(), id.clone());
    Dialog::new("Allow changes", format!("Allow changes for {minutes} min"))
        .ready_when(is_same)
        .open(
            question,
            Some(focus),
            move |_, cx| {
                connections.update(cx, |connections, cx| {
                    connections.allow_changes(&id, CHANGE_TIME, cx);
                });
                true
            },
            window,
            cx,
        );
}

/// Asks for the password of a connection that does not store it.
pub fn ask_password(
    connections: &Entity<Connections>,
    id: &ConnectionId,
    window: &mut Window,
    cx: &mut App,
) {
    let Some(entry) = connections.read(cx).entry(id) else {
        return;
    };
    let explanation = format!(
        "Yorozu uses the password for {} only now.",
        entry.saved.address()
    );
    let title = format!("Connect to {}", entry.saved.name);
    let (question, input) = Question::new(explanation, "Password", true, window, cx);
    let (connections, id) = (connections.clone(), id.clone());
    let focus = input.focus_handle(cx);
    Dialog::new(title, "Connect").open(
        question,
        Some(focus),
        move |_, cx| {
            let password = input.read(cx).value().to_string();
            connections.update(cx, |connections, cx| {
                connections.connect(&id, Some(password), cx);
            });
            true
        },
        window,
        cx,
    );
}
