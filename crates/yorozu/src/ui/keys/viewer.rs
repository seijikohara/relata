//! The complete content of a value, and the editor for it.

mod render;

use std::sync::Arc;

use gpui_kit::{
    App, AppContext as _, Context, Entity, EventEmitter, FocusHandle, Focusable, SharedString,
    Subscription, UniformListScrollHandle, Window,
    component::input::{EditorState, InputEvent},
};
use yorozu_core::Data;

use super::{bytes, elements::Cell, json, size};
use crate::ui::{
    data_editor::{DataEditor, DataEditorEvent},
    data_tree::DataTree,
};

/// The part of a text that the app shows, in bytes. The text system needs a noticeable time
/// for more.
const SHOWN_BYTES: usize = 256 * 1024;
/// The size of the largest value that the app can edit.
const EDITED_BYTES: usize = 1024 * 1024;
/// The number of bytes of a character that the end of a part can cut.
const CUT_BYTES: usize = 3;

/// How the app shows bytes.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Mode {
    /// JSON, then text, and then hexadecimal numbers.
    #[default]
    Auto,
    Text,
    Json,
    Hex,
}

impl Mode {
    pub const ALL: [Self; 4] = [Self::Auto, Self::Text, Self::Json, Self::Hex];

    pub fn label(self) -> &'static str {
        match self {
            Self::Auto => "Auto",
            Self::Text => "Text",
            Self::Json => "JSON",
            Self::Hex => "Hex",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Content {
    Bytes(Arc<Vec<u8>>),
    Json(Arc<Data>),
}

/// The value to show.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Shown {
    pub label: SharedString,
    pub content: Content,
    /// Whether the app read the whole value.
    pub is_complete: bool,
    /// Explains why the user cannot change the value.
    pub fixed: Option<&'static str>,
}

/// A value that the user entered.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum NewValue {
    Bytes(Vec<u8>),
    Json(Data),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ViewerEvent {
    /// The user finished the text. The owner reads [`Viewer::value`].
    Accept,
    /// The user wants to change the value. The owner calls [`Viewer::edit`].
    Edit,
    /// The user wants the whole value in a file.
    Save,
}

/// The part for the present mode.
enum View {
    Tree(Entity<DataTree>),
    Text(Entity<EditorState>),
    Hex(Arc<Vec<u8>>),
    /// Explains that the value has no such form.
    None(SharedString),
}

enum Editing {
    Text {
        editor: Entity<EditorState>,
        /// The text without a change of the user.
        initial: SharedString,
        problem: Option<SharedString>,
        _subscription: Subscription,
    },
    Json {
        editor: Entity<DataEditor>,
        _events: Subscription,
    },
}

/// Shows one value.
pub struct Viewer {
    shown: Option<Shown>,
    mode: Mode,
    view: View,
    /// Explains that the view does not contain the whole value.
    note: Option<SharedString>,
    /// Whether the value is too large for the editor.
    is_large: bool,
    editing: Option<Editing>,
    /// Explains why the owner cannot accept the text of the editor.
    loss: Option<SharedString>,
    scroll: UniformListScrollHandle,
    focus: FocusHandle,
}

impl EventEmitter<ViewerEvent> for Viewer {}

impl Focusable for Viewer {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        match &self.editing {
            Some(Editing::Text { editor, .. }) => editor.focus_handle(cx),
            Some(Editing::Json { editor, .. }) => editor.focus_handle(cx),
            None => self.focus.clone(),
        }
    }
}

/// Returns whether people can read the bytes as a text.
fn is_readable(bytes: &[u8], is_complete: bool) -> bool {
    let text = match std::str::from_utf8(bytes) {
        Ok(text) => text,
        // The next part can contain the rest of the last character.
        Err(error) if !is_complete && bytes.len() - error.valid_up_to() <= CUT_BYTES => {
            std::str::from_utf8(&bytes[..error.valid_up_to()]).unwrap_or_default()
        }
        Err(_) => return false,
    };
    !text.contains(|character: char| {
        character.is_control() && !matches!(character, '\n' | '\r' | '\t')
    })
}

