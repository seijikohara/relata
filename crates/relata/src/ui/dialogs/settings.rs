//! The settings and the information about the app.

use gpui_kit::{
    App, AppContext as _, Context, Entity, IntoElement, ParentElement as _, Render, SharedString,
    Styled as _, Subscription, Window,
    component::{
        ActiveTheme as _, Disableable as _, Sizable as _, StyledExt as _, WindowExt as _,
        button::{Button, ButtonVariants as _},
        h_flex,
        switch::Switch,
        tab::{Tab, TabBar},
        v_flex,
    },
    div, img,
    prelude::FluentBuilder as _,
    px,
};

use super::{Dialog, hint};
use crate::{
    actions::WEBSITE,
    assets::APP_ICON,
    format,
    model::History,
    settings::{PAGE_SIZES, RESULT_LIMITS, Settings, TEXT_SIZES},
    theme::{BODY, CAPTION, TITLE},
};

const WIDTH: f32 = 580.;
const ABOUT_WIDTH: f32 = 380.;

/// Returns the version of the release, or the version of the crate for a local
/// build. `script/bundle` passes the variables.
fn version() -> String {
    // The workflow passes an empty text without a value.
    let given = |value: Option<&'static str>| value.filter(|value| !value.is_empty());
    let version = given(option_env!("RELATA_VERSION")).unwrap_or(env!("CARGO_PKG_VERSION"));
    match given(option_env!("RELATA_BUILD")) {
        Some(build) => format!("Version {version} ({build})"),
        None => format!("Version {version}"),
    }
}

/// The fields of the settings.
struct Form {
    history: Entity<History>,
    _subscriptions: [Subscription; 2],
}

/// Shows the settings. A change applies at once.
pub fn open(history: &Entity<History>, window: &mut Window, cx: &mut App) {
    let form = cx.new(|cx| Form {
        _subscriptions: [
            cx.observe_global::<Settings>(|_, cx| cx.notify()),
            cx.observe(history, |_, _, cx| cx.notify()),
        ],
        history: history.clone(),
    });
    window.open_dialog(cx, move |dialog, _, _| {
        dialog.title("Settings").w(px(WIDTH)).child(form.clone())
    });
}

/// Shows the version of the app.
pub fn about(window: &mut Window, cx: &mut App) {
    window.open_dialog(cx, |dialog, _, cx| {
        let muted = cx.theme().muted_foreground;
        dialog.w(px(ABOUT_WIDTH)).child(
            v_flex()
                .items_center()
                .gap_2()
                .py_4()
                .child(img(APP_ICON).size_20())
                .child(div().text_size(TITLE).font_semibold().child("Relata"))
                .child(div().text_size(BODY).text_color(muted).child(version()))
                .child(
                    Button::new("website")
                        .link()
                        .small()
                        .label("Relata on GitHub")
                        .on_click(|_, _, cx| cx.open_url(WEBSITE)),
                )
                .child(
                    div()
                        .text_size(CAPTION)
                        .text_color(muted)
                        .child(concat!("License: ", env!("CARGO_PKG_LICENSE"))),
                ),
        )
    });
}

impl Form {
    fn clear_history(&self, window: &mut Window, cx: &mut App) {
        let history = self.history.clone();
        let count = history.read(cx).runs().len();
        Dialog::new("Clear the SQL history?", "Clear")
            .dangerous()
            .confirm(
                format!(
                    "Relata deletes {} from the history. The open SQL editors stay the same.",
                    format::count(count, "statement")
                ),
                move |_, cx| {
                    history.update(cx, |history, cx| {
                        history.clear();
                        cx.notify();
                    });
                },
                window,
                cx,
            );
    }
}

impl Render for Form {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let values = Settings::get(cx).clone();
        v_flex()
            .gap_4()
            .child(setting(
                "Rows per page of a table",
                "Relata reads the next page when you scroll to the end.",
                numbers(
                    "page-size",
                    &PAGE_SIZES,
                    values.page_size(),
                    |values, size| {
                        values.page_size = size;
                    },
                ),
                cx,
            ))
            .child(setting(
                "Rows of an SQL result",
                "A longer result pauses, and continues with a button.",
                numbers(
                    "result-limit",
                    &RESULT_LIMITS,
                    values.result_limit(),
                    |values, limit| values.result_limit = limit,
                ),
                cx,
            ))
            .child(setting(
                "Uppercase keywords",
                "The command Format writes SELECT instead of select.",
                Switch::new("uppercase")
                    .checked(values.uppercase_keywords)
                    .on_click(|checked: &bool, _, cx| {
                        Settings::update(cx, |values| values.uppercase_keywords = *checked);
                    }),
                cx,
            ))
            .child(setting(
                "SQL history",
                "Relata keeps the last 1,000 statements in a file on this Mac.",
                Button::new("clear-history")
                    .outline()
                    .small()
                    .label("Clear…")
                    .disabled(self.history.read(cx).runs().is_empty())
                    .on_click(cx.listener(|this, _, window, cx| this.clear_history(window, cx))),
                cx,
            ))
            .child(setting(
                "Text size",
                "Press ⌘+ and ⌘− to change the size at any time.",
                h_flex()
                    .gap_1()
                    .child(
                        Button::new("smaller")
                            .outline()
                            .small()
                            .label("−")
                            .accessibility_label("Smaller text")
                            .on_click(|_, _, cx| {
                                Settings::update(cx, |values| values.change_text_size(false));
                            }),
                    )
                    .child(
                        div()
                            .w_10()
                            .text_center()
                            .text_size(BODY)
                            .when(!TEXT_SIZES.contains(&values.text_size), |this| {
                                this.text_color(cx.theme().muted_foreground)
                            })
                            .child(SharedString::from(values.text_size.to_string())),
                    )
                    .child(
                        Button::new("larger")
                            .outline()
                            .small()
                            .label("+")
                            .accessibility_label("Larger text")
                            .on_click(|_, _, cx| {
                                Settings::update(cx, |values| values.change_text_size(true));
                            }),
                    ),
                cx,
            ))
    }
}

/// Shows one choice from a list of numbers.
fn numbers(
    id: &'static str,
    choices: &'static [usize],
    selected: usize,
    set: fn(&mut crate::settings::Values, usize),
) -> impl IntoElement {
    let position = choices.iter().position(|choice| *choice == selected);
    TabBar::new(id)
        .segmented()
        .small()
        .selected_index(position.unwrap_or_default())
        .on_click(move |index: &usize, _, cx| {
            let choice = choices[*index];
            Settings::update(cx, |values| set(values, choice));
        })
        .children(
            choices
                .iter()
                .map(|choice| Tab::new().label(format::digits(*choice))),
        )
}

/// Shows the name of a setting on the left of its control.
fn setting(
    name: &'static str,
    explanation: &'static str,
    control: impl IntoElement,
    cx: &App,
) -> impl IntoElement {
    h_flex()
        .gap_4()
        .child(
            v_flex()
                .flex_1()
                .min_w_0()
                .gap_0p5()
                .child(div().text_size(BODY).font_medium().child(name))
                .child(hint(explanation, cx)),
        )
        .child(div().flex_none().child(control))
}
