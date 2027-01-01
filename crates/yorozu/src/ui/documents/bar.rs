//! The condition and the order of the documents.

use gpui_kit::{
    AnyElement, App, Context, InteractiveElement as _, IntoElement, ParentElement as _, Rems, Role,
    SharedString, StatefulInteractiveElement as _, Styled as _, TestSupportExt as _, Text, Window,
    component::{
        ActiveTheme as _, Icon, Sizable as _, button::Button, button::ButtonVariants as _, h_flex,
        input::Input, v_flex,
    },
    div,
    prelude::FluentBuilder as _,
    px, rems,
};
use yorozu_core::{Direction, SyntaxProblem};

use super::{DocumentsTab, View, order, reading::Query, render::problem_text};
use crate::{
    assets::IconName,
    theme::CAPTION,
    ui::{
        dialogs::Dialog,
        elements::{button_caption, button_code, quiet_icon},
    },
};

const SORTING_WIDTH: f32 = 260.;
/// The smallest width of the condition with its icon.
const CONDITION_WIDTH: Rems = rems(14.);
/// The number of characters around a problem that the explanation repeats.
const EXCERPT: usize = 24;

/// Returns the part of a condition with the problem.
fn excerpt(text: &str, problem: &SyntaxProblem) -> Option<String> {
    let rest = text.get(problem.range.start..)?.trim_start();
    if rest.is_empty() {
        return None;
    }
    let mut excerpt: String = rest.chars().take(EXCERPT).collect();
    if excerpt.len() < rest.len() {
        excerpt.push('…');
    }
    Some(excerpt)
}

impl DocumentsTab {
    /// Checks the text of the condition without the server.
    pub(super) fn check_condition(&mut self, cx: &mut Context<Self>) {
        let text = self.condition.read(cx).value();
        let documents = super::documents(&self.store).ok();
        self.condition_problem = documents.and_then(|all| all.check(&text).err());
        cx.notify();
    }

    /// Reads the documents for the texts of the two fields.
    pub(super) fn apply_query(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.check_condition(cx);
        let order = order::read(&self.sorting.read(cx).value());
        let order = match order {
            Ok(order) if self.condition_problem.is_none() => order,
            Ok(_) => return,
            Err(problem) => {
                self.sorting_problem = Some(problem.into());
                return;
            }
        };
        if !self.settle(window, cx) {
            return;
        }
        let filter = self.condition.read(cx).value().to_string();
        let has_other_order = self.query.order != order;
        self.query = Query { filter, order };
        self.load(window, cx);
        if has_other_order {
            self.show_order(window, cx);
        }
    }

    /// Shows the order in the headers.
    fn show_order(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.show_content(cx);
        self.grid
            .update(cx, |grid, cx| grid.restore_order(window, cx));
    }

    /// Reads the documents in the order of the headers.
    pub(super) fn sort_by(
        &mut self,
        columns: &[(usize, Direction)],
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.settle(window, cx) {
            self.show_order(window, cx);
            return;
        }
        let grid = self.grid.read(cx);
        let order = columns.iter().filter_map(|(index, direction)| {
            let column = grid.column(*index, cx)?;
            Some((column.sort_name()?.to_owned(), *direction))
        });
        self.query.order = order.collect();
        let text = order::write(&self.query.order);
        self.sorting
            .update(cx, |sorting, cx| sorting.set_value(text, window, cx));
        self.sorting_problem = None;
        self.load(window, cx);
        self.show_content(cx);
    }

    /// Selects the documents with a condition. The user decides about another condition in the
    /// field first.
    pub(super) fn filter_by(
        &mut self,
        condition: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let present = self.condition.read(cx).value();
        if present.trim().is_empty() || *present == *condition {
            self.replace_condition(condition, window, cx);
            return;
        }
        let tab = cx.weak_entity();
        let explanation = format!("The new condition is {condition}. It replaces {present}.");
        Dialog::new("Replace the condition?", "Replace").confirm(
            explanation,
            move |window, cx| {
                let _ = tab.update(cx, |tab, cx| {
                    tab.replace_condition(condition.clone(), window, cx);
                });
            },
            window,
            cx,
        );
    }

    fn replace_condition(
        &mut self,
        condition: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.view = View::Documents;
        self.condition
            .update(cx, |field, cx| field.set_value(condition, window, cx));
        self.apply_query(window, cx);
    }