/// Returns the part of the bytes that the app shows. The end does not cut a character.
fn excerpt(bytes: &[u8]) -> &[u8] {
    if bytes.len() <= SHOWN_BYTES {
        return bytes;
    }
    let is_start = |position: &usize| bytes[*position] & 0xc0 != 0x80;
    let end = (SHOWN_BYTES - CUT_BYTES..=SHOWN_BYTES).rev().find(is_start);
    &bytes[..end.unwrap_or(SHOWN_BYTES)]
}

fn text_editor(text: String, window: &mut Window, cx: &mut App) -> Entity<EditorState> {
    cx.new(|cx| {
        EditorState::new(window, cx)
            .line_number(false)
            .soft_wrap(true)
            .default_value(text)
    })
}

impl Viewer {
    pub fn new(cx: &mut Context<Self>) -> Self {
        Self {
            shown: None,
            mode: Mode::Auto,
            view: View::None(SharedString::default()),
            note: None,
            is_large: false,
            editing: None,
            loss: None,
            scroll: UniformListScrollHandle::new(),
            focus: cx.focus_handle(),
        }
    }

    /// Shows a value, and closes the editor. The same value keeps its view.
    pub fn show(&mut self, shown: Option<Shown>, window: &mut Window, cx: &mut Context<Self>) {
        if self.shown == shown {
            return;
        }
        let is_same_place = match (&self.shown, &shown) {
            (Some(old), Some(new)) => old.label == new.label,
            _ => false,
        };
        let length = shown.as_ref().map(|shown| match &shown.content {
            Content::Bytes(bytes) => bytes.len(),
            Content::Json(document) => document.to_text().len(),
        });
        self.is_large = length.is_some_and(|length| length > EDITED_BYTES);
        self.shown = shown;
        self.editing = None;
        self.loss = None;
        if let (View::Tree(tree), Some(document), true) =
            (&self.view, self.document(), is_same_place)
        {
            // The open parts stay open.
            tree.update(cx, |tree, cx| tree.set_value(document, cx));
        } else {
            self.update_view(window, cx);
        }
        cx.notify();
    }

    pub fn shown(&self) -> Option<&Shown> {
        self.shown.as_ref()
    }

    pub fn set_mode(&mut self, mode: Mode, window: &mut Window, cx: &mut Context<Self>) {
        self.mode = mode;
        self.update_view(window, cx);
        cx.notify();
    }

    /// Returns the document that the present mode shows as a tree.
    fn document(&self) -> Option<Arc<Data>> {
        let shown = self.shown.as_ref()?;
        match &shown.content {
            Content::Json(document) => Some(document.clone()),
            Content::Bytes(bytes) if shown.is_complete => match self.mode {
                Mode::Auto => json::read(bytes).filter(json::has_parts).map(Arc::new),
                Mode::Json => json::read(bytes).map(Arc::new),
                Mode::Text | Mode::Hex => None,
            },
            Content::Bytes(_) => None,
        }
    }

