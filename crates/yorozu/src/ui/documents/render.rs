//! The layout of a tab with documents.

use gpui_kit::{
    AnyElement, App, Context, InteractiveElement as _, IntoElement, ParentElement as _, Render,
    Role, SharedString, StatefulInteractiveElement as _, Styled as _, TestSupportExt as _, Window,
    component::{
        ActiveTheme as _, Sizable as _, StyledExt as _,
        button::{Button, ButtonVariants as _},
        h_flex,
        resizable::{h_resizable, resizable_panel},
        spinner::Spinner,
        tab::{Tab, TabBar},
        v_flex,
    },
    div,
    prelude::FluentBuilder as _,
    px,
};
use yorozu_core::PlaceKind;

use super::{Count, DocumentsTab, Reading, View};
use crate::{
    actions::{
        DeleteRows, DuplicateRows, EditCell, Export, InsertRow, ROWS_CONTEXT, RedoChange, Refresh,
        ReviewChanges, SetNull, ToggleInspector, UndoChange, WINDOW_CONTEXT, dispatch,
    },
    assets::IconName,
    format,
    settings::Settings,
    theme::{BODY, TITLE, pending_color},
    ui::{
        elements::{Placeholder, badge, banner, caption, quiet_icon, reading},
        grid::tabular_figures,
    },
};

/// The panel is wider than the one of a table, because a document has several levels.
const PANEL_WIDTH: f32 = 340.;
const PANEL_WIDTHS: (f32, f32) = (240., 640.);
const HEADER_HEIGHT: f32 = 44.;
const FOOTER_HEIGHT: f32 = 28.;
/// The height of the band with the changes.
const CHANGES_HEIGHT: f32 = 44.;

impl DocumentsTab {
    /// Returns the number of documents that the sidebar shows.
    fn estimate(&self, cx: &App) -> Option<u64> {
        let open = self.connections.read(cx).store(&self.id)?;
        let mut entries = open.contents().into_iter();
        entries.find(|entry| entry.place == self.place)?.count
    }

