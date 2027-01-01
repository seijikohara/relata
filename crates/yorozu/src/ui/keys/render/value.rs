//! The layout of the open key on the right side.

use gpui_kit::{
    AnyElement, Context, InteractiveElement as _, IntoElement, ParentElement as _, Rems, Role,
    SharedString, StatefulInteractiveElement as _, Styled as _, TestSupportExt as _,
    component::{
        ActiveTheme as _, Disableable as _, Sizable as _, StyledExt as _,
        button::{Button, ButtonVariants as _},
        empty::EmptyContent,
        h_flex,
        input::Input,
        resizable::{resizable_panel, v_resizable},
        scroll::ScrollableElement as _,
        spinner::Spinner,
        tooltip::Tooltip,
        v_flex,
    },
    div,
    prelude::FluentBuilder as _,
    px, rems,
};
use yorozu_core::{KeyItems, KeyKind};

use super::{HEADER_HEIGHT, TOOLBAR_HEIGHT};
use crate::{
    actions::{InsertRow, NewEditor, ROWS_CONTEXT, dispatch},
    assets::IconName,
    format,
    theme::{TITLE, pending_color},
    ui::{
        elements::{
            announced, banner, button_caption, caption, empty, empty_rows, icon_button, quiet_icon,
            readable, reading, status_bar, top_bar,
        },
        grid::tabular_figures,
        keys::{
            KeysTab, Reading,
            dialogs::add_label,
            elements::columns,
            list::{kind_mark, shorten},
            period,
            scan::now,
            size,
            value::OpenKey,
        },
    },
};

const VIEWER_HEIGHT: f32 = 220.;
const VIEWER_HEIGHTS: (f32, f32) = (110., 800.);
const FILTER_WIDTH: f32 = 240.;
/// The smallest height of the elements, or of a value without elements.
const CONTENT_HEIGHT: Rems = rems(9.);
/// The smallest height of the elements with the value of the selected element.
const ELEMENTS_AND_VALUE_HEIGHT: Rems = rems(18.);

/// Returns the word for the elements of a type.
fn noun(kind: KeyKind) -> &'static str {
    match kind {
        KeyKind::Hash => "field",
        KeyKind::Stream => "entry",
        _ => "element",
    }
}

fn count(number: usize, kind: KeyKind) -> String {
    match (number, kind) {
        (1, _) | (_, KeyKind::Hash) => format::count(number, noun(kind)),
        (_, KeyKind::Stream) => format!("{} entries", format::digits(number)),
        _ => format::count(number, noun(kind)),
    }
}

impl KeysTab {
    pub(super) fn render_value(&self, cx: &mut Context<Self>) -> AnyElement {
        let Some(open) = &self.open else {
            let explanation =
                "The value appears here. You can change it before the server receives it.";
            return empty(IconName::KeyRound, "Select a key", Some(explanation.into()))
                .into_any_element();
        };
        // The text of the user stays on the screen, even if its value does not exist any more.
        let has_text = self.viewer.read(cx).is_editing();
        let content = if open.is_gone && has_text {
            self.viewer.clone().into_any_element()
        } else if open.is_gone {
            let explanation = "The time of the key ended, or another client deleted or renamed it.";
            let read = Button::new("read-list")
                .outline()
                .small()
                .label("Read the keys again")
                .on_click(cx.listener(|this, _, window, cx| this.refresh(window, cx)));
            empty(
                IconName::KeyRound,
                "This key does not exist any more",
                Some(explanation.into()),
            )
            .content(EmptyContent::new().child(read))
            .into_any_element()
        } else {
            self.render_content(open, cx)
        };
        v_flex()
            .size_full()
            .min_w_0()
            .child(self.render_key_header(open, cx))
            .children(self.render_value_problem(open, cx))
            .child(div().flex_1().min_h_0().child(content))
            .into_any_element()
    }