    /// Returns whether the table does not show the documents of the texts.
    fn has_new_texts(&self, cx: &App) -> bool {
        *self.condition.read(cx).value() != *self.query.filter
            || order::read(&self.sorting.read(cx).value()).as_ref() != Ok(&self.query.order)
    }

    /// Shows the fields for the condition and for the order.
    pub(super) fn render_bar(&self, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme();
        let mono = theme.mono_font_family.clone();
        let is_wrong = self.condition_problem.is_some() || self.sorting_problem.is_some();
        let can_apply = self.has_new_texts(cx) && !is_wrong;
        v_flex()
            .flex_none()
            .border_b_1()
            .border_color(theme.border)
            .child(
                // The order continues on the next line if the condition would be too narrow.
                h_flex()
                    .flex_wrap()
                    .gap_2()
                    .px_4()
                    .py_1p5()
                    .child(
                        h_flex()
                            .flex_1()
                            .min_w(CONDITION_WIDTH)
                            .gap_2()
                            .child(quiet_icon(IconName::ListFilter, cx).flex_none())
                            .child(
                                div().flex_1().min_w_0().child(
                                    Input::new(&self.condition)
                                        .id("condition")
                                        .small()
                                        .cleanable(true)
                                        .font_family(mono.clone())
                                        .aria_label("Condition"),
                                ),
                            ),
                    )
                    .child(
                        h_flex()
                            .max_w_full()
                            .gap_2()
                            .child(quiet_icon(IconName::ListOrdered, cx).flex_none())
                            .child(
                                div().min_w_0().w(px(SORTING_WIDTH)).child(
                                    Input::new(&self.sorting)
                                        .id("order")
                                        .small()
                                        .cleanable(true)
                                        .font_family(mono)
                                        .aria_label("Order"),
                                ),
                            ),
                    )
                    .when(can_apply, |this| {
                        this.child(
                            Button::new("apply-query")
                                .primary()
                                .small()
                                .label("Apply")
                                .tooltip("Read the documents. Return in a field does the same.")
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.apply_query(window, cx);
                                })),
                        )
                    }),
            )
            .children(self.render_problem(window, cx))
            .into_any_element()
    }

    /// Explains why the app cannot read the documents of the texts.
    fn render_problem(&self, window: &Window, cx: &App) -> Option<AnyElement> {
        let text = self.condition.read(cx).value();
        let (message, excerpt) = match (&self.condition_problem, &self.sorting_problem) {
            (Some(problem), _) => {
                let message = SharedString::from(problem.message.clone());
                let place = match excerpt(&text, problem) {
                    Some(excerpt) => Some(("at", excerpt)),
                    None => Some(("at the end", String::new())),
                };
                (message, place)
            }
            (None, Some(problem)) => (problem.clone(), None),
            (None, None) => return None,
        };
        let red = cx.theme().red;
        let place = excerpt
            .as_ref()
            .map(|(word, excerpt)| format!("{word} {excerpt}").trim_end().to_owned());
        Some(
            h_flex()
                .id("query-problem")
                .role(Role::Status)
                .aria_label(message.clone())
                .when_some(place, |this, place| this.aria_description(place))
                .test_support()
                .gap_1p5()
                .px_4()
                .pb_1p5()
                .text_size(CAPTION)
                .child(
                    Icon::new(IconName::CircleAlert)
                        .xsmall()
                        .flex_none()
                        .text_color(red),
                )
                .child(div().min_w_0().text_color(red).child(problem_text(
                    "condition-problem",
                    Text::new_inaccessible(message),
                    self.problem_height(window),
                )))
                .children(excerpt.map(|(word, excerpt)| {
                    h_flex()
                        .flex_none()
                        .gap_1()
                        .child(button_caption(word, cx))
                        .when(!excerpt.is_empty(), |this| {
                            this.child(button_code(excerpt, cx))
                        })
                }))
                .into_any_element(),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_explanation_repeats_the_part_with_the_problem() {
        let problem = |start: usize| SyntaxProblem {
            message: String::new(),
            range: start..start,
        };
        assert_eq!(excerpt("{a: 1", &problem(5)), None);
        assert_eq!(excerpt("{a: x}", &problem(4)), Some("x}".to_owned()));
        let long = excerpt(&"é".repeat(40), &problem(0)).unwrap();
        assert_eq!(long.chars().count(), EXCERPT + 1);
    }
}
