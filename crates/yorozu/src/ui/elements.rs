//! Small elements that several parts of the window share.

use std::panic::Location;

use gpui_kit::{
    AnyElement, App, ClickEvent, ClipboardItem, Div, ElementId, Entity, Hsla, InteractiveElement,
    Interactivity, IntoElement, ParentElement as _, Pixels, Rems, RenderOnce, Role, SharedString,
    StatefulInteractiveElement, Styled as _, TestSupportExt as _, Text, Window,
    component::{
        ActiveTheme as _, Icon, Sizable as _, StyledExt as _, WindowExt as _,
        alert::{Alert, AlertVariant},
        button::{Button, ButtonVariants as _},
        empty::{
            Empty, EmptyContent, EmptyDescription, EmptyHeader, EmptyMedia, EmptyMediaVariant,
            EmptyTitle,
        },
        h_flex,
        input::{Editor, EditorState},
        notification::{Notification, NotificationType},
        scroll::ScrollableElement as _,
        spinner::Spinner,
        status_bar::StatusBar,
        table::{Table, TableBody, TableCell, TableHeader, TableRow},
        tag::Tag,
        tooltip::Tooltip,
        v_flex,
    },
    div, px, relative, rems,
};

use super::grid::tabular_figures;
use crate::{
    actions::{ReviewChanges, WINDOW_CONTEXT},
    assets::IconName,
    theme::{BODY, CAPTION, TITLE, pending_color},
};

/// The widest line of an explanation.
const EXPLANATION_WIDTH: Rems = rems(27.5);

/// The space for the focus ring of a button. The component `StatusBar` cuts its content.
const FOCUS_RING: Pixels = px(3.);
/// The distance between a bar and its content, without the space for the focus ring.
const BAR_PADDING: Pixels = px(13.);
/// The distance in a bar below a list or an editor with a smaller padding.
pub const NARROW_BAR_PADDING: Pixels = px(9.);

/// Creates a text that VoiceOver reads, unless the text is empty. GPUI creates no accessibility
/// node for a plain string.
///
/// The place of the call identifies the text. A call that runs several times needs a parent
/// with a different ID each time. The functions below that show a text have the same rule.
#[track_caller]
pub fn readable(text: impl Into<SharedString>) -> Text {
    let text = text.into();
    if text.is_empty() {
        Text::new_inaccessible(text)
    } else {
        Text::new(ElementId::CodeLocation(*Location::caller()), text)
    }
}

/// Gives a button a description for VoiceOver.
pub trait Described {
    /// Sets the text that VoiceOver reads after the name.
    fn accessibility_description(self, description: impl Into<SharedString>) -> Self;
}

impl Described for Button {
    fn accessibility_description(mut self, description: impl Into<SharedString>) -> Self {
        // The button of the library has no such method. Its tooltip also sets the
        // description, but the tooltip is visible.
        struct Node<'a>(&'a mut Button);

        impl InteractiveElement for Node<'_> {
            fn interactivity(&mut self) -> &mut Interactivity {
                self.0.interactivity()
            }
        }

        impl StatefulInteractiveElement for Node<'_> {}

        Node(&mut self).aria_description(description);
        self
    }
}

/// Returns the description of an element that opens and closes. macOS has no attribute for
/// `aria_expanded`, so VoiceOver reads only a text.
pub fn open_state(is_open: bool) -> &'static str {
    if is_open { "Expanded" } else { "Collapsed" }
}

/// Shows text in the font for code.
#[track_caller]
pub fn code(text: impl Into<SharedString>, cx: &App) -> Div {
    code_style(cx).child(readable(text))
}

/// Creates a [`code`] inside an element with a name, such as a button or a row.
///
/// VoiceOver reads only the name and the description of such an element. The caller adds the
/// text to one of them.
pub fn button_code(text: impl Into<SharedString>, cx: &App) -> Div {
    code_style(cx).child(text.into())
}

fn code_style(cx: &App) -> Div {
    div().font_family(cx.theme().mono_font_family.clone())
}

/// Shows an editor for code.
///
/// The usual text size of the library is a number of pixels, so it does not follow the
/// settings.
pub fn code_editor(state: &Entity<EditorState>) -> Editor {
    Editor::new(state).h_full().text_size(BODY)
}

/// Shows secondary information.
#[track_caller]
pub fn caption(text: impl Into<SharedString>, cx: &App) -> Div {
    caption_style(cx).child(readable(text))
}