    fn render_key_header(&self, open: &OpenKey, cx: &mut Context<Self>) -> AnyElement {
        let new_name = self.pending.new_name(&open.name);
        let name = shorten(&new_name.unwrap_or(&open.name).0);
        let is_deleted = self.pending.is_deleted(&open.name);
        let is_created = self.pending.created(&open.name).is_some();
        let can_change = self.can_change_key(&open.name);
        let kind = self.open_kind();
        let is_known = is_created || open.key.is_some();
        let state = if is_deleted {
            Some("Deleted")
        } else if is_created {
            Some("New")
        } else {
            new_name.is_some().then_some("Renamed")
        };
        let deletion = if is_deleted { "Keep" } else { "Delete" };
        let tooltip = name.clone();
        let heading = div()
            .id("key-name")
            .role(Role::Heading)
            .aria_label(name.clone())
            .test_support()
            .min_w_0()
            .truncate()
            .text_size(TITLE)
            .font_semibold()
            .when(is_deleted || open.is_gone, |this| this.line_through())
            .tooltip(move |window, cx| Tooltip::new(tooltip.clone()).build(window, cx))
            .child(name);
        top_bar(HEADER_HEIGHT, cx)
            .child(
                h_flex()
                    .max_w_full()
                    .gap_2()
                    .when(is_known, |this| this.child(kind_mark(kind, cx)))
                    .child(heading)
                    .children(
                        state.map(|state| {
                            caption(state, cx).flex_none().text_color(pending_color(cx))
                        }),
                    )
                    .child(
                        icon_button("rename-key", IconName::Pencil, "Rename the key")
                            .disabled(!can_change)
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.ask_for_name(window, cx);
                            })),
                    ),
            )
            .child(
                Button::new("delete-key")
                    .ml_auto()
                    .outline()
                    .small()
                    .label(deletion)
                    .disabled(open.is_gone || !is_known)
                    .tooltip(if is_deleted {
                        "Keep the key"
                    } else {
                        "Delete the key after your review"
                    })
                    .on_click(cx.listener(|this, _, window, cx| this.delete_open_key(window, cx))),
            )
            .into_any_element()
    }

    /// Shows the time, the size, and the memory of the key.
    fn render_facts(&self, open: &OpenKey, cx: &mut Context<Self>) -> AnyElement {
        let kind = self.open_kind();
        let created = self.pending.created(&open.name);
        let changed = self
            .pending
            .expiry(&open.name)
            .or(created.map(|(_, time)| time));
        let expiry = match changed {
            Some(Some(time)) => format!("Expires {} after the change", period::write(time)),
            Some(None) => "Never expires".to_owned(),
            None => match open.remaining(now(cx)) {
                Some(time) => format!("Expires in {}", period::write(time)),
                None => "Never expires".to_owned(),
            },
        };
        let entry = open.key.as_ref().map(|key| &key.entry);
        let length = match created {
            Some((KeyItems::Text(_) | KeyItems::Json(_) | KeyItems::Unknown, _)) => None,
            Some((items, _)) => Some(count(items.len(), kind)),
            None => entry
                .and_then(|entry| entry.length)
                .map(|length| match kind {
                    KeyKind::Text => size(length),
                    KeyKind::Json | KeyKind::Unknown(_) | KeyKind::Hidden => {
                        format!("Size {}", format::digits(length as usize))
                    }
                    _ => count(length as usize, kind),
                }),
        };
        let memory = entry
            .and_then(|entry| entry.memory)
            .map(|memory| format!("{} of memory", size(memory)));
        let facts = [Some(expiry.clone()), length.clone(), memory.clone()];
        let facts: Vec<String> = facts.into_iter().flatten().collect();
        top_bar(TOOLBAR_HEIGHT, cx)
            .id("key-facts")
            .role(Role::Group)
            .aria_label(facts.join(", "))
            .test_support()
            .gap_x_3()
            .font_features(tabular_figures())
            .child(caption(kind.name().to_owned(), cx).flex_none())
            .child(
                Button::new("change-expiry")
                    .ghost()
                    .xsmall()
                    .icon(IconName::Clock)
                    .label(expiry)
                    .disabled(!self.can_change_key(&open.name))
                    .when(changed.is_some() && created.is_none(), |this| {
                        this.text_color(pending_color(cx))
                    })
                    .tooltip("Change the time until the server deletes the key")
                    .on_click(cx.listener(|this, _, window, cx| this.ask_for_expiry(window, cx))),
            )
            .children(length.map(|length| button_caption(length, cx).flex_none()))
            .children(memory.map(|memory| button_caption(memory, cx).flex_none()))
            .into_any_element()
    }

    fn render_value_problem(&self, open: &OpenKey, cx: &mut Context<Self>) -> Option<AnyElement> {
        let (icon, color, text) = match &open.reading {
            Reading::Failed(error) => (IconName::CircleAlert, cx.theme().red, error.clone()),
            Reading::Stopped => (
                IconName::Square,
                cx.theme().muted_foreground,
                SharedString::from("You stopped the request."),
            ),
            _ => return None,
        };
        let content = h_flex()
            .flex_1()
            .min_w_0()
            .gap_2()
            .child(div().flex_1().min_w_0().child(readable(text)))
            .child(
                Button::new("retry-value")
                    .outline()
                    .xsmall()
                    .label("Read again")
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.read_value(true, window, cx);
                    })),
            );
        Some(banner(icon, color, content, cx).into_any_element())
    }
}

