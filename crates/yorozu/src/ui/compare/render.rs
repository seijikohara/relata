//! The layout of a comparison.

use gpui_kit::{
    AnyElement, App, Context, Hsla, InteractiveElement as _, IntoElement, ParentElement as _,
    Render, Role, SharedString, StatefulInteractiveElement as _, Styled as _, Window,
    component::{
        ActiveTheme as _, Disableable as _, Sizable as _, StyledExt as _,
        alert::AlertVariant,
        button::{Button, ButtonVariants as _},
        h_flex,
        menu::{DropdownMenu as _, PopupMenuItem},
        select::Select,
        tab::{Tab, TabBar},
        v_flex,
    },
    div,
    prelude::FluentBuilder as _,
    px,
};
use yorozu_core::{RowComparison, Side, TableComparison};

use super::{
    CompareTab, Content, ROW_LIMIT, State, View,
    result::{self, Shown, StructureLine},
    source::Source,
};
use crate::{
    actions::{Export, RunStatement, SQL_CONTEXT, StopStatement, WINDOW_CONTEXT},
    assets::IconName,
    format,
    theme::{BODY, CAPTION, connection_color},
    ui::elements::{
        alert, bar_end, button_caption, button_tag, caption, code_editor, empty, readable, reading,
        top_bar,
    },
};

const EDITOR_HEIGHT: f32 = 96.;
const BAR_HEIGHT: f32 = 44.;
const MENU_HEIGHT: f32 = 320.;
const PART_WIDTH: f32 = 96.;

impl CompareTab {
    fn render_side(&self, side: usize, cx: &mut Context<Self>) -> AnyElement {
        let input = &self.inputs[side];
        let is_sql = input.source == Source::Sql;
        let source = if is_sql {
            div()
                .h(px(EDITOR_HEIGHT))
                .child(code_editor(&input.editor).aria_label("Statement"))
                .into_any_element()
        } else {
            Select::new(&input.tables)
                .small()
                .placeholder("Select a table")
                .search_placeholder("Search the tables")
                .accessibility_label("Table")
                .into_any_element()
        };
        v_flex()
            .flex_1()
            .min_w_0()
            .gap_2()
            .child(
                h_flex()
                    .flex_wrap()
                    .gap_2()
                    .child(self.render_connection(side, cx))
                    .child(
                        TabBar::new(("source", side))
                            .ml_auto()
                            .segmented()
                            .small()
                            .selected_index(usize::from(is_sql))
                            .on_click(cx.listener(move |this, index: &usize, _, cx| {
                                this.set_source(side, *index == 1, cx);
                            }))
                            .child(Tab::new().label("Table"))
                            .child(Tab::new().label("SQL")),
                    ),
            )
            .child(source)
            .into_any_element()
    }

    /// Shows the connection of a side, and lets the user select another one.
    fn render_connection(&self, side: usize, cx: &mut Context<Self>) -> AnyElement {
        let connections = self.connections.read(cx);
        let current = self.inputs[side].id.clone();
        let entry = current.as_ref().and_then(|id| connections.entry(id));
        let label = entry.map_or_else(
            || SharedString::from("Select a connection"),
            |entry| entry.saved.name.clone(),
        );
        let color = entry.map(|entry| connection_color(entry.saved.color, cx));
        let choices: Vec<_> = connections
            .entries()
            .iter()
            .filter(|entry| entry.saved.engine().is_some())
            .map(|entry| (entry.saved.id.clone(), entry.saved.name.clone()))
            .collect();
        let this = cx.weak_entity();
        Button::new(("compare-connection", side))
            .outline()
            .small()
            .accessibility_label(label.clone())
            .child(
                h_flex()
                    .gap_2()
                    .children(color.map(|color| div().size_2().rounded_full().bg(color)))
                    .child(label),
            )
            .dropdown_caret(true)
            .dropdown_menu(move |menu, _, _| {
                let menu = menu.scrollable(true).max_h(px(MENU_HEIGHT));
                choices.iter().fold(menu, |menu, (id, name)| {
                    let (this, id) = (this.clone(), id.clone());
                    menu.item(
                        PopupMenuItem::new(name.clone())
                            .checked(current.as_ref() == Some(&id))
                            .on_click(move |_, window, cx| {
                                let _ = this.update(cx, |this, cx| {
                                    this.set_connection(side, id.clone(), window, cx);
                                });
                            }),
                    )
                })
            })
            .into_any_element()
    }

    /// Shows the columns that identify a row.
    fn render_key(&self, content: &Content, cx: &mut Context<Self>) -> AnyElement {
        let label = if content.key.is_empty() {
            "Select the key".to_owned()
        } else {
            format!("Key: {}", content.key.join(", "))
        };
        let (common, key) = (content.common.clone(), content.key.clone());
        let this = cx.weak_entity();
        Button::new("key")
            .outline()
            .small()
            .label(label)
            .dropdown_caret(true)
            .tooltip("The columns that identify the same row on both sides")
            .dropdown_menu(move |menu, _, _| {
                let menu = menu.scrollable(true).max_h(px(MENU_HEIGHT));
                common.iter().fold(menu, |menu, name| {
                    let (this, column) = (this.clone(), name.clone());
                    menu.item(
                        PopupMenuItem::new(name.clone())
                            .checked(key.contains(name))
                            .on_click(move |_, window, cx| {
                                let _ = this.update(cx, |this, cx| {
                                    this.toggle_key(&column, window, cx);
                                });
                            }),
                    )
                })
            })
            .into_any_element()
    }

