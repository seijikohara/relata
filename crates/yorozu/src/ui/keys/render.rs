//! The layout of the tab with the keys.

mod value;

use gpui_kit::{
    AnyElement, Context, InteractiveElement as _, IntoElement, ParentElement as _, Render, Role,
    SharedString, StatefulInteractiveElement as _, Styled as _, TestSupportExt as _, Window,
    component::{
        ActiveTheme as _, Disableable as _, Sizable as _, StyledExt as _,
        button::{Button, ButtonVariants as _},
        empty::EmptyContent,
        h_flex,
        input::Input,
        menu::{DropdownMenu as _, PopupMenuItem},
        resizable::{h_resizable, resizable_panel},
        spinner::Spinner,
        tab::{Tab, TabBar},
        v_flex,
    },
    div,
    prelude::FluentBuilder as _,
    px,
};
use yorozu_core::KeyKind;

use super::{
    KeysTab, Reading,
    export::Exported,
    list::{EXPIRY_WIDTH, ListView, SIZE_WIDTH},
};
use crate::{
    actions::{
        DeleteRows, EditCell, Export, InsertRow, ROWS_CONTEXT, RedoChange, Refresh, ReviewChanges,
        UndoChange, WINDOW_CONTEXT, dispatch,
    },
    assets::IconName,
    format,
    theme::{BODY, pending_color},
    ui::{
        elements::{banner, caption, empty, icon_button, quiet_icon, reading},
        grid::tabular_figures,
    },
};

const LIST_WIDTH: f32 = 420.;
const LIST_WIDTHS: (f32, f32) = (300., 720.);
const HEADER_HEIGHT: f32 = 44.;
const TOOLBAR_HEIGHT: f32 = 36.;
const FOOTER_HEIGHT: f32 = 28.;
/// The height of the band with the changes.
const CHANGES_HEIGHT: f32 = 44.;
/// The types for the condition. An unknown type has no command for the condition.
const KINDS: [KeyKind; 7] = KeyKind::CREATABLE;

/// Returns the text of the condition for the type.
fn kind_name(kind: Option<&KeyKind>) -> SharedString {
    kind.map_or("All types", KeyKind::name).to_owned().into()
}

impl KeysTab {
    fn set_kind(&mut self, kind: Option<KeyKind>, window: &mut Window, cx: &mut Context<Self>) {
        self.kind = kind;
        self.read_keys(window, cx);
    }

    fn render_conditions(&self, cx: &mut Context<Self>) -> AnyElement {
        let tab = cx.weak_entity();
        let selected = self.kind;
        let label = kind_name(selected.as_ref());
        let kinds = Button::new("kind")
            .outline()
            .small()
            .label(label)
            .dropdown_caret(true)
            .tooltip("Select the type of the keys")
            .dropdown_menu(move |menu, _, _| {
                let kinds = std::iter::once(None).chain(KINDS.map(Some));
                kinds.fold(menu, |menu, kind| {
                    let tab = tab.clone();
                    let name = kind_name(kind.as_ref());
                    menu.item(PopupMenuItem::new(name).checked(kind == selected).on_click(
                        move |_, window, cx| {
                            let _ = tab.update(cx, |tab, cx| tab.set_kind(kind, window, cx));
                        },
                    ))
                })
            });
        h_flex()
            .flex_none()
            .h(px(HEADER_HEIGHT))
            .gap_2()
            .px_3()
            .border_b_1()
            .border_color(cx.theme().border)
            .child(
                div().flex_1().min_w_0().child(
                    Input::new(&self.pattern)
                        .small()
                        .prefix(quiet_icon(IconName::Search, cx))
                        .aria_label("Condition for the names"),
                ),
            )
            .child(kinds)
            .into_any_element()
    }

    fn render_toolbar(&self, cx: &mut Context<Self>) -> AnyElement {
        h_flex()
            .flex_none()
            .h(px(TOOLBAR_HEIGHT))
            .gap_0p5()
            .px_3()
            .child(
                TabBar::new("list-view")
                    .segmented()
                    .small()
                    .selected_index(usize::from(self.view == ListView::Tree))
                    .on_click(cx.listener(|this, index: &usize, _, cx| {
                        let view = if *index == 0 {
                            ListView::List
                        } else {
                            ListView::Tree
                        };
                        this.set_view(view, cx);
                    }))
                    .child(Tab::new().label("List"))
                    .child(Tab::new().label("Tree")),
            )
            .child(div().flex_1())
            .child(
                Button::new("new-key")
                    .ghost()
                    .small()
                    .icon(IconName::Plus)
                    .label("New key")
                    .tooltip("Add a key")
                    .on_click(cx.listener(|this, _, window, cx| this.ask_for_key(window, cx))),
            )
            .child(
                icon_button("refresh", IconName::RefreshCw, "Refresh")
                    .loading(self.scan.reading.is_running())
                    .tooltip_with_action("Read the keys again", &Refresh, Some(WINDOW_CONTEXT))
                    .on_click(dispatch(Refresh)),
            )
            .child(
                icon_button("export", IconName::Download, "Export")
                    .disabled(self.export.is_some() || self.scan.keys.is_empty())
                    .tooltip_with_action(
                        "Write the selected or the read keys to a file",
                        &Export,
                        Some(WINDOW_CONTEXT),
                    )
                    .on_click(cx.listener(|this, _, window, cx| this.export(window, cx))),
            )
            .into_any_element()
    }