/// Explains why the window does not show the value.
fn render_unknown(kind: KeyKind) -> AnyElement {
    let (icon, title, explanation) = match kind {
        KeyKind::Hidden => (
            IconName::Lock,
            "You have no permission to read the key".to_owned(),
            "The administrator of the server can add the permission to your user.",
        ),
        kind => (
            IconName::Layers,
            format!("Yorozu does not know the type {}", kind.name()),
            "Open a console, and read the key with the commands of its extension.",
        ),
    };
    let open = Button::new("open-console")
        .outline()
        .small()
        .label("Open a console")
        .on_click(dispatch(NewEditor));
    empty(icon, title, Some(explanation.into()))
        .content(EmptyContent::new().child(open))
        .into_any_element()
}

impl KeysTab {
    fn render_content(&self, open: &OpenKey, cx: &mut Context<Self>) -> AnyElement {
        let is_created = self.pending.created(&open.name).is_some();
        if !is_created && open.key.is_none() {
            return match &open.reading {
                Reading::First(_) => v_flex()
                    .size_full()
                    .child(div().flex_1().child(reading("Reading the value…", cx)))
                    .child(self.render_value_footer(open, cx))
                    .into_any_element(),
                _ => div().into_any_element(),
            };
        }
        let kind = self.open_kind();
        let has_value = !matches!(kind, KeyKind::Unknown(_) | KeyKind::Hidden);
        let has_elements = !columns(kind).is_empty();
        let height = if has_elements && self.viewer.read(cx).shown().is_some() {
            ELEMENTS_AND_VALUE_HEIGHT
        } else {
            CONTENT_HEIGHT
        };
        let content = if !has_value && !self.viewer.read(cx).is_editing() {
            render_unknown(kind)
        } else if !has_elements {
            self.viewer.clone().into_any_element()
        } else {
            self.render_elements(open, kind, cx)
        };
        v_flex()
            .size_full()
            .child(
                // In a low window, the user can scroll to the value below the facts.
                div().flex_1().min_h_0().child(
                    v_flex()
                        .size_full()
                        .overflow_y_scrollbar()
                        .child(self.render_facts(open, cx))
                        .child(
                            // The size of the content must not change the size of its place.
                            div()
                                .relative()
                                .flex_1()
                                .min_h(height)
                                .child(div().absolute().inset_0().child(content)),
                        ),
                ),
            )
            .child(self.render_value_footer(open, cx))
            .into_any_element()
    }