/// Creates a [`caption`] inside an element with a name, such as a button or a row. The caller
/// adds the text to the name or to the description.
pub fn button_caption(text: impl Into<SharedString>, cx: &App) -> Div {
    caption_style(cx).child(text.into())
}

fn caption_style(cx: &App) -> Div {
    div()
        .text_size(CAPTION)
        .text_color(cx.theme().muted_foreground)
}

/// Shows an icon in the color of secondary information.
pub fn quiet_icon(icon: IconName, cx: &App) -> Icon {
    Icon::new(icon)
        .small()
        .text_color(cx.theme().muted_foreground)
}

/// Shows a short state, such as "Protected".
#[track_caller]
pub fn tag(text: impl Into<SharedString>, color: Hsla) -> Tag {
    tag_with(readable(text), color)
}

/// Creates a [`tag`] inside an element with a name, such as a button or a row. The caller adds
/// the text to the name or to the description.
pub fn button_tag(text: impl Into<SharedString>, color: Hsla) -> Tag {
    tag_with(text.into(), color)
}

fn tag_with(text: impl IntoElement, color: Hsla) -> Tag {
    Tag::custom(color.opacity(0.08), color, color.opacity(0.4))
        .small()
        .flex_none()
        .max_w_64()
        .overflow_hidden()
        .text_size(CAPTION)
        .child(div().min_w_0().truncate().child(text))
}

/// Explains in the middle of a page why the page is empty, or what the user can do.
pub fn empty(
    icon: IconName,
    title: impl Into<SharedString>,
    explanation: Option<SharedString>,
) -> EmptyPage {
    let header = EmptyHeader::new()
        .max_w(EXPLANATION_WIDTH)
        .media(
            EmptyMedia::new()
                .with_variant(EmptyMediaVariant::Icon)
                .child(Icon::new(icon)),
        )
        .title(empty_title(title));
    EmptyPage::new(match explanation {
        Some(text) => header.description(empty_description(text)),
        None => header,
    })
}

/// A page without content. The user can scroll it if the area is low.
#[derive(IntoElement)]
pub struct EmptyPage(Empty);

impl EmptyPage {
    pub fn new(header: EmptyHeader) -> Self {
        Self(Empty::new().p_4().header(header))
    }

    /// Adds the commands below the explanation.
    pub fn content(self, content: EmptyContent) -> Self {
        Self(self.0.content(content))
    }
}

impl RenderOnce for EmptyPage {
    fn render(self, _: &mut Window, _: &mut App) -> impl IntoElement {
        // The component `Empty` has a flexible height, which must not be less than its content.
        v_flex()
            .size_full()
            .overflow_y_scrollbar()
            .child(self.0.flex_shrink_0())
    }
}

/// Returns the title of an area without content. The component `EmptyTitle` has no role for
/// VoiceOver.
pub fn empty_title(title: impl Into<SharedString>) -> EmptyTitle {
    let title = title.into();
    let heading = div()
        .id(title.clone())
        .role(Role::Heading)
        .aria_label(title.clone())
        .test_support()
        .child(title);
    EmptyTitle::new().text_size(TITLE).child(heading)
}

/// Returns the explanation of an area without content.
pub fn empty_description(text: impl Into<SharedString>) -> EmptyDescription {
    let text = div().id("explanation").test_support().child(readable(text));
    EmptyDescription::new().text_size(BODY).child(text)
}

/// Explains below the column titles of a table why the table has no rows.
pub fn empty_rows(text: impl Into<SharedString>) -> Div {
    div()
        .absolute()
        .top(px(56.))
        .left_0()
        .right_0()
        .px_4()
        .text_center()
        .child(empty_description(text))
}

/// Shows the parts of a structure below their title. The rows have no cells to select.
pub fn facts(
    id: impl Into<ElementId>,
    name: impl Into<SharedString>,
    header: Option<TableHeader>,
    rows: impl IntoIterator<Item = TableRow>,
    cx: &App,
) -> Table {
    Table::new()
        .id(id)
        .accessibility_label(name)
        .small()
        .border_y_1()
        .border_color(cx.theme().table_row_border)
        .text_size(BODY)
        .children(header)
        .child(TableBody::new().children(rows))
}

/// Returns a cell with a text. A long text continues on the next line. `weight` is the part of
/// the row, compared with the other cells.
#[track_caller]
pub fn fact(text: impl Into<SharedString>, weight: f32) -> TableCell {
    TableCell::new()
        .min_w_0()
        .flex_basis(relative(weight))
        .child(div().flex_1().min_w_0().child(readable(text)))
}