    fn render_titles(&self, cx: &mut Context<Self>) -> AnyElement {
        let title = |text: &'static str| caption(text, cx).font_medium();
        h_flex()
            .flex_none()
            .gap_1p5()
            .py_1()
            .pl_3()
            .pr(px(13.))
            .border_b_1()
            .border_color(cx.theme().border)
            .child(title("Name").flex_1())
            .child(
                title("Expires in")
                    .flex_none()
                    .w(px(EXPIRY_WIDTH))
                    .text_right(),
            )
            .child(title("Size").flex_none().w(px(SIZE_WIDTH)).text_right())
            .into_any_element()
    }

    /// Shows why the last request has no result.
    fn render_scan_problem(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let (icon, color, text) = match &self.scan.reading {
            Reading::Failed(error) => (IconName::CircleAlert, cx.theme().red, error.clone()),
            Reading::Stopped => (
                IconName::Square,
                cx.theme().muted_foreground,
                SharedString::from("You stopped the search."),
            ),
            _ => return None,
        };
        let content = h_flex()
            .flex_1()
            .min_w_0()
            .gap_2()
            .child(div().flex_1().min_w_0().child(text))
            .child(
                Button::new("retry")
                    .outline()
                    .xsmall()
                    .label("Read again")
                    .on_click(cx.listener(|this, _, window, cx| this.read_keys(window, cx))),
            );
        Some(banner(icon, color, content, cx).into_any_element())
    }

    fn render_keys(&self, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        if !self.rows.is_empty() {
            return self.render_list(window, cx);
        }
        let content = match &self.scan.reading {
            Reading::First(_) => return reading("Reading the keys…", cx).into_any_element(),
            Reading::More(_) => return reading("Searching for keys…", cx).into_any_element(),
            Reading::Failed(_) | Reading::Stopped => return div().into_any_element(),
            Reading::Done if self.scan.next.is_some() => {
                let explanation =
                    "The server examined only a part of the keys. Read more to continue.";
                empty(
                    IconName::Search,
                    "No key meets the conditions yet",
                    Some(explanation.into()),
                )
            }
            Reading::Done if self.scan.has_condition() => {
                let explanation = "Change the name or the type above.";
                empty(
                    IconName::Search,
                    "No key meets the conditions",
                    Some(explanation.into()),
                )
            }
            Reading::Done => {
                let add = Button::new("first-key")
                    .outline()
                    .small()
                    .label("New key")
                    .on_click(cx.listener(|this, _, window, cx| this.ask_for_key(window, cx)));
                let title = "This database has no keys";
                empty(IconName::KeyRound, title, Some("Add the first key.".into()))
                    .content(EmptyContent::new().child(add))
            }
        };
        div()
            .id("keys")
            .size_full()
            .track_focus(&self.list_focus)
            .child(content)
            .into_any_element()
    }

    fn render_list_footer(&self, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme();
        let selected = self.selection.len();
        let is_running = self.scan.reading.is_running();
        let summary = SharedString::from(if selected > 1 {
            let count = format::count(self.selected_keys().len(), "key");
            format!("{count} selected")
        } else {
            self.scan.summary(self.total(cx))
        });
        h_flex()
            .id("keys-footer")
            .role(Role::Status)
            .aria_label(summary.clone())
            .test_support()
            .flex_none()
            .h(px(FOOTER_HEIGHT))
            .gap_2()
            .px_3()
            .border_t_1()
            .border_color(theme.border)
            .bg(theme.sidebar)
            .font_features(tabular_figures())
            .child(caption(summary, cx).min_w_0().truncate())
            .child(div().flex_1())
            .when(is_running, |this| {
                this.child(Spinner::new().xsmall()).child(
                    Button::new("stop-keys")
                        .ghost()
                        .xsmall()
                        .label("Stop")
                        .on_click(cx.listener(|this, _, _, _| this.stop_keys())),
                )
            })
            .when(!is_running && self.scan.next.is_some(), |this| {
                this.child(
                    Button::new("more-keys")
                        .ghost()
                        .xsmall()
                        .label("Read more")
                        .tooltip("Examine the next keys of the database")
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.read_more_keys(window, cx);
                        })),
                )
            })
            .into_any_element()
    }
}

