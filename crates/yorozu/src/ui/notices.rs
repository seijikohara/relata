//! Messages in the corner of the window.

use std::{rc::Rc, time::Duration};

use gpui_kit::{
    App, IntoElement as _, ParentElement as _, Rems, SharedString, Styled as _, Window,
    component::{
        Sizable as _, StyledExt as _, WindowExt as _,
        button::Button,
        notification::{Notification, NotificationType},
        v_flex,
    },
    div, px, rems,
};

use super::elements::{code, readable};
use crate::theme::CAPTION;

/// The time that a message with a command stays visible.
const COMMAND_TIME: Duration = Duration::from_secs(8);
/// The part of a message that a notification shows.
const MESSAGE_LIMIT: usize = 240;
const LINE_LIMIT: usize = 3;
const DETAILS_WIDTH: f32 = 640.;
/// The height of a line in the component `Notification`.
const LINE_HEIGHT: Rems = rems(1.25);

/// The label of the command that restores the content before the last changes.
const UNDO: &str = "Undo…";

/// The identity of the messages without a command. A new message replaces the previous one.
struct Notice;

/// The identity of the messages with a command, together with the label of its button. Only a
/// message with the same command replaces them, because the user can still need the command.
struct Offer;

/// Informs the user about a failure. The message stays until the user closes
/// it.
pub fn show_error(
    title: impl Into<SharedString>,
    message: impl Into<SharedString>,
    window: &mut Window,
    cx: &mut App,
) {
    let (title, message) = (title.into(), message.into());
    let notice = notice(NotificationType::Error, title.clone(), excerpt(&message)).autohide(false);
    let is_complete = excerpt(&message) == message.trim();
    let notice = if is_complete {
        notice
    } else {
        notice.action(move |_, _, cx| {
            let (title, message) = (title.clone(), message.clone());
            Button::new("details")
                .outline()
                .small()
                .label("Show details")
                .on_click(cx.listener(move |notice, _, window, cx| {
                    notice.dismiss(window, cx);
                    show_details(title.clone(), message.clone(), window, cx);
                }))
        })
    };
    window.push_notification(notice, cx);
}

/// Informs the user about something that is not a failure.
pub fn inform(
    title: impl Into<SharedString>,
    message: impl Into<SharedString>,
    window: &mut Window,
    cx: &mut App,
) {
    window.push_notification(
        notice(NotificationType::Info, title, message.into().to_string()),
        cx,
    );
}

type Run = Rc<dyn Fn(&mut Window, &mut App)>;

/// A command in a message, with the label of its button.
pub type Command = (&'static str, Run);

/// Informs the user about a finished operation that needs attention. The complete message
/// stays until the user closes it.
pub fn warn(
    title: impl Into<SharedString>,
    message: impl Into<SharedString>,
    command: Option<Command>,
    window: &mut Window,
    cx: &mut App,
) {
    let message = message.into().to_string();
    let notice = notice(NotificationType::Warning, title, message).autohide(false);
    let notice = match command {
        Some((label, run)) => with_command(notice, label, move |window, cx| run(window, cx)),
        None => notice,
    };
    window.push_notification(notice, cx);
}

/// Informs the user about a finished operation, with a command that continues
/// it.
pub fn offer(
    title: impl Into<SharedString>,
    label: &'static str,
    run: impl Fn(&mut Window, &mut App) + Clone + 'static,
    window: &mut Window,
    cx: &mut App,
) {
    let notice = notice(NotificationType::Success, title, String::new());
    let notice = with_command(notice, label, run).timeout(Some(COMMAND_TIME));
    window.push_notification(notice, cx);
}

/// Informs the user about changes in a database, and offers to undo them. The message replaces
/// the previous one with the same command, because the earlier command
/// restores old content. The replacement also happens if the user cannot undo the new changes.
///
/// `needs_attention` keeps the message until the user closes it.
pub fn report_changes(
    title: impl Into<SharedString>,
    message: impl Into<SharedString>,
    needs_attention: bool,
    undo: Option<Run>,
    window: &mut Window,
    cx: &mut App,
) {
    let kind = match &undo {
        _ if needs_attention => NotificationType::Warning,
        Some(_) => NotificationType::Success,
        None => NotificationType::Info,
    };
    let notice = notice(kind, title, message.into().to_string());
    let notice = match undo {
        Some(undo) => with_command(notice, UNDO, move |window, cx| undo(window, cx))
            .timeout(Some(COMMAND_TIME)),
        None => notice.id1::<Offer>(UNDO),
    };
    let notice = if needs_attention {
        notice.autohide(false)
    } else {
        notice
    };
    window.push_notification(notice, cx);
}

/// Adds a button that closes the message and performs a command.
fn with_command(
    notice: Notification,
    label: &'static str,
    run: impl Fn(&mut Window, &mut App) + Clone + 'static,
) -> Notification {
    notice.id1::<Offer>(label).action(move |_, _, cx| {
        let run = run.clone();
        Button::new("continue")
            .outline()
            .small()
            .label(label)
            .on_click(cx.listener(move |notice, _, window, cx| {
                notice.dismiss(window, cx);
                let run = run.clone();
                window.defer(cx, move |window, cx| run(window, cx));
            }))
    })
}

fn notice(kind: NotificationType, title: impl Into<SharedString>, message: String) -> Notification {
    let message = (!message.is_empty()).then(|| message.into());
    notification(Some(title.into()), message)
        .id::<Notice>()
        .with_type(kind)
}

/// Returns a message whose texts VoiceOver reads. The component `Notification` shows its own
/// title and its own message in the same way, but as plain strings.
pub fn notification(title: Option<SharedString>, message: Option<SharedString>) -> Notification {
    Notification::new().content(move |_, _, _| {
        let line = || div().text_sm().line_height(LINE_HEIGHT);
        let title = title.clone().map(|title| readable(title));
        let message = message.clone().map(|message| readable(message));
        v_flex()
            .children(title.map(|title| line().font_semibold().child(title)))
            .children(message.map(|message| line().child(message)))
            .into_any_element()
    })
}

/// Shows a complete message.
fn show_details(title: SharedString, message: SharedString, window: &mut Window, cx: &mut App) {
    window.open_dialog(cx, move |dialog, _, cx| {
        dialog
            .title(title.clone())
            .w(px(DETAILS_WIDTH))
            .child(code(message.clone(), cx).text_size(CAPTION))
    });
}

/// Returns the beginning of a message.
fn excerpt(message: &str) -> String {
    let text = message.trim();
    let lines: Vec<&str> = text.lines().take(LINE_LIMIT).collect();
    let mut excerpt = lines.join("\n");
    if let Some((end, _)) = excerpt.char_indices().nth(MESSAGE_LIMIT) {
        excerpt.truncate(end);
    }
    if excerpt.len() < text.len() {
        excerpt.push('…');
    }
    excerpt
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_excerpt_is_short() {
        assert_eq!(excerpt("  one\n"), "one");
        assert_eq!(excerpt("a\nb\nc\nd"), "a\nb\nc…");
        assert_eq!(
            excerpt(&"あ".repeat(300)).chars().count(),
            MESSAGE_LIMIT + 1
        );
    }
}
