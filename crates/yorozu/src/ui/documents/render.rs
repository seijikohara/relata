//! The layout of a tab with documents.

use gpui_kit::{
    AnyElement, App, ClickEvent, Context, Focusable as _, InteractiveElement as _, IntoElement,
    ParentElement as _, Pixels, Render, SharedString, StatefulInteractiveElement as _, Styled as _,
    TestSupportExt as _, Text, Window,
    component::{
        ActiveTheme as _, Sizable as _,
        button::{Button, ButtonVariants as _},
        empty::EmptyContent,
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
use yorozu_core::{PlaceKind, StoreKind};

use super::{Count, DocumentsTab, Reading, View};
use crate::{
    actions::{
        DeleteRows, DuplicateRows, EditCell, Export, InsertRow, ROWS_CONTEXT, RedoChange, Refresh,
        SetNull, ToggleInspector, UndoChange, WINDOW_CONTEXT, dispatch,
    },
    assets::IconName,
    format,
    settings::Settings,
    ui::elements::{
        banner, bar_end, caption, changes_bar, empty, empty_rows, note, place_name, readable,
        reading, status_bar, tag, top_bar,
    },
};

/// The panel is wider than the one of a table, because a document has several levels.
const PANEL_WIDTH: f32 = 340.;
const PANEL_WIDTHS: (f32, f32) = (240., 640.);
const HEADER_HEIGHT: f32 = 44.;
/// The height that the largest text needs for the parts around a problem and for some rows. A
/// problem can use the rest of the window.
const HEIGHT_AROUND_PROBLEM: Pixels = px(500.);
/// The height of a note, or of the band with the changes of the user.
const NOTE_HEIGHT: Pixels = px(45.);
const TABLE_PRICE: &str = "DynamoDB bills the reading of the complete table. Only a condition for \
                           the partition key reads less.";
const INDEX_PRICE: &str = "DynamoDB bills the reading of the complete index. Only a condition for \
                           the partition key reads less.";

/// Shows the explanation of a problem. The user scrolls a long text in its frame, so the table
/// keeps its space.
pub(super) fn problem_text(
    id: &'static str,
    text: Text,
    height: Pixels,
) -> impl IntoElement + use<> {
    let content = div()
        .id(SharedString::from(format!("{id}-text")))
        .test_support()
        .child(text);
    div()
        .id(id)
        .min_w_0()
        .max_h(height)
        .overflow_y_scroll()
        .test_support()
        .child(content)
}

impl DocumentsTab {
    /// Returns the largest height for a problem above the table.
    pub(super) fn problem_height(&self, window: &Window) -> Pixels {
        let has_note = self.refusals.change.is_some()
            || self.content.columns.hidden() > 0
            || !self.pending.is_empty();
        let height = window.viewport_size().height - HEIGHT_AROUND_PROBLEM;
        height - if has_note { NOTE_HEIGHT } else { px(0.) }
    }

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
            PlaceKind::View
                | PlaceKind::TimeSeries
                | PlaceKind::Alias
                | PlaceKind::DataStream
                | PlaceKind::SecondaryIndex
        );
        let words = self.words;
        // An index of a search engine and a table of DynamoDB belong to no database.
        let root = (self.place.path.len() > 1).then(|| self.place.root());
        top_bar(HEADER_HEIGHT, cx)
            .gap_x_3()
            .child(place_name(root, self.place.name(), cx))
            .when(is_special, |this| {
                this.child(tag(self.place.kind.name(), theme.muted_foreground))
            })
            .children(self.estimate(cx).map(|count| {
                let text = format!("about {} {}s", format::rough(count), words.one);
                caption(text, cx).flex_none()
            }))
            .child(
                bar_end()
                    .gap_x_3()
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
                                    .on_click(
                                        cx.listener(|this, _, window, cx| this.export(window, cx)),
                                    ),
                            )
                            .child(
                                icon_command(
                                    "inspector",
                                    IconName::PanelRight,
                                    "Show or hide the panel",
                                )
                                .tooltip_with_action(
                                    "Show or hide the panel",
                                    &ToggleInspector,
                                    Some(WINDOW_CONTEXT),
                                )
                                .on_click(dispatch(ToggleInspector)),
                            ),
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
        let place = self.words.empty;
        if self.refusals.insert.is_none() {
            format!("{place} Select {} to add the first one.", self.words.new)
        } else {
            place.to_owned()
        }
    }

    /// Returns whether the tab has an answer for the table. Otherwise it shows a text.
    fn has_table(&self, cx: &App) -> bool {
        self.content.query.is_some() || !self.grid.read(cx).rows(cx).is_empty()
    }

    fn render_table(&self, cx: &mut Context<Self>) -> AnyElement {
        let has_rows = !self.grid.read(cx).rows(cx).is_empty();
        if !self.has_table(cx) {
            let title = format!("Yorozu cannot read the {}s", self.words.one);
            return match &self.reading {
                Reading::Failed(error) => empty(IconName::CircleAlert, title, Some(error.clone()))
                    .content(EmptyContent::new().child(self.read_again(cx)))
                    .into_any_element(),
                Reading::Stopped => {
                    let explanation = format!("The table has no {}s yet.", self.words.one);
                    empty(
                        IconName::Braces,
                        "You stopped the request",
                        Some(explanation.into()),
                    )
                    .content(EmptyContent::new().child(self.read_again(cx)))
                    .into_any_element()
                }
                _ => reading(format!("Reading the {}s…", self.words.one), cx).into_any_element(),
            };
        }
        let is_first = matches!(self.reading, Reading::First(_));
        div()
            .relative()
            .size_full()
            .child(self.grid.clone())
            .when(!has_rows && !is_first, |this| {
                this.child(empty_rows(self.empty_text()))
            })
            .into_any_element()
    }

    /// Returns the states of the table that the user has to know.
    fn render_banners(&self, window: &Window, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let mut banners = Vec::new();
        let height = self.problem_height(window);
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
            banners.extend(state.map(|(icon, color, text): (_, _, SharedString)| {
                let content = h_flex()
                    .flex_1()
                    .min_w_0()
                    .gap_2()
                    .justify_between()
                    .child(problem_text("reading-problem", readable(text), height))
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
        let notes = [
            ("change-refusal", IconName::Eye, refusal),
            ("field-limit", IconName::ListOrdered, limit),
        ];
        let notes = notes
            .into_iter()
            .filter_map(|(id, icon, text)| Some(note(id, icon, text?, cx).into_any_element()));
        banners.extend(notes);
        banners
    }

    /// Shows the changes that the database does not have yet.
    fn render_changes(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        if self.pending.is_empty() {
            return None;
        }
        let text = self.pending.describe(self.place.name());
        let discard = cx.listener(|this, _: &ClickEvent, window, cx| {
            this.discard_pending(window, cx);
        });
        let review = cx.listener(|this, _: &ClickEvent, window, cx| this.review(window, cx));
        let hint = "See the commands before they run";
        Some(changes_bar(text, hint, discard, review, cx))
    }

    /// Explains the price of the number, which can be high for a large table.
    fn count_hint(&self) -> Option<&'static str> {
        match (self.store.kind(), self.place.kind) {
            (StoreKind::DynamoDb, PlaceKind::SecondaryIndex) => Some(INDEX_PRICE),
            (StoreKind::DynamoDb, _) => Some(TABLE_PRICE),
            _ => None,
        }
    }

    fn render_count(&self, cx: &mut Context<Self>) -> AnyElement {
        let one = self.words.one;
        match &self.count {
            Count::Unknown => Button::new("count")
                .ghost()
                .xsmall()
                .label(format!("Count all {one}s"))
                .when_some(self.count_hint(), Button::tooltip)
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
        let shown = format::count(self.content.documents.len(), self.words.one);
        let has_next = self.content.next.is_some();
        // The table asks for the next page only once, and only below the last stored document.
        let needs_command = has_next
            && !self.is_reading()
            && (self.has_new_rows() || !matches!(self.reading, Reading::Done));
        let suffix = if has_next { " shown, more below" } else { "" };
        let state = h_flex()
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
            });
        let end = h_flex()
            .when(self.is_reading(), |this| {
                this.child(Spinner::new().xsmall()).child(
                    Button::new("stop-reading")
                        .ghost()
                        .xsmall()
                        .label("Stop")
                        .on_click(cx.listener(|this, _, _, _| this.stop_reading())),
                )
            })
            .child(caption(format::duration(self.content.elapsed), cx));
        status_bar(state, end).into_any_element()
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

    fn render_documents(&self, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        let table = self.render_table(cx);
        let documents = v_flex()
            .size_full()
            .min_w_0()
            .child(self.render_bar(window, cx))
            .children(self.render_banners(window, cx))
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
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let shows_grid = self.view == View::Documents && self.has_table(cx);
        let content = match self.view {
            View::Structure => self.render_structure(window, cx),
            View::Documents => self.render_documents(window, cx),
        };
        v_flex()
            .id("documents")
            .size_full()
            // The tab keeps the keyboard focus until the grid appears.
            .when(!shows_grid, |this| this.track_focus(&self.focus_handle(cx)))
            .bg(cx.theme().background)
            .child(self.render_header(cx))
            .child(div().flex_1().min_h_0().child(content))
            .children(self.render_changes(cx))
    }
}
