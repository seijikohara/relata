//! The settings and the information about the app.

use gpui_kit::{
    App, AppContext as _, Axis, Context, Entity, Focusable as _, InteractiveElement, IntoElement,
    ParentElement as _, Rems, Render, Role, SharedString, StatefulInteractiveElement as _,
    Styled as _, Subscription, TestSupportExt as _, Window,
    component::{
        ActiveTheme as _, Disableable as _, Icon, Sizable as _, StyledExt as _, WindowExt as _,
        button::{Button, ButtonVariants as _},
        dialog::DialogEntrance,
        h_flex,
        label::Label,
        setting::{
            RenderOptions, SettingGroup, SettingItem, SettingPage, Settings as Pages, SettingsState,
        },
        switch::Switch,
        v_flex,
    },
    div, img,
    prelude::FluentBuilder as _,
    px, rems,
};

use super::{Dialog, choice};
use crate::{
    actions::{LargerText, ResetTextSize, SmallerText, WEBSITE, WINDOW_CONTEXT},
    assets::{APP_ICON, IconName},
    format,
    model::History,
    settings::{PAGE_SIZES, RESULT_LIMITS, Settings, Values},
    theme::{BODY, TITLE},
    ui::elements::{caption, readable},
};

const WIDTH: Rems = rems(50.);
const HEIGHT: Rems = rems(26.);
/// The smallest distance between the dialog and the sides of the window.
const MARGIN: f32 = 16.;
/// The height of the title, the margins of the dialog, and the margins of the window.
const HEIGHT_AROUND_PAGES: f32 = 112.;
/// The width of the list with the pages.
const PAGE_LIST_WIDTH: Rems = rems(10.5);
const ABOUT_WIDTH: f32 = 380.;

/// Returns the version of the release, or the version of the crate for a local
/// build. `script/bundle` passes the variables.
fn version() -> String {
    // The workflow passes an empty text without a value.
    let given = |value: Option<&'static str>| value.filter(|value| !value.is_empty());
    let version = given(option_env!("YOROZU_VERSION")).unwrap_or(env!("CARGO_PKG_VERSION"));
    match given(option_env!("YOROZU_BUILD")) {
        Some(build) => format!("Version {version} ({build})"),
        None => format!("Version {version}"),
    }
}

/// The pages of the settings. Every change applies at once.
struct SettingsView {
    pages: Entity<SettingsState>,
    history: Entity<History>,
    _subscriptions: [Subscription; 2],
}

/// Shows the settings.
pub fn open(history: &Entity<History>, window: &mut Window, cx: &mut App) {
    let view = cx.new(|cx| SettingsView {
        pages: cx.new(|cx| SettingsState::new(window, cx)),
        _subscriptions: [
            cx.observe_global::<Settings>(|_, cx| cx.notify()),
            cx.observe(history, |_, _, cx| cx.notify()),
        ],
        history: history.clone(),
    });
    let pages = view.read(cx).pages.clone();
    window.open_dialog(cx, move |dialog, window, _| {
        let space = window.viewport_size().width - px(MARGIN) * 2.;
        dialog
            .title("Settings")
            .w(WIDTH.to_pixels(window.rem_size()).min(space))
            .entrance(DialogEntrance::FadeSlide)
            // The key Return belongs to the search, and must not close the dialog.
            .on_ok(|_, _, _| false)
            .child(view.clone())
    });
    // The dialog takes the focus when it appears for the first time.
    window.defer(cx, move |window, cx| {
        pages.focus_handle(cx).focus(window, cx);
    });
}

/// Adds the commands for the text size to an element with the keyboard focus.
pub fn text_size_commands<E: InteractiveElement>(element: E) -> E {
    element
        .on_action(|_: &LargerText, _, cx| {
            Settings::update(cx, |values| values.change_text_size(true));
        })
        .on_action(|_: &SmallerText, _, cx| {
            Settings::update(cx, |values| values.change_text_size(false));
        })
        .on_action(|_: &ResetTextSize, _, cx| Settings::update(cx, Values::reset_text_size))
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
                .child(
                    div()
                        .text_size(TITLE)
                        .font_semibold()
                        .child(readable("Yorozu")),
                )
                .child(
                    div()
                        .text_size(BODY)
                        .text_color(muted)
                        .child(readable(version())),
                )
                .child(
                    Button::new("website")
                        .link()
                        .small()
                        .label("Yorozu on GitHub")
                        .on_click(|_, _, cx| cx.open_url(WEBSITE)),
                )
                .child(caption(concat!("License: ", env!("CARGO_PKG_LICENSE")), cx)),
        )
    });
}

impl Render for SettingsView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let space = window.viewport_size().height - px(HEIGHT_AROUND_PAGES);
        let height = HEIGHT.to_pixels(window.rem_size()).min(space);
        let theme = cx.theme();
        // The dialog is in front of the content of the window, which has the same commands.
        text_size_commands(div())
            .key_context(WINDOW_CONTEXT)
            .h(height)
            .rounded(theme.radius)
            .border_1()
            .border_color(theme.border)
            .overflow_hidden()
            .child(
                Pages::new("settings")
                    .state(&self.pages)
                    .sidebar_width(PAGE_LIST_WIDTH.to_pixels(window.rem_size()))
                    .page(tables_page(Settings::get(cx)))
                    .page(sql_page(&self.history, cx))
                    .page(appearance_page()),
            )
    }
}

fn tables_page(values: &Values) -> SettingPage {
    page("Tables", IconName::Table2).group(SettingGroup::new().item(select_number(
        "page-size",
        "Rows per page of a table",
        "Yorozu reads the next page when you scroll to the end.",
        &PAGE_SIZES,
        values,
        Values::page_size,
        |values, size| values.page_size = size,
    )))
}