    fn update_view(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.note = None;
        self.view = View::None(SharedString::default());
        let Some(shown) = &self.shown else {
            return;
        };
        if let Some(document) = self.document() {
            let label = shown.label.clone();
            self.view = View::Tree(cx.new(|cx| DataTree::new(label, document, cx)));
            return;
        }
        let Content::Bytes(bytes) = &shown.content else {
            return;
        };
        let is_text = match self.mode {
            Mode::Text => true,
            Mode::Auto => is_readable(bytes, shown.is_complete),
            Mode::Hex => false,
            Mode::Json => {
                self.view = View::None(if !shown.is_complete {
                    "Read the rest of the value to see it as JSON.".into()
                } else if bytes.len() > json::MAX_BYTES {
                    let limit = size(json::MAX_BYTES as u64);
                    format!("Yorozu shows JSON up to {limit}. Save the value to a file to read it.")
                        .into()
                } else {
                    "The value is not JSON.".into()
                });
                return;
            }
        };
        if !is_text {
            self.scroll = UniformListScrollHandle::new();
            self.view = View::Hex(bytes.clone());
            return;
        }
        let part = excerpt(bytes);
        if part.len() < bytes.len() {
            let (part, whole) = (size(part.len() as u64), size(bytes.len() as u64));
            let note = format!("The first {part} of {whole}. Save the value to read the rest.");
            self.note = Some(note.into());
        }
        let text = Cell::Bytes(part.to_vec()).text();
        self.view = View::Text(text_editor(text, window, cx));
    }

    /// Explains why the user cannot change the value.
    pub fn fixed(&self) -> Option<SharedString> {
        let shown = self.shown.as_ref()?;
        if let Some(reason) = shown.fixed {
            return Some(reason.into());
        }
        if !shown.is_complete {
            return Some("Read the rest of the value before you edit it".into());
        }
        self.is_large.then(|| {
            let limit = size(EDITED_BYTES as u64);
            format!("Yorozu can edit values up to {limit}").into()
        })
    }

