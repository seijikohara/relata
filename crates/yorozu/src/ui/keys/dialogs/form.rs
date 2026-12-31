//! The fields for a new key and for a new element.

use gpui_kit::{
    AnyElement, App, AppContext as _, Context, Entity, FocusHandle, Focusable as _, IntoElement,
    ParentElement as _, Render, SharedString, Styled as _, Subscription, WeakEntity, Window,
    component::{
        Sizable as _,
        input::{Input, InputState, Textarea, TextareaState},
        tab::{Tab, TabBar},
        v_flex,
    },
    prelude::FluentBuilder as _,
    px,
};
use yorozu_core::{Data, KeyChange, KeyItems, KeyKind, KeyName, StreamEntry};

use super::{EXPIRY_EXAMPLE, note};
use crate::ui::{
    dialogs::field,
    keys::{KeysTab, bytes, edits::score, json, period},
};

const TEXT_HEIGHT: f32 = 120.;

/// A field with a text that is not possible.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Place {
    Name,
    First,
    Second,
    Text,
    Expiry,
}

/// The fields. A new element needs neither a name nor a type.
pub struct Form {
    tab: WeakEntity<KeysTab>,
    /// The key that gets an element, or `None` for a new key.
    key: Option<KeyName>,
    kind: KeyKind,
    name: Entity<InputState>,
    /// The name of a field, or the value of an element.
    first: Entity<InputState>,
    /// The value of a field, or the score.
    second: Entity<InputState>,
    /// The value of a text or of a document.
    text: Entity<TextareaState>,
    /// Whether the element becomes the first one of the list.
    is_first: bool,
    expiry: Entity<InputState>,
    _subscriptions: Vec<Subscription>,
}

impl Form {
    pub fn new(
        tab: WeakEntity<KeysTab>,
        element: Option<(KeyName, KeyKind)>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let mut input =
            |placeholder| cx.new(|cx| InputState::new(window, cx).placeholder(placeholder));
        let inputs = [
            input("session:42"),
            input(""),
            input(""),
            input(EXPIRY_EXAMPLE),
        ];
        let text = cx.new(|cx| TextareaState::new(window, cx));
        let mut subscriptions = vec![cx.observe(&text, |_, _, cx| cx.notify())];
        for input in &inputs {
            subscriptions.push(cx.observe(input, |_, _, cx| cx.notify()));
        }
        let [name, first, second, expiry] = inputs;
        let (key, kind) = element.map_or((None, KeyKind::Text), |(name, kind)| (Some(name), kind));
        Self {
            tab,
            key,
            kind,
            name,
            first,
            second,
            text,
            is_first: false,
            expiry,
            _subscriptions: subscriptions,
        }
    }

    pub fn first_focus(&self, cx: &App) -> FocusHandle {
        if self.key.is_none() {
            self.name.focus_handle(cx)
        } else {
            self.first.focus_handle(cx)
        }
    }

    /// Returns the change, or the first field with a problem.
    pub fn read(&self, cx: &App) -> Result<KeyChange, SharedString> {
        self.check(cx).map_err(|(_, problem)| problem)
    }

    fn check(&self, cx: &App) -> Result<KeyChange, (Place, SharedString)> {
        let at = |place| move |problem: String| (place, SharedString::from(problem));
        if let Some(name) = &self.key {
            return self.element(name.clone(), cx);
        }
        let name = bytes::read(&self.name.read(cx).value()).map_err(at(Place::Name))?;
        let name = KeyName(name);
        let problem = self.tab.read_with(cx, |tab, _| tab.name_problem(&name));
        if let Ok(Some(problem)) = problem {
            return Err((Place::Name, problem));
        }
        let items = self.items(cx)?;
        let expiry = self.expiry.read(cx).value();
        let expires_in = if expiry.trim().is_empty() {
            None
        } else {
            Some(period::parse(&expiry).map_err(at(Place::Expiry))?)
        };
        Ok(KeyChange::Create {
            name,
            items,
            expires_in,
        })
    }

    /// Returns the first elements of a new key.
    fn items(&self, cx: &App) -> Result<KeyItems, (Place, SharedString)> {
        let at = |place| move |problem: String| (place, SharedString::from(problem));
        let first = || bytes::read(&self.first.read(cx).value()).map_err(at(Place::First));
        let second = || bytes::read(&self.second.read(cx).value()).map_err(at(Place::Second));
        let text = self.text.read(cx).value();
        Ok(match self.kind {
            KeyKind::Text => KeyItems::Text(bytes::read(&text).map_err(at(Place::Text))?),
            KeyKind::Json => {
                let document = Data::parse(&text)
                    .map_err(|problem| (Place::Text, SharedString::from(problem.message)))?;
                if !json::is_json(&document) {
                    let problem = "JSON has no form for one of the values.";
                    return Err((Place::Text, problem.into()));
                }
                KeyItems::Json(document)
            }
            KeyKind::List => KeyItems::List(vec![first()?]),
            KeyKind::Set => KeyItems::Set(vec![first()?]),
            KeyKind::SortedSet => {
                let score = score(&self.second.read(cx).value()).map_err(at(Place::Second))?;
                KeyItems::SortedSet(vec![(first()?, score)])
            }
            KeyKind::Hash => KeyItems::Hash(vec![(first()?, second()?)]),
            KeyKind::Stream => KeyItems::Stream(vec![StreamEntry {
                // The server assigns the identifier.
                id: String::new(),
                fields: vec![(first()?, second()?)],
            }]),
            KeyKind::Unknown(_) | KeyKind::Hidden => KeyItems::Unknown,
        })
    }