    fn render_bar(&self, cx: &mut Context<Self>) -> AnyElement {
        let run = if self.is_reading() {
            Button::new("stop-comparison")
                .danger()
                .small()
                .icon(IconName::Square)
                .label("Stop")
                .on_click(cx.listener(|this, _, _, _| this.stop()))
        } else {
            Button::new("compare")
                .primary()
                .small()
                .icon(IconName::GitCompareArrows)
                .label("Compare")
                .tooltip_with_action(
                    "Read both sides, and compare them",
                    &RunStatement,
                    Some(SQL_CONTEXT),
                )
                .on_click(cx.listener(|this, _, window, cx| this.run(window, cx)))
        };
        let has_structure = self
            .content
            .as_ref()
            .is_some_and(|content| content.structure.is_some());
        let has_rows = self
            .content
            .as_ref()
            .is_some_and(|content| content.rows.is_ok());
        top_bar(BAR_HEIGHT, cx)
            .child(run)
            .children(
                self.content
                    .as_ref()
                    .map(|content| self.render_key(content, cx)),
            )
            .child(
                bar_end()
                    .gap_x_2()
                    .when(has_structure, |this| {
                        this.child(
                            TabBar::new("compare-view")
                                .segmented()
                                .small()
                                .selected_index(usize::from(self.view == View::Structure))
                                .on_click(cx.listener(|this, index: &usize, _, cx| {
                                    this.view = if *index == 0 {
                                        View::Rows
                                    } else {
                                        View::Structure
                                    };
                                    cx.notify();
                                }))
                                .child(Tab::new().label("Rows"))
                                .child(Tab::new().label("Structure")),
                        )
                    })
                    .child(
                        Button::new("export-differences")
                            .ghost()
                            .small()
                            .icon(IconName::Download)
                            .label("Export…")
                            .disabled(!has_rows)
                            .tooltip_with_action(
                                "Write the differences to a file",
                                &Export,
                                Some(WINDOW_CONTEXT),
                            )
                            .on_click(cx.listener(|this, _, window, cx| this.export(window, cx))),
                    ),
            )
            .into_any_element()
    }

    fn render_content(&self, cx: &mut Context<Self>) -> AnyElement {
        if self.is_reading() {
            return reading("Reading both sides…", cx).into_any_element();
        }
        if let State::Failed(problem) = &self.state {
            let title = "The comparison did not run";
            return empty(IconName::CircleAlert, title, Some(problem.clone())).into_any_element();
        }
        let Some(content) = &self.content else {
            let explanation = "Yorozu compares the rows with the same key, and the definitions \
                               of two tables. Neither database changes.";
            return empty(
                IconName::GitCompareArrows,
                "Compare two tables or two results",
                Some(explanation.into()),
            )
            .into_any_element();
        };
        if let (View::Structure, Some(structure)) = (self.view, &content.structure) {
            return render_structure(structure, &content.names, cx);
        }
        match &content.rows {
            Ok(comparison) => self.render_rows(content, comparison, cx),
            Err(problem) => {
                let title = "Yorozu cannot identify the rows";
                empty(IconName::KeyRound, title, Some(problem.clone())).into_any_element()
            }
        }
    }

