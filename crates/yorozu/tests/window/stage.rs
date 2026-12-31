//! A small window that shows only one part of the app.

use gpui_kit::{
    AnyWindowHandle, App, AppContext as _, Context, Entity, IntoElement, ParentElement as _,
    Render, Styled as _, TestAppContext, Window, base::Root, div, test::TestWindowExt as _,
};
use yorozu::{
    actions,
    settings::{Settings, Values},
    theme,
};

use super::DELAY;

/// Fills the window with a part.
struct Frame<T>(Entity<T>);

impl<T: Render> Render for Frame<T> {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div().size_full().child(self.0.clone())
    }
}

/// The window with the part.
pub struct Stage<'a, T> {
    pub cx: &'a mut TestAppContext,
    window: AnyWindowHandle,
    pub part: Entity<T>,
}

impl<'a, T: Render> Stage<'a, T> {
    /// Opens a window with a new part.
    pub fn new(
        cx: &'a mut TestAppContext,
        build: impl FnOnce(&mut Window, &mut Context<T>) -> T,
    ) -> Self {
        cx.update(|cx| {
            gpui_kit::init(cx);
            theme::init(cx);
            Settings::temporary(Values::default(), cx);
            actions::init(cx);
        });
        let mut part = None;
        let window = cx.add_window(|window, cx| {
            let content = cx.new(|cx| build(window, cx));
            part = Some(content.clone());
            let frame = cx.new(|_| Frame(content));
            Root::new(frame, window, cx)
        });
        let mut stage = Self {
            window: window.into(),
            part: part.unwrap(),
            cx,
        };
        stage.act(|_, _| {});
        stage
    }

    /// Draws the window, performs a step, and waits for its results.
    pub fn act<R>(&mut self, act: impl FnOnce(&mut Window, &mut App) -> R) -> R {
        let result = self
            .cx
            .update_window(self.window, |_, window, cx| {
                window.render_frame(cx);
                act(window, cx)
            })
            .unwrap();
        self.cx.run_until_parked();
        self.cx.executor().advance_clock(DELAY);
        self.cx.run_until_parked();
        result
    }

    /// Changes the part like its owner.
    pub fn update<R>(&mut self, act: impl FnOnce(&mut T, &mut Window, &mut Context<T>) -> R) -> R {
        let part = self.part.clone();
        self.act(|window, cx| part.update(cx, |part, cx| act(part, window, cx)))
    }

    /// Presses keys, such as `down right`.
    pub fn press(&mut self, keys: &str) {
        for key in keys.split_whitespace() {
            self.act(|window, cx| window.press(key, cx));
        }
    }

    /// Returns the text of the clipboard.
    pub fn clipboard(&mut self) -> Option<String> {
        self.cx.read_from_clipboard()?.text()
    }
}