    fn render_elements(&self, open: &OpenKey, kind: KeyKind, cx: &mut Context<Self>) -> AnyElement {
        let has_filter = !self.filter.read(cx).value().trim().is_empty();
        // The server can have more elements that contain the text.
        let note = (has_filter && open.next.is_some()).then(|| {
            let read = count(open.items.len(), kind);
            let text = format!("Only the {read} that Yorozu read");
            button_caption(text.clone(), cx)
                .id("filter-note")
                .role(Role::Status)
                .aria_label(text)
                .test_support()
                .min_w_0()
        });
        let toolbar = h_flex()
            .flex_none()
            .flex_wrap()
            .min_h(px(TOOLBAR_HEIGHT))
            .py_1()
            .gap_x_2()
            .gap_y_1()
            .px_3()
            .child(
                div().w(px(FILTER_WIDTH)).max_w_full().child(
                    Input::new(&self.filter)
                        .id("filter-elements")
                        .small()
                        .cleanable(true)
                        .prefix(quiet_icon(IconName::ListFilter, cx))
                        .aria_label("Filter the elements that Yorozu read"),
                ),
            )
            .children(note)
            .child(
                Button::new("add-element")
                    .ml_auto()
                    .ghost()
                    .small()
                    .icon(IconName::Plus)
                    .label(add_label(kind))
                    .disabled(!self.can_edit())
                    .tooltip_with_action("Add to the key", &InsertRow, Some(ROWS_CONTEXT))
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.ask_for_element(window, cx);
                    })),
            );
        let is_empty = self.elements.is_empty();
        let elements =
            div()
                .relative()
                .size_full()
                .child(self.grid.clone())
                .when(is_empty, |this| {
                    let text = if has_filter {
                        "No element contains the text."
                    } else {
                        "Yorozu did not read an element yet."
                    };
                    this.child(empty_rows(text))
                });
        let has_value = self.viewer.read(cx).shown().is_some();
        v_flex()
            .size_full()
            .child(toolbar)
            .child(
                div().flex_1().min_h_0().child(
                    v_resizable("elements-and-value")
                        .child(resizable_panel().child(elements))
                        .child(
                            resizable_panel()
                                .visible(has_value)
                                .size(px(VIEWER_HEIGHT))
                                .size_range(px(VIEWER_HEIGHTS.0)..px(VIEWER_HEIGHTS.1))
                                .child(
                                    div()
                                        .size_full()
                                        .border_t_1()
                                        .border_color(cx.theme().border)
                                        .child(self.viewer.clone()),
                                ),
                        ),
                ),
            )
            .into_any_element()
    }

    /// Shows how much of the value the app read.
    fn render_value_footer(&self, open: &OpenKey, cx: &mut Context<Self>) -> AnyElement {
        let kind = self.open_kind();
        let is_running = open.reading.is_running();
        let read = match &open.items {
            KeyItems::Text(text) => Some(size(text.len() as u64)),
            KeyItems::Json(_) | KeyItems::Unknown => None,
            items => Some(count(items.len(), kind)),
        };
        let summary: Option<SharedString> = read.map(|read| {
            let length = open.key.as_ref().and_then(|key| key.entry.length);
            match (open.next.is_some(), length) {
                (false, _) => format!("All {read} read"),
                (true, Some(length)) if kind == KeyKind::Text => {
                    format!("{read} of {} read", size(length))
                }
                (true, Some(length)) => {
                    format!("{read} of {} read", format::digits(length as usize))
                }
                (true, None) => format!("{read} read"),
            }
            .into()
        });
        let text = summary.clone().unwrap_or_default();
        let summary = summary.map(|summary| button_caption(summary, cx).min_w_0());
        let end = h_flex()
            .when(is_running, |this| {
                this.child(Spinner::new().xsmall()).child(
                    Button::new("stop-value")
                        .ghost()
                        .xsmall()
                        .label("Stop")
                        .on_click(cx.listener(|this, _, _, _| this.stop_elements())),
                )
            })
            .when(!is_running && open.next.is_some(), |this| {
                this.child(
                    Button::new("more-elements")
                        .ghost()
                        .xsmall()
                        .label("Read more")
                        .tooltip("Read the next part of the value")
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.read_more_elements(window, cx);
                        })),
                )
            });
        let bar = status_bar(h_flex().children(summary), end);
        announced("value-footer", text, bar).into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_number_of_elements_has_its_noun() {
        assert_eq!(count(1, KeyKind::Stream), "1 entry");
        assert_eq!(count(1_240, KeyKind::Stream), "1,240 entries");
        assert_eq!(count(3, KeyKind::Hash), "3 fields");
        assert_eq!(count(0, KeyKind::Set), "0 elements");
    }
}
