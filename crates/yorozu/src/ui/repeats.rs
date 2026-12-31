//! The repetitions of a key that the user holds.

use gpui_kit::{
    App, FocusHandle, Global, Keystroke, KeystrokeEvent, Modifiers, Window,
    component::{WindowExt as _, input::AnyInputState},
};

/// Tells whether the present key event is a repetition. A binding does not get the answer
/// from GPUI, so the answer comes from macOS. Tests use another function.
pub struct HeldKey(pub fn() -> bool);

impl Global for HeldKey {}

impl Default for HeldKey {
    fn default() -> Self {
        Self(yorozu_macos::repeats_key)
    }
}

/// The latest key that the user pressed, and the element that had the keyboard focus.
#[derive(Default)]
struct Press(Option<(Keystroke, Option<FocusHandle>)>);

impl Global for Press {}

/// Ends the repetitions of a key that would perform a second operation.
///
/// A key can open a field, a tab, or a question. The repetitions of the key would then
/// change a text, close another tab, or answer the question.
pub fn init(cx: &mut App) {
    cx.intercept_keystrokes(on_key).detach();
}

fn on_key(event: &KeystrokeEvent, window: &mut Window, cx: &mut App) {
    let (key, focus) = (&event.keystroke, window.focused(cx));
    if !(cx.default_global::<HeldKey>().0)() {
        cx.set_global(Press(Some((key.clone(), focus))));
        return;
    }
    let input = window.focused_input(cx);
    let start = match &cx.default_global::<Press>().0 {
        Some((pressed, _)) if pressed.key != key.key => Start::Unknown,
        Some((pressed, place)) if *place == focus && has_same_commands(pressed, key) => Start::Here,
        Some(_) => Start::Elsewhere,
        None => Start::Unknown,
    };
    if !can_repeat(key, start, input.as_ref()) {
        cx.stop_propagation();
    }
}

/// Where the user pressed the key that repeats.
#[derive(Clone, Copy, PartialEq)]
enum Start {
    /// In the element with the keyboard focus, with the same modifiers.
    Here,
    /// In another element, or with other modifiers.
    Elsewhere,
    /// The app did not get the first event, for example because an input method used it.
    Unknown,
}

/// Compares the modifiers that turn a key into a command. The user can release the
/// Command key before the letter.
fn has_same_commands(one: &Keystroke, other: &Keystroke) -> bool {
    let commands = |modifiers: Modifiers| (modifiers.platform, modifiers.control);
    commands(one.modifiers) == commands(other.modifiers)
}

fn can_repeat(key: &Keystroke, start: Start, input: Option<&AnyInputState>) -> bool {
    let is_command = key.modifiers.platform || key.modifiers.control;
    let has_lines = matches!(
        input,
        Some(AnyInputState::Textarea(_) | AnyInputState::Editor(_))
    );
    match key.key.as_str() {
        // Both keys press buttons, and the key Return also starts most operations.
        "enter" => start == Start::Here && has_lines && !is_command,
        "space" => start == Start::Here && input.is_some() && !is_command,
        // The keys for a movement take the focus with them.
        "up" | "down" | "left" | "right" => true,
        // The key adds a space to a text with several lines.
        "tab" => is_command || !has_lines || start == Start::Here,
        _ => match start {
            Start::Here => true,
            Start::Elsewhere => false,
            Start::Unknown => input.is_some(),
        },
    }
}
