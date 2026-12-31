//! Writes keys and values to files.

mod write;

use std::path::PathBuf;

use futures_channel::mpsc;
use futures_util::StreamExt as _;
use gpui_kit::{App, AppContext as _, Context, SharedString, Window};
use yorozu_core::{Control, Error, KeyItems, KeyName};

use self::write::{fields_text, write_bytes, write_keys, write_text};
use super::{KeysTab, elements::Cell, viewer::Content};
use crate::{format, ui::notices};

/// The file that the app writes. The end of the tab stops the work, because nobody would see
/// its result.
pub struct Export {
    control: Control,
    pub content: Exported,
}

/// What the user waits for.
pub enum Exported {
    Keys {
        /// The number of the finished keys.
        done: u64,
        total: usize,
    },
    Value,
}

impl Drop for Export {
    fn drop(&mut self) {
        self.control.cancel();
    }
}

/// What a file contains.
enum Whole {
    Bytes(Vec<u8>),
    /// The app did not read the whole text.
    Key(KeyName),
}

impl KeysTab {
    /// Asks for a file for the selected keys, or for all keys that the app read. The file
    /// gets the keys that the user saw at the time of the command.
    pub fn export(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let names = self.exported_keys();
        if names.is_empty() {
            if !self.selection.is_empty() {
                notices::inform(
                    "Cannot export the keys",
                    "The server does not have the selected keys yet. Apply the changes first.",
                    window,
                    cx,
                );
            }
            return;
        }
        if self.can_export(window, cx) {
            ask_for_path("keys.json", window, cx, move |tab, path, window, cx| {
                tab.export_to(names, path, window, cx);
            });
        }
    }

    /// Returns the keys for the file. The server does not have the new keys. The function
    /// returns all keys only without a selection.
    pub(super) fn exported_keys(&self) -> Vec<KeyName> {
        if self.selection.is_empty() {
            let keys = self.scan.keys.iter();
            return keys.map(|key| key.entry.name.clone()).collect();
        }
        let mut names = self.selected_keys();
        names.retain(|name| self.scan.key(name).is_some());
        names
    }

    /// Returns whether the app writes no other file. The bar at the end of the tab shows one
    /// file.
    fn can_export(&self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if self.export.is_some() {
            let text = "Wait for the end of the other file, or stop it.";
            notices::inform("Yorozu writes another file", text, window, cx);
        }
        self.export.is_none()
    }

    fn export_to(
        &mut self,
        names: Vec<KeyName>,
        path: PathBuf,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.can_export(window, cx) {
            return;
        }
        let (total, control) = (names.len(), Control::default());
        self.export = Some(Export {
            control: control.clone(),
            content: Exported::Keys { done: 0, total },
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
            while let Some(finished) = progress.next().await {
                let _ = this.update(cx, |this, cx| {
                    let content = this.export.as_mut().map(|export| &mut export.content);
                    if let Some(Exported::Keys { done, .. }) = content {
                        *done = finished;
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

    /// Asks for a file for the value below the grid, or for the text of the key. The file
    /// gets the value that the user saw at the time of the command.
    pub(super) fn save_value(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some((name, whole)) = self.whole_value(cx) else {
            return;
        };
        if self.can_export(window, cx) {
            ask_for_path(name, window, cx, move |tab, path, window, cx| {
                tab.save_value_to(whole, path, window, cx);
            });
        }
    }

    /// Returns the shown value for a file, and a name for the file.
    fn whole_value(&self, cx: &App) -> Option<(&'static str, Whole)> {
        let shown = self.viewer.read(cx).shown()?;
        let fields = self.viewed.as_ref().and_then(|target| {
            let cell = target.element.cells.get(target.column)?;
            match cell {
                Cell::Fields(fields) => Some(fields),
                _ => None,
            }
        });
        Some(match (&shown.content, fields) {
            // The view of an entry replaces the bytes that are not a text.
            (Content::Json(_), Some(fields)) => ("value.json", Whole::Bytes(fields_text(fields))),
            (Content::Json(document), None) => {
                let text = document.to_pretty_text();
                ("value.json", Whole::Bytes(text.into_bytes()))
            }
            (Content::Bytes(bytes), _) => {
                let is_text = std::str::from_utf8(bytes).is_ok();
                let name = if is_text { "value.txt" } else { "value.bin" };
                let open = self.open.as_ref();
                let rest = open
                    .filter(|open| open.next.is_some() && matches!(open.items, KeyItems::Text(_)));
                let whole = match rest {
                    // The app reads the parts that it does not have.
                    Some(open) => Whole::Key(open.name.clone()),
                    None => Whole::Bytes(bytes.to_vec()),
                };
                (name, whole)
            }
        })
    }

    fn save_value_to(
        &mut self,
        whole: Whole,
        path: PathBuf,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.can_export(window, cx) {
            return;
        }
        let control = Control::default();
        self.export = Some(Export {
            control: control.clone(),
            content: Exported::Value,
        });
        let (store, place, target) = (self.store.clone(), self.place.clone(), path.clone());
        let writing = cx.background_spawn(async move {
            match whole {
                Whole::Bytes(bytes) => write_bytes(&bytes, &target, &control),
                Whole::Key(name) => write_text(&store, &place, &name, &target, &control),
            }
        });
        cx.spawn_in(window, async move |this, cx| {
            let result = writing.await;
            let _ = this.update_in(cx, |this, window, cx| {
                this.export = None;
                match result {
                    Ok(()) => offer_file("the value", path, window, cx),
                    Err(error) => show_failure("Cannot save the value", &error, window, cx),
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }
}

/// Asks for the place of a new file.
fn ask_for_path(
    name: &'static str,
    window: &mut Window,
    cx: &mut Context<KeysTab>,
    write: impl FnOnce(&mut KeysTab, PathBuf, &mut Window, &mut Context<KeysTab>) + 'static,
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
