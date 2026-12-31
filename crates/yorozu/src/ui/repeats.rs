//! The keys that must not reach the element with the keyboard focus: the repetitions of a
//! key that the user holds, and the commands for the rows behind an open menu.

use gpui_kit::{
    App, FocusHandle, Global, Keystroke, KeystrokeEvent, Modifiers, Window,
    component::{WindowExt as _, input::AnyInputState},
};

/// The key context of a menu in the library.
const MENU_CONTEXT: &str = "PopupMenu";

/// The keys of the commands that go one step: undo and redo, and the size of the text.
const STEP_KEYS: [&str; 4] = ["z", "=", "+", "-"];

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
    let has_menu = (event.context_stack.iter()).any(|context| context.contains(MENU_CONTEXT));
    if has_menu && !is_for_menu(key) {
        cx.stop_propagation();
        return;
    }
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

/// Returns whether an open menu can use a key. A menu is an element of its row, so all
/// other keys would change the selected row, which can be another one. The menus of macOS
/// ignore the same keys.
fn is_for_menu(key: &Keystroke) -> bool {
    let has_command = key.modifiers.platform || key.modifiers.control || key.modifiers.alt;
    let is_shifted = key.modifiers.shift && key.key.chars().count() > 1;
    let is_for_rows = matches!(
        key.key.as_str(),
        "backspace" | "delete" | "pageup" | "pagedown"
    );
    !(has_command || is_shifted || is_for_rows)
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
            // Outside of a text, a second command can reverse the first one.
            Start::Here => !is_command || input.is_some() || STEP_KEYS.contains(&key.key.as_str()),
            Start::Elsewhere => false,
            Start::Unknown => input.is_some(),
        },
    }
}
