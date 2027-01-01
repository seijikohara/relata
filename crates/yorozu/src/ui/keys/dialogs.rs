//! The dialogs for a new key, a new element, a new name, and a new time.

mod form;

use std::time::{Duration, Instant};

use gpui_kit::{
    App, AppContext as _, Context, Entity, Focusable as _, InteractiveElement as _, IntoElement,
    ParentElement as _, Render, Role, SharedString, StatefulInteractiveElement as _, Styled as _,
    Subscription, TestSupportExt as _, Window,
    base::TestTextExt as _,
    component::{
        ActiveTheme as _, Icon, IconName, Sizable as _,
        form::Field,
        h_flex,
        input::{Input, InputState},
    },
    div,
};
use yorozu_core::{KeyChange, KeyKind, KeyName};

use self::form::Form;
use super::{
    KeysTab, bytes,
    list::shorten,
    period,
    scan::{Key, now},
    value::OpenKey,
};
use crate::{
    theme::BODY,
    ui::{
        dialogs::{Dialog, choice, form, input_field},
        elements::readable,
    },
};

const EXPIRY_EXAMPLE: &str = "30 min";
const EXPIRY_HINT: &str = "Use ms, s, min, h, or d, such as 1 h 30 min.";

/// Adds the explanation of a field, or its problem. The component `Field` shows each of them as a
/// plain string, and VoiceOver does not read such a text. `name` identifies the field in its form.
fn explained(
    field: Field,
    name: &'static str,
    explanation: &'static str,
    problem: Option<SharedString>,
) -> Field {
    field.description_fn(move |_, cx| {
        let line = h_flex()
            .id(SharedString::from(format!("{name}-explanation")))
            .min_w_0()
            .gap_1();
        match problem.clone() {
            Some(problem) => line
                .text_color(cx.theme().danger)
                .child(Icon::new(IconName::CircleX).xsmall())
                .child(
                    div()
                        .min_w_0()
                        .child(readable(problem.clone()))
                        .test_text(problem),
                ),
            None => line.child(div().min_w_0().child(readable(explanation))),
        }
    })
}

/// Shows the key that the dialog changes. The list can select another key than the open one.
fn target(name: &KeyName) -> Field {
    let name = shorten(&name.0);
    Field::new().label_fn(|_, _| readable("Key")).child(
        div()
            .id("changed-key")
            .role(Role::Label)
            .aria_label(name.clone())
            .test_support()
            .truncate()
            .text_size(BODY)
            .child(name),
    )
}

/// The field for a new name.
struct NameForm {
    tab: gpui_kit::WeakEntity<KeysTab>,
    before: KeyName,
    name: Entity<InputState>,
    _subscription: Subscription,
}

impl NameForm {
    /// Returns the new name, or `None` without a change.
    fn read(&self, cx: &App) -> Result<Option<KeyName>, SharedString> {
        let name = KeyName(bytes::read(&self.name.read(cx).value())?);
        if name == self.before {
            return Ok(None);
        }
        let problem = self.tab.read_with(cx, |tab, _| tab.name_problem(&name));
        match problem {
            Ok(Some(problem)) => Err(problem),
            _ => Ok(Some(name)),
        }
    }
}

impl Render for NameForm {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let problem = self.read(cx).err();
        let label = "New name";
        let name = input_field(label, Input::new(&self.name));
        form()
            .child(target(&self.before))
            .child(explained(name, label, bytes::HINT, problem))
    }
}

/// The choice between a time and no time.
struct ExpiryForm {
    name: KeyName,
    has_end: bool,
    time: Entity<InputState>,
    /// The text for the time that the key has now, or `None` for a key that stays.
    before: Option<String>,
    _subscription: Subscription,
}

impl ExpiryForm {
    /// Returns the new time, or `None` without a change. The clock runs while the dialog is
    /// open, so an unchanged text never becomes a new time.
    fn read(&self, cx: &App) -> Result<Option<Option<Duration>>, String> {
        let text = self.has_end.then(|| self.time.read(cx).value());
        if text.as_deref() == self.before.as_deref() {
            return Ok(None);
        }
        text.map(|text| period::parse(&text)).transpose().map(Some)
    }
}

impl Render for ExpiryForm {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let is_empty = self.time.read(cx).value().is_empty();
        let problem = self.read(cx).err().filter(|_| !is_empty);
        let expiry = choice(
            "expiry-choice",
            "Expiry",
            ["Keep the key", "Delete the key after a time"],
            Some(usize::from(self.has_end)),
            cx.listener(|this, index: &usize, window, cx| {
                this.has_end = *index == 1;
                if this.has_end {
                    this.time.update(cx, |time, cx| time.focus(window, cx));
                }
                cx.notify();
            }),
        );
        let label = "Time until the server deletes the key";
        let time = input_field(label, Input::new(&self.time)).visible(self.has_end);
        let time = explained(time, label, EXPIRY_HINT, problem.map(SharedString::from));
        form()
            .child(target(&self.name))
            .child(Field::new().label("Expiry").child(expiry))
            .child(time)
    }
}

impl KeysTab {
    /// Asks for a new name for the open key.
    pub fn ask_for_name(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(before) = self.open.as_ref().map(|open| open.name.clone()) {
            self.ask_for_name_of(before, window, cx);
        }
    }