impl KeysTab {
    /// Shows the changes that the database does not have yet.
    fn render_changes(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        if self.pending.is_empty() {
            return None;
        }
        let color = pending_color(cx);
        let changes = SharedString::from(self.describe_changes());
        Some(
            h_flex()
                .id("pending-changes")
                .role(Role::Status)
                .aria_label(changes.clone())
                .test_support()
                .flex_none()
                .h(px(CHANGES_HEIGHT))
                .gap_2()
                .px_4()
                .border_t_1()
                .border_color(color.opacity(0.5))
                .bg(color.opacity(0.13))
                .text_size(BODY)
                .child(div().flex_none().size_2().rounded_full().bg(color))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .font_medium()
                        .child(changes),
                )
                .child(
                    Button::new("discard")
                        .ghost()
                        .small()
                        .label("Discard")
                        .tooltip("Discard the changes. ⌘Z returns them.")
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.discard_pending(window, cx);
                        })),
                )
                .child(
                    Button::new("review")
                        .primary()
                        .small()
                        .label("Review…")
                        .tooltip_with_action(
                            "See the commands before they run",
                            &ReviewChanges,
                            Some(WINDOW_CONTEXT),
                        )
                        .on_click(cx.listener(|this, _, window, cx| this.review(window, cx))),
                )
                .into_any_element(),
        )
    }

    /// Shows how many keys the file has.
    fn render_export(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let export = self.export.as_ref()?;
        let mut text = match export.content {
            Exported::Keys { done, total } => {
                let total = format::count(total, "key");
                let done = format::digits(done as usize);
                format!("Exporting {total}, {done} finished.")
            }
            Exported::Value => "Saving the value.".to_owned(),
        };
        if matches!(export.content, Exported::Keys { .. }) && !self.pending.is_empty() {
            text.push_str(" The file does not contain the changes that you did not apply.");
        }
        let text = SharedString::from(text);
        Some(
            h_flex()
                .id("exporting")
                .role(Role::Status)
                .aria_label(text.clone())
                .test_support()
                .flex_none()
                .h(px(CHANGES_HEIGHT))
                .gap_2()
                .px_4()
                .border_t_1()
                .border_color(cx.theme().border)
                .text_size(BODY)
                .child(Spinner::new().small())
                .child(div().flex_1().min_w_0().truncate().child(text))
                .child(
                    Button::new("stop-export")
                        .outline()
                        .small()
                        .label("Stop")
                        .on_click(cx.listener(|this, _, _, _| this.stop_export())),
                )
                .into_any_element(),
        )
    }
}

impl Render for KeysTab {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.watch_clock(window, cx);
        let list = v_flex()
            .size_full()
            .min_w_0()
            .child(self.render_conditions(cx))
            .child(self.render_toolbar(cx))
            .child(self.render_titles(cx))
            .children(self.render_scan_problem(cx))
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .key_context(ROWS_CONTEXT)
                    .on_action(cx.listener(|this, _: &InsertRow, window, cx| {
                        this.ask_for_key(window, cx);
                    }))
                    .on_action(cx.listener(|this, _: &DeleteRows, window, cx| {
                        this.delete_selected(window, cx);
                    }))
                    .on_action(cx.listener(|this, _: &UndoChange, window, cx| {
                        this.step_changes(true, window, cx);
                    }))
                    .on_action(cx.listener(|this, _: &RedoChange, window, cx| {
                        this.step_changes(false, window, cx);
                    }))
                    .child(self.render_keys(window, cx)),
            )
            .child(self.render_list_footer(cx));
        let value = div()
            .size_full()
            .min_w_0()
            .key_context(ROWS_CONTEXT)
            .on_action(cx.listener(|this, _: &EditCell, window, cx| this.edit_value(window, cx)))
            .on_action(cx.listener(|this, _: &InsertRow, window, cx| {
                this.ask_for_element(window, cx);
            }))
            .on_action(cx.listener(|this, _: &DeleteRows, window, cx| {
                this.delete_elements(window, cx);
            }))
            .on_action(cx.listener(|this, _: &UndoChange, window, cx| {
                this.step_changes(true, window, cx);
            }))
            .on_action(cx.listener(|this, _: &RedoChange, window, cx| {
                this.step_changes(false, window, cx);
            }))
            .child(self.render_value(cx));
        v_flex()
            .size_full()
            .child(
                div().flex_1().min_h_0().child(
                    h_resizable("keys-and-value")
                        .child(
                            resizable_panel()
                                .size(px(LIST_WIDTH))
                                .size_range(px(LIST_WIDTHS.0)..px(LIST_WIDTHS.1))
                                .child(list),
                        )
                        .child(resizable_panel().child(value)),
                ),
            )
            .children(self.render_export(cx))
            .children(self.render_changes(cx))
    }
}
