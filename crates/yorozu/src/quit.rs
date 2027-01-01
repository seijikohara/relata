//! The end of the app.
//!
//! ⌘Q, the command Quit of the Dock, and a logout all lead to `terminate:` of
//! AppKit. AppKit then asks [`QuitQuestion`]. The window has the answer, because it
//! knows the unfinished work. After its window closed, the app ends the connections, and quits
//! on its own.

use std::{
    cell::{Cell, RefCell},
    rc::Rc,
};

use gpui_kit::{AnyWindowHandle, App, AsyncApp, Entity};

use crate::ui::Shell;

/// The question whether the app can quit now.
#[derive(Clone, Default)]
pub struct QuitQuestion {
    /// `None` means that the app has no window, so nothing can delay the end.
    window: Rc<RefCell<Option<Window>>>,
    /// Whether the app ends the connections without a window.
    is_ending: Rc<Cell<bool>>,
    /// Whether the user opened the app during the end of the connections.
    starts_again: Rc<Cell<bool>>,
}

#[derive(Clone)]
struct Window {
    handle: AnyWindowHandle,
    shell: Entity<Shell>,
    app: AsyncApp,
}

impl QuitQuestion {
    /// Makes AppKit ask. The app must not run yet.
    pub fn install(&self) {
        let question = self.clone();
        if !yorozu_macos::ask_before_quit(move || question.can_quit()) {
            log::error!("the app cannot ask before it quits");
        }
    }

    /// Asks the window from now on. Quits the app after the window closed and the connections
    /// ended.
    pub fn follow(&self, handle: AnyWindowHandle, shell: &Entity<Shell>, cx: &mut App) {
        *self.window.borrow_mut() = Some(Window {
            handle,
            shell: shell.clone(),
            app: cx.to_async(),
        });
        let this = self.clone();
        cx.on_window_closed(move |cx, _| {
            let window = this.window.borrow_mut().take();
            let ending = window.and_then(|window| {
                let shell = window.shell;
                shell.update(cx, |shell, _| shell.take_ending())
            });
            this.is_ending.set(ending.is_some());
            let this = this.clone();
            cx.spawn(async move |cx| {
                if let Some(ending) = ending {
                    ending.await;
                }
                this.is_ending.set(false);
                cx.update(|cx| {
                    if this.starts_again.get() {
                        cx.restart();
                    }
                    // No command opens the window again, so the app also quits if GPUI cannot
                    // prepare its next start. AppKit asks a second time.
                    cx.quit();
                });
            })
            .detach();
        })
        .detach();
    }

    /// Starts the app again after the end of the connections, because the user opened the app
    /// meanwhile. Earlier, the app has a window, and macOS shows the window.
    pub fn start_again(&self) {
        self.starts_again.set(self.is_ending.get());
    }

    /// Returns whether the app can quit now. Otherwise the window asks the user.
    ///
    /// A logout does not wait for the end of the connections.
    pub fn can_quit(&self) -> bool {
        let Some(mut window) = self.window.borrow().clone() else {
            return true;
        };
        let answer = window.handle.update(&mut window.app, |_, handle, cx| {
            window
                .shell
                .update(cx, |shell, cx| shell.can_quit(handle, cx))
        });
        // AppKit can ask while GPUI updates the app. No answer is a refusal, because
        // the user can have unfinished work.
        answer.unwrap_or_else(|error| {
            log::warn!("the app does not quit, because the window is busy: {error}");
            false
        })
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn the_delegate_of_gpui_accepts_the_question() {
        assert!(yorozu_macos::ask_before_quit(|| true));
    }
}