/// Shows that a page reads its content. The component `Spinner` has no text.
#[track_caller]
pub fn reading(text: impl Into<SharedString>, cx: &App) -> Div {
    h_flex()
        .size_full()
        .items_center()
        .justify_center()
        .gap_2()
        .text_size(BODY)
        .text_color(cx.theme().muted_foreground)
        .child(Spinner::new().small())
        .child(readable(text))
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
        // A long text must not push the buttons out of the window.
        .child(div().flex_1().min_w_0().child(content))
}

/// Returns a bar for the names and the commands of a page or of a part of it. The parts that do
/// not fit continue on the next line.
pub fn top_bar(height: f32, cx: &App) -> Div {
    h_flex()
        .flex_none()
        .flex_wrap()
        .min_h(px(height))
        .py_1()
        .gap_x_2()
        .gap_y_1()
        .px_4()
        .border_b_1()
        .border_color(cx.theme().border)
}

/// Returns the group of commands at the end of a [`top_bar`].
pub fn bar_end() -> Div {
    h_flex()
        .ml_auto()
        .max_w_full()
        .flex_wrap()
        .justify_end()
        .gap_y_1()
}

/// Shows the name of a place below its `root`. The tooltip has the end of a long name.
pub fn place_name(root: Option<&str>, name: &str, cx: &App) -> impl IntoElement + use<> {
    let root = root.map(|root| format!("{root}."));
    let whole = format!("{}{name}", root.as_deref().unwrap_or_default());
    let muted = cx.theme().muted_foreground;
    h_flex()
        .id("place-name")
        .role(Role::Heading)
        .aria_label(whole.clone())
        .test_support()
        .min_w_0()
        .max_w_full()
        .text_size(TITLE)
        .tooltip(move |window, cx| Tooltip::new(whole.clone()).build(window, cx))
        .children(root.map(|root| div().flex_none().text_color(muted).child(root)))
        .child(
            div()
                .min_w_0()
                .truncate()
                .font_semibold()
                .child(SharedString::from(name.to_owned())),
        )
}

/// Shows the state of a page, with small buttons. `state` fills the line, and `end` stays at
/// the end of the line. The parts of `state` that do not fit continue on the next line.
pub fn status_bar(state: Div, end: Div) -> StatusBar {
    let part = |part: Div| part.gap_3().p(FOCUS_RING);
    StatusBar::new()
        .flex_none()
        // The bar keeps its height when a button appears.
        .min_h_7()
        .py_0()
        .px(BAR_PADDING)
        .text_size(CAPTION)
        .font_features(tabular_figures())
        .child(part(state).w_full().min_w_0().flex_wrap().gap_y_0())
        .right(part(end))
}

/// Shows a task of the user, with the buttons that end it.
pub fn command_bar(state: Div, end: Div) -> StatusBar {
    let part = |part: Div| part.gap_2().p(FOCUS_RING);
    StatusBar::new()
        .flex_none()
        .py_1p5()
        .px(BAR_PADDING)
        .child(part(state).w_full().min_w_0())
        .right(part(end))
}

/// Lets VoiceOver read the text of a bar when it changes. The component `StatusBar` has no
/// role.
pub fn announced(
    id: &'static str,
    text: impl Into<SharedString>,
    bar: StatusBar,
) -> impl IntoElement {
    div()
        .id(id)
        .role(Role::Status)
        .aria_label(text.into())
        .test_support()
        .flex_none()
        .child(bar)
}

/// Shows the changes that the database does not have yet. `review_hint` explains the button
/// that opens the review.
pub fn changes_bar(
    text: impl Into<SharedString>,
    review_hint: &'static str,
    on_discard: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    on_review: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    cx: &App,
) -> AnyElement {
    let text = text.into();
    let color = pending_color(cx);
    let state = h_flex()
        .text_size(BODY)
        .text_color(cx.theme().foreground)
        .child(div().flex_none().size_2().rounded_full().bg(color))
        .child(div().min_w_0().truncate().font_medium().child(text.clone()));
    let discard = Button::new("discard")
        .ghost()
        .small()
        .label("Discard")
        .tooltip("Discard the changes. ⌘Z returns them.")
        .on_click(on_discard);
    let review = Button::new("review")
        .primary()
        .small()
        .label("Review…")
        .tooltip_with_action(review_hint, &ReviewChanges, Some(WINDOW_CONTEXT))
        .on_click(on_review);
    let bar = command_bar(state, h_flex().child(discard).child(review))
        .border_color(color.opacity(0.5))
        .bg(color.opacity(0.13));
    announced("pending-changes", text, bar).into_any_element()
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
                .aria_label(title.clone())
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
