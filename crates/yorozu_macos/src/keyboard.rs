//! The key that the user holds.

use objc2::MainThreadMarker;
use objc2_app_kit::{NSApplication, NSEventType};

/// Returns whether macOS sends the present key again because the user holds it.
///
/// Returns `false` outside of a key event, and outside of the main thread.
#[must_use]
pub fn repeats_key() -> bool {
    let Some(main_thread) = MainThreadMarker::new() else {
        return false;
    };
    let event = NSApplication::sharedApplication(main_thread).currentEvent();
    // AppKit raises an exception for the property of another type.
    event.is_some_and(|event| event.r#type() == NSEventType::KeyDown && event.isARepeat())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn no_key_repeats_outside_of_a_key_event() {
        assert!(!repeats_key());
    }
}