    /// Asks for a new name. The key appears on the right side, so the user sees which key
    /// changes.
    pub(super) fn ask_for_name_of(
        &mut self,
        before: KeyName,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let is_ready = self.can_change_key(&before) && self.settle(window, cx);
        if !is_ready || !self.open_key(before.clone(), window, cx) {
            return;
        }
        let name = self.pending.new_name(&before).unwrap_or(&before);
        let text = bytes::write_line(&name.0);
        let name = cx.new(|cx| InputState::new(window, cx).default_value(text));
        name.update(cx, |name, cx| name.select_all(window, cx));
        let focus = name.focus_handle(cx);
        let tab = cx.weak_entity();
        let form = cx.new(|cx| NameForm {
            tab: tab.clone(),
            before,
            _subscription: cx.observe(&name, |_, _, cx| cx.notify()),
            name,
        });
        let read = form.clone();
        Dialog::new("Rename the key", "Rename")
            .ready_when({
                let form = form.clone();
                move |cx| form.read(cx).read(cx).is_ok()
            })
            .open(
                form,
                Some(focus),
                move |window, cx| {
                    let before = read.read(cx).before.clone();
                    let Ok(name) = read.read(cx).read(cx) else {
                        return false;
                    };
                    let name = name.unwrap_or_else(|| before.clone());
                    let _ = tab.update(cx, |tab, cx| tab.rename(before, name, window, cx));
                    true
                },
                window,
                cx,
            );
    }

    /// Asks how long the server keeps the open key.
    pub fn ask_for_expiry(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(name) = self.open.as_ref().map(|open| open.name.clone()) {
            self.ask_for_expiry_of(name, window, cx);
        }
    }

    /// Asks how long the server keeps a key. The key appears on the right side.
    pub(super) fn ask_for_expiry_of(
        &mut self,
        name: KeyName,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let is_ready = self.can_change_key(&name) && self.settle(window, cx);
        if !is_ready || !self.open_key(name.clone(), window, cx) {
            return;
        }
        let created = self.pending.created(&name).map(|(_, time)| time);
        let changed = created.or_else(|| self.pending.expiry(&name));
        let time = changed.unwrap_or_else(|| self.remaining(&name, now(cx)));
        let before = time.map(period::write);
        let text = before.clone().unwrap_or_default();
        let input = cx.new(|cx| {
            InputState::new(window, cx)
                .default_value(text)
                .placeholder(EXPIRY_EXAMPLE)
        });
        input.update(cx, |input, cx| input.select_all(window, cx));
        // The field is visible only for a key with a time.
        let focus = time.map(|_| input.focus_handle(cx));
        let form = cx.new(|cx| ExpiryForm {
            name: name.clone(),
            has_end: time.is_some(),
            before,
            _subscription: cx.observe(&input, |_, _, cx| cx.notify()),
            time: input,
        });
        let (tab, read) = (cx.weak_entity(), form.clone());
        Dialog::new("Change the expiry", "Change")
            .ready_when({
                let form = form.clone();
                move |cx| form.read(cx).read(cx).is_ok()
            })
            .open(
                form,
                focus,
                move |window, cx| {
                    let Ok(time) = read.read(cx).read(cx) else {
                        return false;
                    };
                    if let Some(time) = time {
                        let _ = tab.update(cx, |tab, cx| {
                            tab.set_expiry(name.clone(), time, window, cx);
                        });
                    }
                    true
                },
                window,
                cx,
            );
    }

    /// Asks for a new key.
    pub fn ask_for_key(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.settle(window, cx) {
            self.open_form("New key", None, window, cx);
        }
    }

    /// Asks for a new element of the open key.
    pub fn ask_for_element(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let kind = self.open_kind();
        let has_elements = !super::elements::columns(kind).is_empty();
        let Some(name) = self.open.as_ref().map(|open| open.name.clone()) else {
            return;
        };
        if has_elements && self.can_edit() && self.settle(window, cx) {
            self.open_form(add_label(kind), Some((name, kind)), window, cx);
        }
    }

    fn open_form(
        &mut self,
        title: &'static str,
        element: Option<(KeyName, KeyKind)>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let tab = cx.weak_entity();
        let form = cx.new(|cx| Form::new(tab.clone(), element, window, cx));
        let focus = form.read(cx).first_focus(cx);
        let (ready, read) = (form.clone(), form.clone());
        Dialog::new(title, "Add")
            .ready_when(move |cx| ready.read(cx).read(cx).is_ok())
            .open(
                form,
                Some(focus),
                move |window, cx| {
                    let Ok(change) = read.read(cx).read(cx) else {
                        return false;
                    };
                    let _ = tab.update(cx, |tab, cx| {
                        if matches!(change, KeyChange::Create { .. }) {
                            tab.create(change, window, cx);
                        } else {
                            tab.add_element(change, window, cx);
                        }
                    });
                    true
                },
                window,
                cx,
            );
    }

    /// Returns the key in the form that the app read last.
    fn known_key(&self, name: &KeyName) -> Option<&Key> {
        let open = self.open.as_ref().filter(|open| open.name == *name);
        open.and_then(|open| open.key.as_ref())
            .or_else(|| self.scan.key(name))
    }

    /// Returns the time until the server deletes a key.
    pub(super) fn remaining(&self, name: &KeyName, now: Instant) -> Option<Duration> {
        self.known_key(name)?.remaining(now)
    }

    /// Returns whether a key can get another name and another time.
    pub(super) fn can_change_key(&self, name: &KeyName) -> bool {
        let is_gone = |open: &OpenKey| open.name == *name && open.is_gone;
        let is_read = self.known_key(name).is_some_and(|key| !key.is_gone)
            && !self.open.as_ref().is_some_and(is_gone);
        (is_read || self.pending.created(name).is_some()) && !self.pending.is_deleted(name)
    }
}

/// Returns the words for the command that adds an element.
pub fn add_label(kind: KeyKind) -> &'static str {
    match kind {
        KeyKind::Hash => "Add field",
        KeyKind::Stream => "Add entry",
        _ => "Add element",
    }
}
