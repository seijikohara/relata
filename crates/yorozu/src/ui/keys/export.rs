//! Writes keys and values to files.

mod write;

use std::path::PathBuf;

use futures_channel::mpsc;
use futures_util::StreamExt as _;
use gpui_kit::{App, AppContext as _, Context, SharedString, Window};
use yorozu_core::{Control, Error, KeyItems, KeyName};

use self::write::{write_bytes, write_keys, write_text};
use super::{KeysTab, viewer::Content};
use crate::{format, ui::notices};

/// The keys that the app writes to a file.
pub struct Export {
    pub control: Control,
    /// The number of the finished keys.
    pub done: u64,
    pub total: usize,
}

/// What a file contains.
enum Whole {
    Bytes(Vec<u8>),
    /// The app did not read the whole text.
    Key(KeyName),
}

impl KeysTab {
    /// Asks for a file for the selected keys, or for all keys that the app read.
    pub fn export(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.export.is_some() || self.exported_keys().is_empty() {
            return;
        }
        ask_for_path("keys.json", window, cx, Self::export_to);
    }

    /// Returns the keys for the file. The server does not have the new keys.
    fn exported_keys(&self) -> Vec<KeyName> {
        let mut names = self.selected_keys();
        names.retain(|name| self.scan.key(name).is_some());
        if names.is_empty() {
            let keys = self.scan.keys.iter();
            names = keys.map(|key| key.entry.name.clone()).collect();
        }
        names
    }

    /// Writes the selected keys, or all keys that the app read, to a file.
    pub fn export_to(&mut self, path: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        let (names, control) = (self.exported_keys(), Control::default());
        let total = names.len();
        self.export = Some(Export {
            control: control.clone(),
            done: 0,
            total,
        });
        let (store, place, target) = (self.store.clone(), self.place.clone(), path.clone());
        let (sender, mut progress) = mpsc::unbounded();
        let writing = cx.background_spawn(async move {
            write_keys(&store, &place, &names, &target, &control, &mut |done| {
                // Without a receiver, the tab does not exist any more.
                let _ = sender.unbounded_send(done);
            })
        });
        cx.spawn_in(window, async move |this, cx| {
            while let Some(done) = progress.next().await {
                let _ = this.update(cx, |this, cx| {
                    if let Some(export) = &mut this.export {
                        export.done = done;
                    }
                    cx.notify();
                });
            }
            let result = writing.await;
            let _ = this.update_in(cx, |this, window, cx| {
                this.export = None;
                match result {
                    Ok(count) => {
                        let missing = total - count as usize;
                        let what = format::count(count as usize, "key");
                        if missing > 0 {
                            let missing = format::count(missing, "key");
                            let text = format!("The server does not have {missing} any more.");
                            notices::inform("Some keys are not in the file", text, window, cx);
                        }
                        offer_file(&what, path, window, cx);
                    }
                    Err(error) => show_failure("Cannot export the keys", &error, window, cx),
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    pub fn stop_export(&self) {
        if let Some(export) = &self.export {
            export.control.cancel();
        }
    }

    /// Asks for a file for the value below the grid, or for the text of the key.
    pub(super) fn save_value(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let viewer = self.viewer.read(cx);
        let Some(shown) = viewer.shown() else {
            return;
        };
        let name = match &shown.content {
            Content::Json(_) => "value.json",
            Content::Bytes(bytes) if std::str::from_utf8(bytes).is_ok() => "value.txt",
            Content::Bytes(_) => "value.bin",
        };
        ask_for_path(name, window, cx, Self::save_value_to);
    }

    /// Writes the complete value to a file. The app reads the parts that it does not have.
    pub fn save_value_to(&mut self, path: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        let Some(shown) = self.viewer.read(cx).shown() else {
            return;
        };
        let whole = match (&shown.content, &self.open) {
            (Content::Json(document), _) => Whole::Bytes(document.to_pretty_text().into_bytes()),
            (Content::Bytes(_), Some(open))
                if open.next.is_some() && matches!(open.items, KeyItems::Text(_)) =>
            {
                Whole::Key(open.name.clone())
            }
            (Content::Bytes(bytes), _) => Whole::Bytes(bytes.to_vec()),
        };
        let (store, place, target) = (self.store.clone(), self.place.clone(), path.clone());
        let control = Control::default();
        let writing = cx.background_spawn(async move {
            match whole {
                Whole::Bytes(bytes) => write_bytes(&bytes, &target),
                Whole::Key(name) => write_text(&store, &place, &name, &target, &control),
            }
        });
        cx.spawn_in(window, async move |this, cx| {
            let result = writing.await;
            let _ = this.update_in(cx, |_, window, cx| match result {
                Ok(()) => offer_file("the value", path, window, cx),
                Err(error) => show_failure("Cannot save the value", &error, window, cx),
            });
        })
        .detach();
    }
}

/// Asks for the place of a new file.
fn ask_for_path(
    name: &'static str,
    window: &mut Window,
    cx: &mut Context<KeysTab>,
    write: fn(&mut KeysTab, PathBuf, &mut Window, &mut Context<KeysTab>),
) {
    // The panel ignores a folder that does not exist.
    let folder = std::env::home_dir().unwrap_or_default().join("Downloads");
    let selection = cx.prompt_for_new_path(&folder, Some(name));
    cx.spawn_in(window, async move |this, cx| {
        if let Ok(Ok(Some(path))) = selection.await {
            let _ = this.update_in(cx, |this, window, cx| write(this, path, window, cx));
        }
    })
    .detach();
}

fn offer_file(what: &str, path: PathBuf, window: &mut Window, cx: &mut App) {
    let name = path.file_name().unwrap_or_default().to_string_lossy();
    let title = format!("Wrote {what} to {name}");
    let show = move |_: &mut Window, cx: &mut App| cx.reveal_path(&path);
    notices::offer(title, "Show in Finder", show, window, cx);
}

fn show_failure(title: &'static str, error: &Error, window: &mut Window, cx: &mut App) {
    // The user knows about a stop.
    if *error != Error::Canceled {
        notices::show_error(title, SharedString::from(error.to_string()), window, cx);
    }
}