fn sql_page(history: &Entity<History>, cx: &App) -> SettingPage {
    let results = SettingGroup::new().item(select_number(
        "result-limit",
        "Rows of an SQL result",
        "A longer result pauses, and continues with a button.",
        &RESULT_LIMITS,
        Settings::get(cx),
        Values::result_limit,
        |values, limit| values.result_limit = limit,
    ));
    let uppercase = "Uppercase keywords";
    let format = setting(
        uppercase,
        "The command Format writes SELECT instead of select.",
        move |options, cx| {
            Switch::new("check")
                .accessibility_label(uppercase)
                .checked(Settings::get(cx).uppercase_keywords)
                .with_size(options.size())
                .on_click(|is_on: &bool, _, cx| {
                    Settings::update(cx, |values| values.uppercase_keywords = *is_on);
                })
        },
    );
    let is_empty = history.read(cx).runs().is_empty();
    let history = history.clone();
    let clear = setting(
        "SQL history",
        "Yorozu keeps the last 1,000 statements in a file on this Mac.",
        move |_, _| {
            let history = history.clone();
            let button = Button::new("clear-history")
                .outline()
                .small()
                .label("Clear…")
                .disabled(is_empty)
                .on_click(move |_, window, cx| clear_history(&history, window, cx));
            // A narrow page stretches the field.
            h_flex().child(button)
        },
    );
    page("SQL", IconName::FileCode).group(results.item(format).item(clear))
}

fn appearance_page() -> SettingPage {
    page("Appearance", IconName::ALargeSmall).group(SettingGroup::new().item(setting(
        "Text size",
        "Press ⌘+ and ⌘− to change the size at any time.",
        |_, cx| text_size(Settings::get(cx)),
    )))
}

/// Returns a page without the button that resets its settings.
fn page(title: &'static str, icon: IconName) -> SettingPage {
    SettingPage::new(title)
        .icon(Icon::new(icon))
        .resettable(false)
}

/// Returns a setting with a control on the right, or below the texts in a narrow dialog. The
/// title also identifies the setting.
///
/// VoiceOver does not read the description of [`SettingItem::new`]. The function shows the same
/// layout with an accessibility node for each text.
fn setting<E: IntoElement>(
    title: &'static str,
    explanation: impl Into<SharedString>,
    control: impl Fn(&RenderOptions, &App) -> E + 'static,
) -> SettingItem {
    let explanation = explanation.into();
    let words = [SharedString::from(title), explanation.clone()];
    SettingItem::render(move |options, _, cx| {
        let is_narrow = options.layout() == Axis::Vertical;
        let texts = v_flex()
            .map(|this| {
                if is_narrow {
                    this.w_full()
                } else {
                    this.flex_1().max_w_3_5()
                }
            })
            .child(Label::new(title).text_sm())
            .child(
                div()
                    .size_full()
                    .text_sm()
                    .text_color(cx.theme().muted_foreground)
                    .child(readable(explanation.clone())),
            );
        div()
            .w_full()
            .map(|this| {
                if is_narrow {
                    this.v_flex()
                } else {
                    this.h_flex().justify_between()
                }
            })
            .gap_3()
            .child(texts)
            .child(div().id("field").child(control(options, cx)))
    })
    .id(title)
    // The search of the settings compares the words.
    .keywords(words)
}

/// Returns a setting with a few numbers.
fn select_number(
    id: &'static str,
    title: &'static str,
    explanation: &'static str,
    choices: &'static [usize],
    values: &Values,
    get: fn(&Values) -> usize,
    set: fn(&mut Values, usize),
) -> SettingItem {
    let number = get(values);
    let selected = choices.iter().position(|choice| *choice == number);
    // Another version of the app can save a number that is not one of the choices.
    let explanation = if selected.is_some() {
        SharedString::from(explanation)
    } else {
        format!(
            "{explanation} The saved number is {}.",
            format::digits(number)
        )
        .into()
    };
    setting(title, explanation, move |_, _| {
        let numbers = choices.iter().map(|choice| format::digits(*choice));
        choice(id, title, numbers, selected, move |index, _, cx| {
            let choice = choices[*index];
            Settings::update(cx, |values| set(values, choice));
        })
    })
}

/// Shows the text size with the buttons that change it.
fn text_size(values: &Values) -> impl IntoElement + use<> {
    let step = |id: &'static str, sign: &'static str, label: &'static str, is_larger| {
        let mut next = values.clone();
        next.change_text_size(is_larger);
        Button::new(id)
            .outline()
            .small()
            .label(sign)
            .accessibility_label(label)
            .disabled(next == *values)
            .on_click(move |_, _, cx| {
                Settings::update(cx, |values| values.change_text_size(is_larger));
            })
    };
    let is_original = values.text_size == Values::default().text_size;
    h_flex()
        .gap_1()
        .text_size(BODY)
        .child(step("smaller-text", "−", "Smaller text", false))
        .child(
            div()
                .id("text-size")
                .role(Role::Status)
                .aria_label(format!("{} points", values.text_size))
                .test_support()
                .w_10()
                .text_center()
                .child(values.text_size.to_string()),
        )
        .child(step("larger-text", "+", "Larger text", true))
        .child(
            Button::new("reset-text")
                .ghost()
                .small()
                .label("Reset")
                .disabled(is_original)
                .on_click(|_, _, cx| Settings::update(cx, Values::reset_text_size)),
        )
}

fn clear_history(history: &Entity<History>, window: &mut Window, cx: &mut App) {
    let history = history.clone();
    let count = history.read(cx).runs().len();
    Dialog::new("Clear the SQL history?", "Clear")
        .dangerous()
        .confirm(
            format!(
                "Yorozu deletes {} from the history. The open SQL editors stay the same.",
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