    fn render_header(&self, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme();
        let icon_command = |id: &'static str, icon: IconName, label: &'static str| -> Button {
            Button::new(id)
                .ghost()
                .small()
                .icon(icon)
                .accessibility_label(label)
        };
        let is_special = matches!(
            self.place.kind,
            PlaceKind::View | PlaceKind::TimeSeries | PlaceKind::Alias | PlaceKind::DataStream
        );
        let words = self.words;
        // An index of a search engine belongs to no database.
        let root = (self.place.path.len() > 1).then(|| format!("{}.", self.place.root()));
        h_flex()
            .flex_none()
            .h(px(HEADER_HEIGHT))
            .gap_3()
            .px_4()
            .border_b_1()
            .border_color(theme.border)
            .child(
                h_flex()
                    .min_w_0()
                    .text_size(TITLE)
                    .children(root.map(|root| {
                        div()
                            .flex_none()
                            .text_color(theme.muted_foreground)
                            .child(SharedString::from(root))
                    }))
                    .child(
                        div()
                            .min_w_0()
                            .truncate()
                            .font_semibold()
                            .child(SharedString::from(self.place.name().to_owned())),
                    ),
            )
            .when(is_special, |this| {
                this.child(badge(self.place.kind.name(), theme.muted_foreground))
            })
            .children(self.estimate(cx).map(|count| {
                let text = format!("about {} {}s", format::rough(count), words.one);
                caption(text, cx).flex_none()
            }))
            .child(div().flex_1())
            .child(
                TabBar::new("view")
                    .segmented()
                    .small()
                    .selected_index(match self.view {
                        View::Documents => 0,
                        View::Structure => 1,
                    })
                    .on_click(cx.listener(|this, index: &usize, window, cx| {
                        let view = if *index == 0 {
                            View::Documents
                        } else {
                            View::Structure
                        };
                        this.show(view, window, cx);
                    }))
                    .child(Tab::new().label(words.title))
                    .child(Tab::new().label("Structure")),
            )
            .child(
                h_flex()
                    .flex_none()
                    .gap_0p5()
                    .child(
                        icon_command("refresh", IconName::RefreshCw, "Refresh")
                            .loading(self.is_reading())
                            .tooltip_with_action(
                                format!("Read the {}s again", words.one),
                                &Refresh,
                                Some(WINDOW_CONTEXT),
                            )
                            .on_click(dispatch(Refresh)),
                    )
                    .when(self.refusals.insert.is_none(), |this| {
                        this.child(
                            Button::new("add-document")
                                .ghost()
                                .small()
                                .icon(IconName::Plus)
                                .label(words.new)
                                .tooltip_with_action(
                                    format!("Write a new {}", words.one),
                                    &InsertRow,
                                    Some(ROWS_CONTEXT),
                                )
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.insert(window, cx);
                                })),
                        )
                    })
                    .child(
                        Button::new("export")
                            .ghost()
                            .small()
                            .icon(IconName::Download)
                            .label("Export…")
                            .tooltip_with_action(
                                format!("Write the {}s to a file", words.one),
                                &Export,
                                Some(WINDOW_CONTEXT),
                            )
                            .on_click(cx.listener(|this, _, window, cx| this.export(window, cx))),
                    )
                    .child(
                        icon_command("inspector", IconName::PanelRight, "Show or hide the panel")
                            .tooltip_with_action(
                                "Show or hide the panel",
                                &ToggleInspector,
                                Some(WINDOW_CONTEXT),
                            )
                            .on_click(dispatch(ToggleInspector)),
                    ),
            )
            .into_any_element()
    }

    fn read_again(&self, cx: &mut Context<Self>) -> Button {
        Button::new("retry")
            .outline()
            .small()
            .label("Read again")
            .on_click(cx.listener(|this, _, window, cx| this.refresh(window, cx)))
    }

    /// Explains why the table shows no documents.
    fn empty_text(&self) -> String {
        let one = self.words.one;
        if !self.query.filter.trim().is_empty() {
            return format!("No {one}s meet the condition. Change or clear it above.");
        }
        let place = match self.place.kind {
            PlaceKind::Label => "No node has this label.",
            PlaceKind::RelationshipType => "No relationship has this type.",
            PlaceKind::View => "This view has no documents.",
            PlaceKind::TimeSeries => "This time series has no documents.",
            PlaceKind::Index => "This index has no documents.",
            PlaceKind::Alias => "This alias has no documents.",
            PlaceKind::DataStream => "This data stream has no documents.",
            _ => "This collection has no documents.",
        };
        if self.refusals.insert.is_none() {
            format!("{place} Select {} to add the first one.", self.words.new)
        } else {
            place.to_owned()
        }
    }

    fn render_table(&self, cx: &mut Context<Self>) -> AnyElement {
        let has_rows = !self.grid.read(cx).rows(cx).is_empty();
        if self.content.query.is_none() && !has_rows {
            let title = format!("Yorozu cannot read the {}s", self.words.one);
            return match &self.reading {
                Reading::Failed(error) => Placeholder::new(IconName::CircleAlert, title)
                    .explanation(error.clone())
                    .action(self.read_again(cx))
                    .render(cx),
                Reading::Stopped => Placeholder::new(IconName::Braces, "You stopped the request")
                    .explanation(format!("The table has no {}s yet.", self.words.one))
                    .action(self.read_again(cx))
                    .render(cx),
                _ => reading(format!("Reading the {}s…", self.words.one), cx),
            }
            .into_any_element();
        }
        let is_first = matches!(self.reading, Reading::First(_));
        div()
            .relative()
            .size_full()
            .child(self.grid.clone())
            .when(!has_rows && !is_first, |this| {
                this.child(
                    div()
                        .absolute()
                        .top(px(56.))
                        .left_0()
                        .right_0()
                        .flex()
                        .justify_center()
                        .child(caption(self.empty_text(), cx)),
                )
            })
            .into_any_element()
    }

    /// Returns the states of the table that the user has to know.
    fn render_banners(&self, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let mut banners = Vec::new();
        if self.content.query.is_some() {
            let (red, yellow) = (cx.theme().red, cx.theme().yellow);
            let state = match &self.reading {
                // The bar shows a problem of the condition.
                Reading::Failed(_) if self.condition_problem.is_some() => None,
                Reading::Failed(error) => Some((IconName::CircleAlert, red, error.clone())),
                Reading::Stopped => {
                    let text = format!(
                        "You stopped the request. The table shows the earlier {}s.",
                        self.words.one
                    );
                    Some((IconName::TriangleAlert, yellow, text.into()))
                }
                _ => None,
            };
            banners.extend(state.map(|(icon, color, text)| {
                let content = h_flex()
                    .flex_1()
                    .min_w_0()
                    .gap_2()
                    .justify_between()
                    .child(div().min_w_0().child(text))
                    .child(self.read_again(cx).flex_none());
                banner(icon, color, content, cx).into_any_element()
            }));
        }
        let hidden = self.content.columns.hidden();
        let limit = (hidden > 0).then(|| {
            format!(
                "The table shows the first {} fields. {} more are in the panel of each {}.",
                super::columns::COLUMN_LIMIT,
                format::digits(hidden),
                self.words.one
            )
        });
        let refusal = self.refusals.change.as_ref().map(ToString::to_string);
        let notes = [(IconName::Eye, refusal), (IconName::ListOrdered, limit)];
        let notes = notes
            .into_iter()
            .filter_map(|(icon, text)| Some((icon, text?)));
        banners.extend(notes.map(|(icon, text)| {
            h_flex()
                .flex_none()
                .gap_2()
                .px_4()
                .py_1p5()
                .border_b_1()
                .border_color(cx.theme().border)
                .child(quiet_icon(icon, cx).xsmall())
                .child(caption(text, cx).min_w_0())
                .into_any_element()
        }));
        banners
    }

    /// Shows the changes that the database does not have yet.
    fn render_changes(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        if self.pending.is_empty() {
            return None;
        }
        let color = pending_color(cx);
        let description = SharedString::from(self.pending.describe(self.place.name()));
        Some(
            h_flex()
                .id("pending-changes")
                .role(Role::Status)
                .aria_label(description.clone())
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
                        .child(description),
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

    fn render_count(&self, cx: &mut Context<Self>) -> AnyElement {
        let one = self.words.one;
        match &self.count {
            Count::Unknown => Button::new("count")
                .ghost()
                .xsmall()
                .label(format!("Count all {one}s"))
                .on_click(cx.listener(|this, _, window, cx| this.count(window, cx)))
                .into_any_element(),
            Count::Counting(control) => {
                let control = control.clone();
                Button::new("count")
                    .ghost()
                    .xsmall()
                    .icon(Spinner::new())
                    .label("Stop counting")
                    .on_click(move |_, _, _| control.cancel())
                    .into_any_element()
            }
            Count::Known(count) => caption(
                format!("{} in total", format::count(*count as usize, one)),
                cx,
            )
            .into_any_element(),
        }
    }

    fn render_footer(&self, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme();
        let shown = format::count(self.content.documents.len(), self.words.one);
        let has_next = self.content.next.is_some();
        // The table asks for the next page only once, and only below the last stored document.
        let needs_command = has_next
            && !self.is_reading()
            && (self.has_new_rows() || !matches!(self.reading, Reading::Done));
        let suffix = if has_next { " shown, more below" } else { "" };
        h_flex()
            .flex_none()
            .h(px(FOOTER_HEIGHT))
            .gap_3()
            .px_4()
            .border_t_1()
            .border_color(theme.border)
            .bg(theme.sidebar)
            .text_size(BODY)
            .font_features(tabular_figures())
            .child(caption(format!("{shown}{suffix}"), cx))
            .when(has_next, |this| this.child(self.render_count(cx)))
            .when(needs_command, |this| {
                this.child(
                    Button::new("load-more")
                        .ghost()
                        .xsmall()
                        .label("Load more")
                        .on_click(cx.listener(|this, _, window, cx| this.load_more(window, cx))),
                )
            })
            .child(div().flex_1())
            .when(self.is_reading(), |this| {
                this.child(Spinner::new().xsmall()).child(
                    Button::new("stop-reading")
                        .ghost()
                        .xsmall()
                        .label("Stop")
                        .on_click(cx.listener(|this, _, _, _| this.stop_reading())),
                )
            })
            .child(caption(format::duration(self.content.elapsed), cx))
            .into_any_element()
    }

    /// Adds the commands for the selected documents to an element with the keyboard focus.
    fn with_commands(&self, content: AnyElement, cx: &mut Context<Self>) -> AnyElement {
        div()
            .flex_1()
            .min_h_0()
            .key_context(ROWS_CONTEXT)
            .on_action(cx.listener(|this, _: &EditCell, window, cx| {
                this.edit_selected(window, cx);
            }))
            .on_action(cx.listener(|this, _: &SetNull, window, cx| this.set_null(window, cx)))
            .on_action(cx.listener(|this, _: &InsertRow, window, cx| this.insert(window, cx)))
            .on_action(cx.listener(|this, _: &DuplicateRows, window, cx| {
                this.duplicate_rows(window, cx);
            }))
            .on_action(cx.listener(|this, _: &DeleteRows, window, cx| {
                this.delete_rows(window, cx);
            }))
            .on_action(cx.listener(|this, _: &UndoChange, window, cx| {
                this.step(true, window, cx);
            }))
            .on_action(cx.listener(|this, _: &RedoChange, window, cx| {
                this.step(false, window, cx);
            }))
            .child(content)
            .into_any_element()
    }

    fn render_documents(&self, cx: &mut Context<Self>) -> AnyElement {
        let table = self.render_table(cx);
        let documents = v_flex()
            .size_full()
            .min_w_0()
            .child(self.render_bar(cx))
            .children(self.render_banners(cx))
            .child(self.with_commands(table, cx))
            .child(self.render_footer(cx));
        if !Settings::get(cx).shows_inspector && !self.panel.is_editing() {
            return documents.into_any_element();
        }
        h_resizable("document-columns")
            .child(resizable_panel().child(documents))
            .child(
                resizable_panel()
                    .size(px(PANEL_WIDTH))
                    .size_range(px(PANEL_WIDTHS.0)..px(PANEL_WIDTHS.1))
                    .child(self.render_panel(cx)),
            )
            .into_any_element()
    }
}

impl Render for DocumentsTab {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let content = match self.view {
            View::Structure => self.render_structure(cx),
            View::Documents => self.render_documents(cx),
        };
        v_flex()
            .id("documents")
            .size_full()
            .bg(cx.theme().background)
            .child(self.render_header(cx))
            .child(div().flex_1().min_h_0().child(content))
            .children(self.render_changes(cx))
    }
}
