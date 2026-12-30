//! Writes rows to files and to the clipboard, and reads files.

mod copy;
pub mod export;
pub mod import;

pub use copy::{TEXT_FORMATS, copy_as, read_only_menu};

use futures_channel::mpsc;
use futures_util::StreamExt as _;
use gpui_kit::{AppContext as _, Context, Window};

/// Runs work that takes long outside the main thread. The work reports the
/// number of finished rows.
fn follow<T: 'static, R: Send + 'static>(
    work: impl FnOnce(&mut dyn FnMut(u64)) -> R + Send + 'static,
    window: &Window,
    cx: &Context<T>,
    on_progress: impl Fn(&mut T, u64) + 'static,
    on_end: impl FnOnce(&mut T, R, &mut Window, &mut Context<T>) + 'static,
) {
    let (sender, mut progress) = mpsc::unbounded();
    let working = cx.background_spawn(async move {
        work(&mut |count| {
            // Without a receiver, the view does not exist any more.
            let _ = sender.unbounded_send(count);
        })
    });
    cx.spawn_in(window, async move |this, cx| {
        while let Some(count) = progress.next().await {
            let _ = this.update(cx, |this, cx| {
                on_progress(this, count);
                cx.notify();
            });
        }
        let result = working.await;
        let _ = this.update_in(cx, |this, window, cx| {
            on_end(this, result, window, cx);
            cx.notify();
        });
    })
    .detach();
}
