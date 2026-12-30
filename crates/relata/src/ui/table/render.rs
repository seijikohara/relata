//! The layout of a tab with a table.

use gpui_kit::{
    AnyElement, App, Context, InteractiveElement as _, IntoElement, ParentElement as _, Render,
    SharedString, Styled as _, Window,
    component::{
        ActiveTheme as _, Disableable as _, Sizable as _, StyledExt as _,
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
use relata_core::Filter;

use super::{Count, Reading, TableTab, View, edits};
use crate::{
    actions::{
        DeleteRows, DuplicateRows, EditCell, Export, GoBack, InsertRow, ROWS_CONTEXT, RedoChange,
        Refresh, ReviewChanges, SetNull, ToggleInspector, UndoChange, WINDOW_CONTEXT, dispatch,
    },
    assets::IconName,
    format,
    settings::Settings,
    theme::{BODY, TITLE, pending_color},
    ui::{
        elements::{Placeholder, banner, caption, quiet_icon, reading},
        grid::tabular_figures,
    },
};

const INSPECTOR_WIDTH: f32 = 300.;
const INSPECTOR_WIDTHS: (f32, f32) = (220., 560.);
const HEADER_HEIGHT: f32 = 44.;
const FOOTER_HEIGHT: f32 = 28.;
/// The height of the band with the changes.
const CHANGES_HEIGHT: f32 = 44.;

impl TableTab {
    /// Adds a condition for the rows.
    pub fn find(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.view = View::Rows;
        self.filters
            .update(cx, |filters, cx| filters.add(window, cx));
        cx.notify();
    }

    /// Returns the number of rows according to the statistics of the server.
    fn estimated_rows(&self, cx: &App) -> Option<u64> {
        let table = self.table();
        let connections = self.connections.read(cx);
        let schemas = &connections.open(&self.id)?.schemas;
        let content = schemas
            .iter()
            .find(|entry| entry.schema.name == table.schema)?
            .content
            .as_ref()?;
        let relation = content
            .relations
            .iter()
            .find(|relation| relation.name == *table)?;
        relation.estimated_rows
    }

    fn render_header(&self, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme();
        let table = self.table();
        let icon_command = |id: &'static str, icon: IconName, label: &'static str| -> Button {
            Button::new(id)
                .ghost()
                .small()
                .icon(icon)
                .accessibility_label(label)
        };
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
                    .child(
                        div()
                            .flex_none()
                            .text_color(theme.muted_foreground)
                            .child(SharedString::from(format!("{}.", table.schema))),
                    )
                    .child(
                        div()
                            .min_w_0()
                            .truncate()
                            .font_semibold()
                            .child(SharedString::from(table.name.clone())),
                    ),
            )
            .children(
                self.estimated_rows(cx).map(|rows| {
                    caption(format!("about {} rows", format::rough(rows)), cx).flex_none()
                }),
            )
            .child(div().flex_1())
            .child(
                TabBar::new("view")
                    .segmented()
                    .small()
                    .selected_index(match self.view {
                        View::Rows => 0,
                        View::Structure => 1,
                    })
                    .on_click(cx.listener(|this, index: &usize, _, cx| {
                        this.show(
                            if *index == 0 {
                                View::Rows
                            } else {
                                View::Structure
                            },
                            cx,
                        );
                    }))
                    .child(Tab::new().label("Rows"))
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
                                "Read the rows again",
                                &Refresh,
                                Some(WINDOW_CONTEXT),
                            )
                            .on_click(dispatch(Refresh)),
                    )
                    .when(self.can_edit() && self.view == View::Rows, |this| {
                        this.child(
                            Button::new("add-row")
                                .ghost()
                                .small()
                                .icon(IconName::Plus)
                                .label("Add row")
                                .tooltip_with_action("Add a row", &InsertRow, Some(ROWS_CONTEXT))
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.insert_row(window, cx);
                                })),
                        )
                    })
                    .child(self.render_exchange(cx))
                    .child(
                        icon_command("inspector", IconName::PanelRight, "Show or hide the row")
                            .tooltip_with_action(
                                "Show or hide the row",
                                &ToggleInspector,
                                Some(WINDOW_CONTEXT),
                            )
                            .on_click(dispatch(ToggleInspector)),
                    ),
            )
            .into_any_element()
    }

    /// Shows the commands that write or read a file.
    fn render_exchange(&self, cx: &mut Context<Self>) -> AnyElement {
        h_flex()
            .flex_none()
            .gap_0p5()
            .when(self.can_edit() && self.view == View::Rows, |this| {
                this.child(
                    Button::new("import")
                        .ghost()
                        .small()
                        .icon(IconName::FileUp)
                        .label("Import…")
                        .tooltip("Read rows from a CSV or TSV file")
                        .on_click(cx.listener(|this, _, window, cx| this.import(window, cx))),
                )
            })
            .child(
                Button::new("export")
                    .ghost()
                    .small()
                    .icon(IconName::Download)
                    .label("Export…")
                    .disabled(self.structure.is_none())
                    .tooltip_with_action("Write the rows to a file", &Export, Some(WINDOW_CONTEXT))
                    .on_click(cx.listener(|this, _, window, cx| this.export(window, cx))),
            )
            .into_any_element()
    }

    fn render_rows(&self, cx: &mut Context<Self>) -> AnyElement {
        let is_first = matches!(self.reading, Reading::First(_));
        if is_first && self.content.columns.is_empty() {
            return reading("Reading the rows…", cx).into_any_element();
        }
        if self.content.columns.is_empty()
            && let Reading::Failed(error) = &self.reading
        {
            return Placeholder::new(IconName::CircleAlert, "Relata cannot read this table")
                .explanation(error.clone())
                .action(
                    Button::new("retry")
                        .outline()
                        .small()
                        .label("Read again")
                        .on_click(cx.listener(|this, _, window, cx| this.refresh(window, cx))),
                )
                .render(cx)
                .into_any_element();
        }
        let is_empty = self.grid.read(cx).rows(cx).is_empty() && !is_first;
        let has_filter = self.station().filter != Filter::default();
        div()
            .relative()
            .size_full()
            .child(self.grid.clone())
            .when(is_empty, |this| {
                let text = if has_filter {
                    "No rows meet the conditions. Change or clear them above."
                } else {
                    "This table has no rows."
                };
                this.child(
                    div()
                        .absolute()
                        .top(px(56.))
                        .left_0()
                        .right_0()
                        .flex()
                        .justify_center()
                        .child(caption(text, cx)),
                )
            })
            .into_any_element()
    }

    /// Shows the changes that the database does not have yet.
    fn render_changes(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let changes = self.pending()?;
        let table = changes.table().name.clone();
        let color = pending_color(cx);
        Some(
            h_flex()
                .id("pending-changes")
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
                        .child(edits::describe(&table, changes.summary())),
                )
                .child(
                    Button::new("discard")
                        .ghost()
                        .small()
                        .label("Discard")
                        .tooltip("Discard the changes. ⌘Z returns them.")
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.discard(&table, window, cx);
                        })),
                )
                .child(
                    Button::new("review")
                        .primary()
                        .small()
                        .label("Review…")
                        .tooltip_with_action(
                            "See the statements before they run",
                            &ReviewChanges,
                            Some(WINDOW_CONTEXT),
                        )
                        .on_click(cx.listener(|this, _, window, cx| this.review(window, cx))),
                )
                .into_any_element(),
        )
    }

    fn render_footer(&self, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme();
        let shown = self.content.rows.len();
        let suffix = if self.content.next.is_some() {
            " shown, more below"
        } else {
            ""
        };
        let count = match &self.count {
            Count::Unknown => Button::new("count")
                .ghost()
                .xsmall()
                .label("Count all rows")
                .on_click(cx.listener(|this, _, _, cx| this.count(cx)))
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
                format!("{} in total", format::count(*count as usize, "row")),
                cx,
            )
            .into_any_element(),
        };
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
            .child(caption(
                format!("{}{suffix}", format::count(shown, "row")),
                cx,
            ))
            .when(self.content.next.is_some(), |this| this.child(count))
            .when(self.content.next.is_some() && self.has_new_rows(), |this| {
                this.child(
                    Button::new("load-more")
                        .ghost()
                        .xsmall()
                        .label("Load more")
                        .on_click(cx.listener(|this, _, window, cx| this.load_more(window, cx))),
                )
            })
            .when(matches!(self.reading, Reading::More(_)), |this| {
                this.child(Spinner::new().xsmall())
            })
            .child(div().flex_1())
            .child(caption(format::duration(self.content.elapsed), cx))
            .into_any_element()
    }
}

