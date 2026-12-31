//! The page without a connection.

use gpui_kit::{
    Context, InteractiveElement as _, IntoElement, ParentElement as _, Role,
    StatefulInteractiveElement as _, Styled as _,
    component::{
        ActiveTheme as _, StyledExt as _,
        button::{Button, ButtonVariants as _},
        h_flex, v_flex,
    },
    div, px, relative,
};

use super::{
    Shell,
    elements::{caption, quiet_icon},
};
use crate::{
    actions::{AddConnection, OpenFile, WINDOW_CONTEXT, dispatch},
    assets::IconName,
    theme::{BODY, TITLE},
};

const WIDTH: f32 = 480.;

impl Shell {
    pub(super) fn render_welcome(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let theme = cx.theme();
        v_flex()
            .size_full()
            .items_center()
            .justify_center()
            .p_6()
            .child(
                v_flex()
                    .w_full()
                    .max_w(px(WIDTH))
                    .gap_6()
                    .child(
                        v_flex()
                            .gap_1()
                            .child(
                                div()
                                    .id("title")
                                    .role(Role::Heading)
                                    .text_size(TITLE)
                                    .font_semibold()
                                    .child("Add a connection"),
                            )
                            .child(
                                div()
                                    .text_size(BODY)
                                    .line_height(relative(1.5))
                                    .text_color(theme.muted_foreground)
                                    .child(
                                        "Yorozu reads and changes PostgreSQL, MySQL, SQL Server, \
                                         and SQLite databases. The Keychain of macOS keeps the \
                                         passwords.",
                                    ),
                            ),
                    )
                    .child(
                        h_flex()
                            .gap_2()
                            .child(
                                Button::new("add")
                                    .primary()
                                    .icon(IconName::Plus)
                                    .label("Add a connection…")
                                    .tooltip_with_action(
                                        "Enter the address of a server",
                                        &AddConnection,
                                        Some(WINDOW_CONTEXT),
                                    )
                                    .on_click(dispatch(AddConnection)),
                            )
                            .child(
                                Button::new("open")
                                    .outline()
                                    .icon(IconName::Database)
                                    .label("Open a SQLite file…")
                                    .tooltip_with_action(
                                        "Select a file on this Mac",
                                        &OpenFile,
                                        Some(WINDOW_CONTEXT),
                                    )
                                    .on_click(dispatch(OpenFile)),
                            ),
                    )
                    .child(
                        h_flex()
                            .h_20()
                            .justify_center()
                            .gap_2()
                            .rounded(theme.radius)
                            .border_1()
                            .border_dashed()
                            .border_color(theme.border)
                            .child(quiet_icon(IconName::Database, cx))
                            .child(caption("Or drop a SQLite file anywhere in this window", cx)),
                    ),
            )
    }
}