    /// Shows the editor. A value that is JSON has the editor for JSON.
    pub fn edit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.editing.is_some() || self.fixed().is_some() {
            return;
        }
        let Some(shown) = &self.shown else {
            return;
        };
        let editing = match (self.document(), &shown.content) {
            (Some(document), _) => {
                let editor = cx.new(|cx| DataEditor::new(&document, window, cx));
                let events =
                    cx.subscribe_in(&editor, window, |this, _, event, window, cx| match event {
                        DataEditorEvent::Accept(_) => cx.emit(ViewerEvent::Accept),
                        DataEditorEvent::Cancel => this.cancel(window, cx),
                        // The owner looks for a change of the text.
                        DataEditorEvent::Change => cx.notify(),
                    });
                Editing::Json {
                    editor,
                    _events: events,
                }
            }
            (None, Content::Bytes(content)) => Self::edit_text(content, window, cx),
            (None, Content::Json(_)) => return,
        };
        self.editing = Some(editing);
        self.focus_handle(cx).focus(window, cx);
        cx.notify();
    }

    fn edit_text(content: &[u8], window: &mut Window, cx: &mut Context<Self>) -> Editing {
        let editor = text_editor(bytes::write_lines(content), window, cx);
        let events = cx.subscribe(&editor, |this, _, event, cx| {
            if let (InputEvent::Change, Some(Editing::Text { problem, .. })) =
                (event, &mut this.editing)
            {
                *problem = None;
                cx.notify();
            }
        });
        Editing::Text {
            initial: editor.read(cx).value(),
            editor,
            problem: None,
            _subscription: events,
        }
    }

    /// Shows the text of another editor that has no place any more.
    pub fn keep_text(
        &mut self,
        shown: Shown,
        text: SharedString,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let content = match &shown.content {
            Content::Bytes(content) => content.clone(),
            Content::Json(_) => return,
        };
        self.show(Some(shown), window, cx);
        let editing = Self::edit_text(&content, window, cx);
        if let Editing::Text { editor, .. } = &editing {
            editor.update(cx, |editor, cx| editor.set_value(text, window, cx));
        }
        self.editing = Some(editing);
        cx.notify();
    }

    /// Explains why the owner cannot accept the text, or withdraws the explanation.
    pub fn set_loss(&mut self, loss: Option<SharedString>, cx: &mut Context<Self>) {
        if self.loss != loss {
            self.loss = loss;
            cx.notify();
        }
    }

    pub fn loss(&self) -> Option<&SharedString> {
        self.loss.as_ref()
    }

    /// Explains why the text is not a possible value. The editor stays open.
    pub fn reject(&mut self, reason: impl Into<SharedString>, cx: &mut Context<Self>) {
        match &mut self.editing {
            Some(Editing::Text { problem, .. }) => *problem = Some(reason.into()),
            Some(Editing::Json { editor, .. }) => {
                editor.update(cx, |editor, cx| editor.reject(reason, cx));
            }
            None => {}
        }
        cx.notify();
    }

    /// Closes the editor without a change.
    pub fn cancel(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let had_focus = self.focus_handle(cx).is_focused(window);
        self.editing = None;
        self.loss = None;
        if had_focus {
            self.focus.focus(window, cx);
        }
        cx.notify();
    }

    pub fn is_editing(&self) -> bool {
        self.editing.is_some()
    }

    /// Returns whether the editor has a change that the owner does not know.
    pub fn is_changed(&self, cx: &App) -> bool {
        match &self.editing {
            Some(Editing::Text {
                editor, initial, ..
            }) => editor.read(cx).value() != *initial,
            Some(Editing::Json { editor, .. }) => editor.read(cx).is_changed(cx),
            None => false,
        }
    }

    /// Returns the new value of the editor. The result is `None` without a change.
    ///
    /// # Errors
    ///
    /// Returns an explanation if the text is not a value. The editor shows it too.
    pub fn value(&mut self, cx: &mut Context<Self>) -> Result<Option<NewValue>, SharedString> {
        let is_changed = self.is_changed(cx);
        let value = match &mut self.editing {
            Some(Editing::Text {
                editor, problem, ..
            }) if is_changed => match bytes::read(&editor.read(cx).value()) {
                Ok(bytes) => Some(NewValue::Bytes(bytes)),
                Err(text) => {
                    let text = SharedString::from(text);
                    *problem = Some(text.clone());
                    cx.notify();
                    return Err(text);
                }
            },
            Some(Editing::Json { editor, .. }) if is_changed => {
                let editor = editor.clone();
                let Some(value) = editor.read(cx).value().cloned() else {
                    let problem = editor.read(cx).problem().cloned();
                    return Err(problem.unwrap_or_default());
                };
                if !json::is_json(&value) {
                    let reason = "JSON has no form for one of the values.";
                    editor.update(cx, |editor, cx| editor.reject(reason, cx));
                    return Err(reason.into());
                }
                let earlier = self.shown.as_ref().map(|shown| &shown.content);
                Some(match earlier {
                    Some(Content::Bytes(bytes)) => NewValue::Bytes(json::write(&value, bytes)),
                    _ => NewValue::Json(value),
                })
            }
            _ => None,
        };
        Ok(value)
    }

    /// Returns the complete value for the clipboard.
    pub fn text(&self) -> Option<String> {
        Some(match &self.shown.as_ref()?.content {
            Content::Bytes(bytes) => Cell::Bytes(bytes.to_vec()).text(),
            Content::Json(document) => document.to_pretty_text(),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_part_can_end_within_a_character() {
        let text = "日本".as_bytes();
        assert!(is_readable(text, true));
        assert!(is_readable(&text[..5], false));
        assert!(!is_readable(&text[..5], true));
        assert!(!is_readable(b"a\xffbcdef", false));
        assert!(!is_readable(b"a\0", true));
        assert!(is_readable(b"a\r\n\tb", true));
    }

    #[test]
    fn the_shown_part_ends_with_a_character() {
        let text = "日".repeat(SHOWN_BYTES);
        let part = excerpt(text.as_bytes());
        assert!(std::str::from_utf8(part).is_ok());
        assert!(SHOWN_BYTES - part.len() <= CUT_BYTES);
        assert_eq!(excerpt(b"abc"), b"abc");
        assert_eq!(excerpt(&vec![0x80; SHOWN_BYTES * 2]).len(), SHOWN_BYTES);
    }
}
