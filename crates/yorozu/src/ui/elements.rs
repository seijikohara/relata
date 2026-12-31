//! Small elements that several parts of the window share.

use gpui_kit::{
    App, ClipboardItem, Div, ElementId, Hsla, InteractiveElement as _, IntoElement,
    ParentElement as _, Rems, Role, SharedString, StatefulInteractiveElement as _, Styled as _,
    Window,
    component::{
        ActiveTheme as _, Icon, Sizable as _, StyledExt as _, WindowExt as _,
        alert::{Alert, AlertVariant},
        button::{Button, ButtonVariants as _},
        empty::{Empty, EmptyDescription, EmptyHeader, EmptyMedia, EmptyMediaVariant, EmptyTitle},
        h_flex,
        notification::{Notification, NotificationType},
        spinner::Spinner,
        tag::Tag,
    },
    div, px, relative, rems,
};

use crate::{
    assets::IconName,
    theme::{BODY, CAPTION, TITLE},
};

/// The widest line of an explanation.
const EXPLANATION_WIDTH: Rems = rems(27.5);

/// Shows text in the font for code.
pub fn code(text: impl Into<SharedString>, cx: &App) -> Div {
    div()
        .font_family(cx.theme().mono_font_family.clone())
        .child(text.into())
}

/// Shows secondary information.
pub fn caption(text: impl Into<SharedString>, cx: &App) -> Div {
    div()
        .text_size(CAPTION)
        .text_color(cx.theme().muted_foreground)
        .child(text.into())
}

/// Shows an icon in the color of secondary information.
pub fn quiet_icon(icon: IconName, cx: &App) -> Icon {
    Icon::new(icon)
        .small()
        .text_color(cx.theme().muted_foreground)
}

/// Shows a short state, such as "Protected".
pub fn tag(text: impl Into<SharedString>, color: Hsla) -> Tag {
    Tag::custom(color.opacity(0.08), color, color.opacity(0.4))
        .small()
        .flex_none()
        .max_w_64()
        .overflow_hidden()
        .text_size(CAPTION)
        .child(div().min_w_0().truncate().child(text.into()))
}

/// Explains in the middle of a page why the page is empty, or what the user can do.
pub fn empty(
    icon: IconName,
    title: impl Into<SharedString>,
    explanation: Option<SharedString>,
) -> Empty {
    let title = title.into();
    // The component `EmptyTitle` has no role for VoiceOver.
    let heading = div().id(title.clone()).role(Role::Heading).child(title);
    let header = EmptyHeader::new()
        .max_w(EXPLANATION_WIDTH)
        .media(
            EmptyMedia::new()
                .with_variant(EmptyMediaVariant::Icon)
                .child(Icon::new(icon)),
        )
        .title(EmptyTitle::new().text_size(TITLE).child(heading));
    Empty::new().size_full().header(match explanation {
        Some(text) => header.description(empty_description(text)),
        None => header,
    })
}

/// Returns the explanation of an area without content.
pub fn empty_description(text: impl Into<SharedString>) -> EmptyDescription {
    EmptyDescription::new().text_size(BODY).child(text.into())
}

/// Explains below the column titles of a table why the table has no rows.
pub fn empty_rows(text: impl Into<SharedString>) -> Div {
    div()
        .absolute()
        .top(px(56.))
        .left_0()
        .right_0()
        .px_4()
        .child(empty_description(text))
}

/// Shows that a page reads its content. The component `Spinner` has no text.
pub fn reading(text: impl Into<SharedString>, cx: &App) -> Div {
    h_flex()
        .size_full()
        .items_center()
        .justify_center()
        .gap_2()
        .text_size(BODY)
        .text_color(cx.theme().muted_foreground)
        .child(Spinner::new().small())
        .child(text.into())
}

/// Shows an important state above the content of a page. The text must also name the state.
pub fn alert(
    id: impl Into<ElementId>,
    icon: IconName,
    variant: AlertVariant,
    text: impl Into<SharedString>,
) -> Alert {
    boxed_alert(id, icon, variant, text)
        .banner()
        .flex_none()
        .px_4()
        .border_x_0()
        .border_t_0()
}

/// Shows an important state between the other parts of a dialog.
pub fn boxed_alert(
    id: impl Into<ElementId>,
    icon: IconName,
    variant: AlertVariant,
    text: impl Into<SharedString>,
) -> Alert {
    Alert::new(id, text.into())
        .with_variant(variant)
        .icon(Icon::new(icon))
        .small()
        .text_size(BODY)
        .line_height(relative(1.45))
}

/// Shows a fact about the content of a page. The user does not have to act.
pub fn note(
    id: impl Into<ElementId>,
    icon: IconName,
    text: impl Into<SharedString>,
    cx: &App,
) -> Alert {
    alert(id, icon, AlertVariant::Default, text)
        .py_1p5()
        .text_size(CAPTION)
        .text_color(cx.theme().muted_foreground)
}

/// Shows an important state with the buttons that answer it. The component `Alert` accepts
/// only a text.
pub fn banner(icon: IconName, color: Hsla, content: impl IntoElement, cx: &App) -> Div {
    h_flex()
        .flex_none()
        .min_h_10()
        .gap_2()
        .px_4()
        .py_1p5()
        .border_b_1()
        .border_color(cx.theme().border)
        .bg(color.opacity(0.08))
        .text_size(BODY)
        .child(Icon::new(icon).small().text_color(color))
        .child(content)
}

/// Shows the title and the commands of a page or of a part of it.
pub fn header(title: impl Into<SharedString>, cx: &App) -> Div {
    let title = title.into();
    h_flex()
        .flex_none()
        .h_10()
        .gap_2()
        .px_4()
        .border_b_1()
        .border_color(cx.theme().border)
        .child(
            div()
                .id(title.clone())
                .role(Role::Heading)
                .text_size(BODY)
                .font_semibold()
                .child(title),
        )
}

/// Returns a button with only an icon. The tooltip and VoiceOver use `label`.
pub fn icon_button(
    id: impl Into<ElementId>,
    icon: IconName,
    label: impl Into<SharedString>,
) -> Button {
    let label = label.into();
    Button::new(id)
        .ghost()
        .small()
        .icon(Icon::new(icon))
        .accessibility_label(label.clone())
        .tooltip(label)
}

/// Copies a text, and confirms the copy.
pub fn copy(text: impl Into<String>, name: &str, window: &mut Window, cx: &mut App) {
    struct Copied;
    cx.write_to_clipboard(ClipboardItem::new_string(text.into()));
    window.push_notification(
        Notification::new()
            .id::<Copied>()
            .with_type(NotificationType::Success)
            .message(format!("Copied {name}")),
        cx,
    );
}