    /// Returns the change that adds the element to the key.
    fn element(&self, name: KeyName, cx: &App) -> Result<KeyChange, (Place, SharedString)> {
        let items = self.items(cx)?;
        let (change, first) = match items {
            KeyItems::List(mut items) => {
                let item = items.remove(0);
                let is_first = self.is_first;
                let push = KeyChange::Push {
                    name,
                    item,
                    is_first,
                };
                return Ok(push);
            }
            KeyItems::Stream(mut entries) => {
                let fields = entries.remove(0).fields;
                return Ok(KeyChange::AddEntry { name, fields });
            }
            KeyItems::Set(mut items) => {
                let member = items.remove(0);
                let change = KeyChange::SetMember {
                    name,
                    member: member.clone(),
                    is_member: true,
                };
                (change, member)
            }
            KeyItems::SortedSet(mut items) => {
                let (member, score) = items.remove(0);
                let change = KeyChange::SetScore {
                    name,
                    member: member.clone(),
                    before: None,
                    after: Some(score),
                };
                (change, member)
            }
            KeyItems::Hash(mut items) => {
                let (field, value) = items.remove(0);
                let change = KeyChange::SetField {
                    name,
                    field: field.clone(),
                    before: None,
                    after: Some(value),
                };
                (change, field)
            }
            KeyItems::Text(_) | KeyItems::Json(_) | KeyItems::Unknown => {
                return Err((Place::First, "The key has no elements.".into()));
            }
        };
        let has_element = self.tab.read_with(cx, |tab, _| tab.has_element(&first));
        if has_element.unwrap_or_default() {
            return Err((Place::First, "The key has the element already.".into()));
        }
        Ok(change)
    }
}

impl Form {
    /// Shows a field with one line, and its problem.
    fn render_input(
        &self,
        label: &'static str,
        input: &Entity<InputState>,
        place: Place,
        explanation: &'static str,
        problem: Option<&(Place, SharedString)>,
        cx: &App,
    ) -> gpui_kit::Div {
        // A field without a text is not wrong yet.
        let is_empty = input.read(cx).value().is_empty();
        let problem = problem.filter(|(at, _)| *at == place && !is_empty);
        let problem = problem.map(|(_, problem)| problem.as_ref());
        field(label, Input::new(input).aria_label(label)).child(note(problem, explanation, cx))
    }

    fn render_kinds(&self, cx: &mut Context<Self>) -> AnyElement {
        let selected = KeyKind::CREATABLE
            .iter()
            .position(|kind| *kind == self.kind);
        let kinds = TabBar::new("key-kind")
            .segmented()
            .small()
            .selected_index(selected.unwrap_or_default())
            .on_click(cx.listener(|this, index: &usize, _, cx| {
                this.kind = KeyKind::CREATABLE[*index];
                cx.notify();
            }))
            .children(KeyKind::CREATABLE.map(|kind| Tab::new().label(kind.name())));
        field("Type", kinds).items_start().into_any_element()
    }

    fn render_position(&self, cx: &mut Context<Self>) -> AnyElement {
        let positions = TabBar::new("element-position")
            .segmented()
            .small()
            .selected_index(usize::from(self.is_first))
            .on_click(cx.listener(|this, index: &usize, _, cx| {
                this.is_first = *index == 1;
                cx.notify();
            }))
            .child(Tab::new().label("At the end"))
            .child(Tab::new().label("At the start"));
        field("Position", positions)
            .items_start()
            .into_any_element()
    }

    fn render_value(
        &self,
        problem: Option<&(Place, SharedString)>,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let input = |label, input, place, explanation| {
            self.render_input(label, input, place, explanation, problem, cx)
                .into_any_element()
        };
        let (first, second) = (&self.first, &self.second);
        match self.kind {
            KeyKind::Text | KeyKind::Json => {
                let explanation = if self.kind == KeyKind::Json {
                    "Write a document, such as {\"name\": \"Yuki\"}."
                } else {
                    bytes::LINES_HINT
                };
                let is_empty = self.text.read(cx).value().is_empty();
                let problem = problem.filter(|(at, _)| *at == Place::Text && !is_empty);
                let problem = problem.map(|(_, problem)| problem.as_ref());
                let text = Textarea::new(&self.text)
                    .h(px(TEXT_HEIGHT))
                    .aria_label("Value");
                let text = field("Value", text).child(note(problem, explanation, cx));
                vec![text.into_any_element()]
            }
            KeyKind::List | KeyKind::Set | KeyKind::Unknown(_) | KeyKind::Hidden => {
                vec![input("Value", first, Place::First, bytes::HINT)]
            }
            KeyKind::SortedSet => vec![
                input("Value", first, Place::First, bytes::HINT),
                input(
                    "Score",
                    second,
                    Place::Second,
                    "A number, such as 12.5. The server sorts the elements by it.",
                ),
            ],
            KeyKind::Hash | KeyKind::Stream => vec![
                input("Name of the field", first, Place::First, bytes::HINT),
                input("Value of the field", second, Place::Second, bytes::HINT),
            ],
        }
    }
}

impl Render for Form {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let problem = self.check(cx).err();
        let problem = problem.as_ref();
        let is_new_key = self.key.is_none();
        let value = self.render_value(problem, cx);
        v_flex()
            .gap_4()
            .when(is_new_key, |this| {
                let name =
                    self.render_input("Name", &self.name, Place::Name, bytes::HINT, problem, cx);
                this.child(name).child(self.render_kinds(cx))
            })
            .children(value)
            .when(!is_new_key && self.kind == KeyKind::List, |this| {
                this.child(self.render_position(cx))
            })
            .when(is_new_key, |this| {
                this.child(self.render_input(
                    "Expires in",
                    &self.expiry,
                    Place::Expiry,
                    "The server deletes the key after the time. Without a time, the key stays.",
                    problem,
                    cx,
                ))
            })
    }
}