    fn render_rows(
        &self,
        content: &Content,
        comparison: &RowComparison,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let names = &content.names;
        let warning = result::coverage(comparison, names, ROW_LIMIT);
        let ignored = result::ignored_columns(comparison, &content.sides, names);
        let counts = [
            (
                Shown::Changed,
                "Changed".to_owned(),
                comparison.changed.len(),
            ),
            (
                Shown::OnlyLeft,
                format!("Only in {}", names[0]),
                comparison.only_left.len(),
            ),
            (
                Shown::OnlyRight,
                format!("Only in {}", names[1]),
                comparison.only_right.len(),
            ),
        ];
        let total: usize = counts.iter().map(|(_, _, count)| count).sum();
        let choices: Vec<(Shown, String)> = std::iter::once((Shown::All, "All".to_owned()))
            .chain(counts.map(|(shown, label, count)| {
                (shown, format!("{label}  {}", format::digits(count)))
            }))
            .collect();
        let position = choices.iter().position(|(shown, _)| *shown == self.shown);
        let kinds: Vec<Shown> = choices.iter().map(|(shown, _)| *shown).collect();
        v_flex()
            .size_full()
            .min_w_0()
            .children(warning.map(|text| {
                alert(
                    "coverage",
                    IconName::TriangleAlert,
                    AlertVariant::Warning,
                    text,
                )
            }))
            .child(
                v_flex()
                    .flex_none()
                    .gap_1()
                    .px_4()
                    .py_2p5()
                    .child(
                        div()
                            .text_size(BODY)
                            .font_semibold()
                            .child(readable(result::summary(comparison, names))),
                    )
                    .children(ignored.map(|text| caption(text, cx))),
            )
            .when(total > 0, |this| {
                this.child(
                    h_flex()
                        .flex_none()
                        .gap_3()
                        .px_4()
                        .pb_2()
                        .child(
                            TabBar::new("differences")
                                .segmented()
                                .small()
                                .selected_index(position.unwrap_or_default())
                                .on_click(cx.listener(move |this, index: &usize, _, cx| {
                                    this.show(kinds[*index], cx);
                                }))
                                .children(
                                    choices
                                        .into_iter()
                                        .map(|(_, label)| Tab::new().label(label)),
                                ),
                        )
                        .child(div().flex_1())
                        .when(!comparison.changed.is_empty(), |this| {
                            this.child(render_legend(names, cx))
                        }),
                )
                .child(
                    div()
                        .flex_1()
                        .min_h_0()
                        .border_t_1()
                        .border_color(cx.theme().border)
                        .child(self.grid.clone()),
                )
            })
            .into_any_element()
    }
}

/// Explains the two values in a changed cell.
fn render_legend(names: &[String; 2], cx: &App) -> impl IntoElement + use<> {
    let theme = cx.theme();
    let entry = |color: Hsla, place: &'static str, name: &str| {
        div()
            .id(place)
            .text_color(color)
            .child(readable(format!("{place}: {name}")))
    };
    h_flex()
        .flex_none()
        .gap_3()
        .text_size(CAPTION)
        .child(entry(theme.red, "Above", &names[0]))
        .child(entry(theme.green, "Below", &names[1]))
}

/// Shows the differences between the definitions.
fn render_structure(structure: &TableComparison, names: &[String; 2], cx: &App) -> AnyElement {
    if structure.is_empty() {
        let title = "Both tables have the same structure";
        return empty(IconName::CircleCheck, title, None).into_any_element();
    }
    let lines = result::structure_lines(structure);
    div()
        .id("structure-differences")
        .role(Role::List)
        .aria_label("Structure")
        .size_full()
        .overflow_y_scroll()
        .children(
            lines
                .iter()
                .enumerate()
                .map(|(index, line)| render_line(index, line, names, cx)),
        )
        .into_any_element()
}

fn render_line(
    index: usize,
    line: &StructureLine,
    names: &[String; 2],
    cx: &App,
) -> impl IntoElement + use<> {
    let theme = cx.theme();
    let (label, color) = match line.side {
        Some(Side::Left) => (format!("Only in {}", names[0]), theme.red),
        Some(Side::Right) => (format!("Only in {}", names[1]), theme.green),
        None => ("Changed".to_owned(), theme.blue),
    };
    let spoken = line.values.iter().map(|(property, left, right)| {
        format!("{property}, {}: {left}, {}: {right}", names[0], names[1])
    });
    let spoken = spoken.collect::<Vec<_>>().join("\n");
    let values = line.values.iter().map(|(property, left, right)| {
        h_flex()
            .gap_2()
            .text_size(CAPTION)
            .child(button_caption(*property, cx))
            .child(div().text_color(theme.red).child(left.clone()))
            .child(button_caption("→", cx))
            .child(div().text_color(theme.green).child(right.clone()))
    });
    h_flex()
        .id(("difference", index))
        .role(Role::ListItem)
        .aria_label(format!("{}, {label}", line.title()))
        .when(!spoken.is_empty(), |this| this.aria_description(spoken))
        .items_start()
        .gap_3()
        .px_4()
        .py_2()
        .border_b_1()
        .border_color(theme.border)
        .text_size(BODY)
        .child(button_caption(line.part, cx).flex_none().w(px(PART_WIDTH)))
        .child(
            v_flex()
                .flex_1()
                .min_w_0()
                .gap_0p5()
                .child(div().font_medium().child(line.name.clone()))
                .children(values),
        )
        .child(button_tag(label, color))
}

impl Render for CompareTab {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        v_flex()
            .id("compare-tab")
            .key_context(SQL_CONTEXT)
            .track_focus(&self.focus)
            .size_full()
            .bg(cx.theme().background)
            .on_action(cx.listener(|this, _: &RunStatement, window, cx| this.run(window, cx)))
            .on_action(cx.listener(|this, _: &StopStatement, _, _| this.stop()))
            .child(
                h_flex()
                    .flex_none()
                    .items_start()
                    .gap_4()
                    .px_4()
                    .py_3()
                    .border_b_1()
                    .border_color(cx.theme().border)
                    .child(self.render_side(0, cx))
                    .child(self.render_side(1, cx)),
            )
            .child(self.render_bar(cx))
            .child(div().flex_1().min_h_0().child(self.render_content(cx)))
    }
}
