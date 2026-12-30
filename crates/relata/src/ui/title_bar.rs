//! The title bar with the connection, its protection, and the main commands.

use gpui_kit::{
    AnyElement, App, Context, InteractiveElement as _, IntoElement, ParentElement as _,
    SharedString, Styled as _,
    component::{
        ActiveTheme as _, Icon, Sizable as _, StyledExt as _, TitleBar,
        button::{Button, ButtonVariants as _},
        h_flex,
    },
    div,
};

use super::Shell;
use crate::{
    actions::{
        ShowCommands, ShowHistory, ToggleProtection, ToggleSidebar, WINDOW_CONTEXT, dispatch,
    },
    assets::IconName,
    model::Entry,
    settings::Settings,
    theme::{BODY, CAPTION, TITLE_BAR_HEIGHT, connection_color, protected_color},
};

impl Shell {
    pub(super) fn render_title_bar(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let theme = cx.theme();
        let bar = TitleBar::new()
            .h(TITLE_BAR_HEIGHT)
            .bg(theme.sidebar)
            .border_color(theme.border);
        if self.connections().read(cx).entries().is_empty() {
            return bar;
        }
        let entry = self.current_connection(cx);
        let command = |id: &'static str, icon: IconName, label: &'static str| {
            Button::new(id).ghost().small().icon(icon).label(label)
        };
        bar.child(
            h_flex()
                .id("title-bar")
                .size_full()
                .min_w_0()
                .gap_2()
                .pr_3()
                .child(sidebar_button(cx))
                .children(entry.map(|entry| connection_name(entry, cx)))
                .children(entry.and_then(|entry| protection_button(entry, cx)))
                .child(div().flex_1())
                .child(
                    command("history", IconName::RotateCcwClock, "History")
                        .tooltip_with_action(
                            "Statements that ran before",
                            &ShowHistory,
                            Some(WINDOW_CONTEXT),
                        )
                        .on_click(dispatch(ShowHistory)),
                )
                .child(
                    command("commands", IconName::Search, "Search")
                        .tooltip_with_action(
                            "Tables, connections, and commands",
                            &ShowCommands,
                            Some(WINDOW_CONTEXT),
                        )
                        .on_click(dispatch(ShowCommands)),
                ),
        )
    }
}

fn sidebar_button(cx: &App) -> impl IntoElement + use<> {
    let is_hidden = Settings::get(cx).hides_sidebar;
    let label = if is_hidden {
        "Show the sidebar"
    } else {
        "Hide the sidebar"
    };
    Button::new("sidebar")
        .ghost()
        .small()
        .icon(IconName::PanelLeft)
        .accessibility_label(label)
        .tooltip_with_action(label, &ToggleSidebar, Some(WINDOW_CONTEXT))
        .on_click(dispatch(ToggleSidebar))
}

fn connection_name(entry: &Entry, cx: &App) -> AnyElement {
    let theme = cx.theme();
    h_flex()
        .min_w_0()
        .gap_2()
        .child(
            div()
                .flex_none()
                .size_2()
                .rounded_full()
                .bg(connection_color(entry.saved.color, cx)),
        )
        .child(
            div()
                .min_w_0()
                .truncate()
                .text_size(BODY)
                .font_semibold()
                .child(entry.saved.name.clone()),
        )
        .child(
            div()
                .min_w_0()
                .truncate()
                .text_size(CAPTION)
                .text_color(theme.muted_foreground)
                .child(SharedString::from(entry.saved.address())),
        )
        .into_any_element()
}

/// Shows whether a protected connection accepts changes now.
fn protection_button(entry: &Entry, cx: &App) -> Option<AnyElement> {
    if !entry.saved.profile.is_protected {
        return None;
    }
    let color = protected_color(cx);
    let (icon, label, tooltip) = if entry.is_protected() {
        (
            IconName::Lock,
            "Protected".to_owned(),
            "Allow changes for some minutes",
        )
    } else {
        let time = entry.open().and_then(|open| open.remaining_time(cx));
        let minutes = time.unwrap_or_default().as_secs().div_ceil(60);
        (
            IconName::LockOpen,
            format!("Changes allowed for {minutes} min"),
            "Protect the connection now",
        )
    };
    let button = Button::new("protection")
        .ghost()
        .xsmall()
        .border_1()
        .border_color(color.opacity(0.4))
        .bg(color.opacity(0.1))
        .text_color(color)
        .icon(Icon::new(icon).text_color(color))
        .label(label)
        .tooltip_with_action(tooltip, &ToggleProtection, Some(WINDOW_CONTEXT))
        .on_click(dispatch(ToggleProtection));
    Some(button.into_any_element())
}