impl Render for TableTab {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let shows_inspector = Settings::get(cx).shows_inspector || self.edits_lines();
        let content = match self.view {
            View::Structure => self.render_structure(cx),
            View::Rows => {
                let problem = match &self.reading {
                    Reading::Failed(error) if !self.content.columns.is_empty() => {
                        Some(error.clone())
                    }
                    _ => None,
                };
                let red = cx.theme().red;
                let rows = v_flex()
                    .size_full()
                    .min_w_0()
                    .child(self.filters.clone())
                    .children(problem.map(|error| banner(IconName::CircleAlert, red, error, cx)))
                    .children(self.edit_problem().map(|problem| {
                        h_flex()
                            .flex_none()
                            .gap_2()
                            .px_4()
                            .py_1p5()
                            .border_b_1()
                            .border_color(cx.theme().border)
                            .child(quiet_icon(IconName::Eye, cx).xsmall())
                            .child(caption(problem.clone(), cx).min_w_0())
                    }))
                    .child(
                        div()
                            .flex_1()
                            .min_h_0()
                            .key_context(ROWS_CONTEXT)
                            .on_action(cx.listener(|this, _: &EditCell, window, cx| {
                                this.edit_selected_cell(window, cx);
                            }))
                            .on_action(cx.listener(|this, _: &SetNull, window, cx| {
                                this.set_null(window, cx);
                            }))
                            .on_action(cx.listener(|this, _: &InsertRow, window, cx| {
                                this.insert_row(window, cx);
                            }))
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
                            .child(self.render_rows(cx)),
                    )
                    .child(self.render_footer(cx));
                if shows_inspector {
                    h_resizable("table-columns")
                        .child(resizable_panel().child(rows))
                        .child(
                            resizable_panel()
                                .size(px(INSPECTOR_WIDTH))
                                .size_range(px(INSPECTOR_WIDTHS.0)..px(INSPECTOR_WIDTHS.1))
                                .child(self.render_inspector(cx)),
                        )
                        .into_any_element()
                } else {
                    rows.into_any_element()
                }
            }
        };
        v_flex()
            .id("table")
            .size_full()
            .bg(cx.theme().background)
            .on_action(cx.listener(|this, _: &GoBack, window, cx| this.go_back(window, cx)))
            .children(self.render_trail(cx))
            .child(self.render_header(cx))
            .child(div().flex_1().min_h_0().child(content))
            .children(self.render_changes(cx))
    }
}
