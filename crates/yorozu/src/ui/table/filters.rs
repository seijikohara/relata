//! The conditions above the rows of a table.

use gpui_kit::{
    AnyElement, AppContext as _, Context, Entity, EventEmitter, InteractiveElement as _,
    IntoElement, ParentElement as _, Render, SharedString, Styled as _, Subscription, Window,
    component::{
        ActiveTheme as _, Icon, Selectable as _, Sizable as _,
        button::{Button, ButtonVariants as _},
        h_flex,
        input::{Input, InputEvent, InputState},
        menu::{DropdownMenu as _, PopupMenuItem},
    },
    div,
    prelude::FluentBuilder as _,
    px,
};
use yorozu_core::{Comparison, Condition, Filter, Kind, Test, Value};

use crate::{
    assets::IconName,
    theme::{BODY, CAPTION},
    ui::{
        elements::{icon_button, quiet_icon, readable},
        grid::cell_text,
    },
};

/// The user applied another selection of rows.
pub struct FilterChange(pub Filter);

/// A test of a column in the words of the user interface.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Operator {
    Compare(Comparison),
    Contains,
    StartsWith,
    EndsWith,
    IsNull,
    IsNotNull,
}

#[derive(Default)]
pub struct Filters {
    columns: Vec<(SharedString, Kind)>,
    applied: Filter,
    draft: Option<Draft>,
    /// The field for a condition in SQL.
    sql: Option<(Entity<InputState>, Subscription)>,
}

/// The condition that the user writes.
struct Draft {
    /// The position of the condition that the draft replaces.
    position: Option<usize>,
    column: usize,
    operator: Operator,
    input: Entity<InputState>,
    problem: Option<SharedString>,
    _events: Subscription,
}

impl EventEmitter<FilterChange> for Filters {}

impl Operator {
    const ALL: [Self; 11] = [
        Self::Compare(Comparison::Equal),
        Self::Compare(Comparison::NotEqual),
        Self::Compare(Comparison::Less),
        Self::Compare(Comparison::LessOrEqual),
        Self::Compare(Comparison::Greater),
        Self::Compare(Comparison::GreaterOrEqual),
        Self::Contains,
        Self::StartsWith,
        Self::EndsWith,
        Self::IsNull,
        Self::IsNotNull,
    ];

    fn label(self) -> &'static str {
        match self {
            Self::Compare(Comparison::Equal) => "is",
            Self::Compare(Comparison::NotEqual) => "is not",
            Self::Compare(comparison) => comparison.operator(),
            Self::Contains => "contains",
            Self::StartsWith => "starts with",
            Self::EndsWith => "ends with",
            Self::IsNull => "is NULL",
            Self::IsNotNull => "is not NULL",
        }
    }

    fn needs_value(self) -> bool {
        !matches!(self, Self::IsNull | Self::IsNotNull)
    }

    /// Creates the test for a value. Only a comparison depends on the kind of
    /// the column.
    fn test(self, kind: Kind, text: &str) -> Result<Test, SharedString> {
        Ok(match self {
            Self::Compare(comparison) => {
                let value = Value::parse(kind, text)
                    .map_err(|error| SharedString::from(error.to_string()))?;
                Test::Compare(comparison, value)
            }
            Self::Contains => Test::Contains(text.to_owned()),
            Self::StartsWith => Test::StartsWith(text.to_owned()),
            Self::EndsWith => Test::EndsWith(text.to_owned()),
            Self::IsNull => Test::IsNull,
            Self::IsNotNull => Test::IsNotNull,
        })
    }

    /// Returns the operator and the text of the value.
    fn of(test: &Test) -> (Self, SharedString) {
        match test {
            Test::Compare(Comparison::Equal, Value::Null) => {
                (Self::IsNull, SharedString::default())
            }
            Test::Compare(Comparison::NotEqual, Value::Null) => {
                (Self::IsNotNull, SharedString::default())
            }
            Test::Compare(comparison, value) => (Self::Compare(*comparison), cell_text(value)),
            Test::Contains(text) => (Self::Contains, text.clone().into()),
            Test::StartsWith(text) => (Self::StartsWith, text.clone().into()),
            Test::EndsWith(text) => (Self::EndsWith, text.clone().into()),
            Test::IsNull => (Self::IsNull, SharedString::default()),
            Test::IsNotNull => (Self::IsNotNull, SharedString::default()),
        }
    }
}

impl Filters {
    /// Shows the conditions of another table, or the applied conditions.
    pub fn show(
        &mut self,
        columns: Vec<(SharedString, Kind)>,
        applied: Filter,
        cx: &mut Context<Self>,
    ) {
        if self.columns != columns {
            self.draft = None;
            self.sql = None;
        }
        self.columns = columns;
        self.applied = applied;
        cx.notify();
    }

    /// Starts a new condition.
    pub fn add(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.columns.is_empty() {
            return;
        }
        // The first column is most often the key, which needs no search field.
        let column = self
            .columns
            .iter()
            .position(|(_, kind)| *kind == Kind::Text)
            .unwrap_or_default();
        let operator = if self.columns[column].1 == Kind::Text {
            Operator::Contains
        } else {
            Operator::Compare(Comparison::Equal)
        };
        self.start(None, column, operator, SharedString::default(), window, cx);
    }

    fn start(
        &mut self,
        position: Option<usize>,
        column: usize,
        operator: Operator,
        text: SharedString,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let input = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("Value")
                .default_value(text)
        });
        input.update(cx, |input, cx| input.focus(window, cx));
        let events = cx.subscribe_in(&input, window, |this, _, event, _, cx| match event {
            InputEvent::PressEnter { .. } => this.apply_draft(cx),
            InputEvent::Change => {
                if let Some(draft) = &mut this.draft {
                    draft.problem = None;
                }
                cx.notify();
            }
            _ => {}
        });
        self.draft = Some(Draft {
            position,
            column,
            operator,
            input,
            problem: None,
            _events: events,
        });
        cx.notify();
    }

    fn edit(&mut self, position: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(condition) = self.applied.conditions.get(position) else {
            return;
        };
        let (operator, text) = Operator::of(&condition.test);
        let column = self
            .columns
            .iter()
            .position(|(name, _)| **name == condition.column);
        if let Some(column) = column {
            self.start(Some(position), column, operator, text, window, cx);
        }
    }

    fn apply_draft(&mut self, cx: &mut Context<Self>) {
        let Some(draft) = &mut self.draft else {
            return;
        };
        let (name, kind) = self.columns[draft.column].clone();
        let text = draft.input.read(cx).value();
        cx.notify();
        match draft.operator.test(kind, &text) {
            Ok(test) => {
                let condition = Condition {
                    column: name.to_string(),
                    test,
                };
                let position = draft.position;
                self.draft = None;
                let conditions = &mut self.applied.conditions;
                match position.and_then(|position| conditions.get_mut(position)) {
                    Some(place) => *place = condition,
                    None => conditions.push(condition),
                }
                self.apply(cx);
            }
            Err(problem) => draft.problem = Some(problem),
        }
    }

    /// Adds a condition without the fields.
    pub fn add_condition(&mut self, condition: Condition, cx: &mut Context<Self>) {
        self.applied.conditions.push(condition);
        self.apply(cx);
    }

    fn remove(&mut self, position: usize, cx: &mut Context<Self>) {
        if position < self.applied.conditions.len() {
            self.applied.conditions.remove(position);
            self.draft = None;
            self.apply(cx);
        }
    }

    fn clear(&mut self, cx: &mut Context<Self>) {
        self.applied = Filter::default();
        self.draft = None;
        self.sql = None;
        self.apply(cx);
    }

    fn apply(&mut self, cx: &mut Context<Self>) {
        cx.emit(FilterChange(self.applied.clone()));
        cx.notify();
    }

    fn toggle_sql(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        cx.notify();
        if self.sql.take().is_some() {
            if self.applied.sql.take().is_some() {
                self.apply(cx);
            }
            return;
        }
        self.show_sql(window, cx);
        if let Some((input, _)) = &self.sql {
            input.update(cx, |input, cx| input.focus(window, cx));
        }
    }

    fn show_sql(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let text = self.applied.sql.clone().unwrap_or_default();
        let input = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("Condition in SQL, such as total > 100 AND note IS NULL")
                .default_value(text)
        });
        let events = cx.subscribe(&input, |this, input, event, cx| {
            if matches!(event, InputEvent::PressEnter { .. }) {
                let text = input.read(cx).value().trim().to_owned();
                this.applied.sql = Some(text).filter(|text| !text.is_empty());
                this.apply(cx);
            }
        });
        self.sql = Some((input, events));
    }

    fn render_chip(&self, position: usize, cx: &mut Context<Self>) -> AnyElement {
        let condition = &self.applied.conditions[position];
        let (operator, text) = Operator::of(&condition.test);
        let theme = cx.theme();
        let label = SharedString::from(
            format!("{} {} {text}", condition.column, operator.label())
                .trim_end()
                .to_owned(),
        );
        h_flex()
            .flex_none()
            .h(px(24.))
            .rounded(theme.radius)
            .bg(theme.secondary)
            .child(
                Button::new(("condition", position))
                    .ghost()
                    .xsmall()
                    .accessibility_label(format!("Change the condition {label}"))
                    .child(
                        h_flex()
                            .gap_1()
                            .max_w_72()
                            .text_size(BODY)
                            .child(SharedString::from(condition.column.clone()))
                            .child(
                                div()
                                    .flex_none()
                                    .text_color(theme.muted_foreground)
                                    .child(operator.label()),
                            )
                            .child(div().min_w_0().truncate().child(text)),
                    )
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.edit(position, window, cx);
                    })),
            )
            .child(
                icon_button(
                    ("remove-condition", position),
                    IconName::X,
                    format!("Remove the condition {label}"),
                )
                .xsmall()
                .on_click(cx.listener(move |this, _, _, cx| this.remove(position, cx))),
            )
            .into_any_element()
    }

    fn render_draft(&self, draft: &Draft, cx: &mut Context<Self>) -> AnyElement {
        let this = cx.weak_entity();
        let columns = self.columns.clone();
        let column_menu = Button::new("column")
            .outline()
            .xsmall()
            .label(self.columns[draft.column].0.clone())
            .dropdown_caret(true)
            .dropdown_menu({
                let this = this.clone();
                move |menu, _, _| {
                    let menu = menu.scrollable(true).max_h(px(320.));
                    columns
                        .iter()
                        .enumerate()
                        .fold(menu, |menu, (index, column)| {
                            let this = this.clone();
                            menu.item(PopupMenuItem::new(column.0.clone()).on_click(
                                move |_, _, cx| {
                                    let _ = this.update(cx, |this, cx| {
                                        if let Some(draft) = &mut this.draft {
                                            draft.column = index;
                                            draft.problem = None;
                                        }
                                        cx.notify();
                                    });
                                },
                            ))
                        })
                }
            });
        let operator_menu = Button::new("operator")
            .outline()
            .xsmall()
            .label(draft.operator.label())
            .dropdown_caret(true)
            .dropdown_menu(move |menu, _, _| {
                Operator::ALL.into_iter().fold(menu, |menu, operator| {
                    let this = this.clone();
                    menu.item(
                        PopupMenuItem::new(operator.label()).on_click(move |_, _, cx| {
                            let _ = this.update(cx, |this, cx| {
                                if let Some(draft) = &mut this.draft {
                                    draft.operator = operator;
                                    draft.problem = None;
                                }
                                cx.notify();
                            });
                        }),
                    )
                })
            });
        h_flex()
            .flex_none()
            .gap_1()
            .child(column_menu)
            .child(operator_menu)
            .when(draft.operator.needs_value(), |this| {
                this.child(
                    div()
                        .w(px(180.))
                        .child(Input::new(&draft.input).xsmall().aria_label("Value")),
                )
            })
            .child(
                Button::new("apply-condition")
                    .primary()
                    .xsmall()
                    .label("Apply")
                    .on_click(cx.listener(|this, _, _, cx| this.apply_draft(cx))),
            )
            .child(
                icon_button("cancel-condition", IconName::X, "Cancel")
                    .xsmall()
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.draft = None;
                        cx.notify();
                    })),
            )
            .children(draft.problem.clone().map(|problem| {
                div()
                    .text_size(CAPTION)
                    .text_color(cx.theme().red)
                    .child(readable(problem))
            }))
            .into_any_element()
    }
}

impl Render for Filters {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // Another part of the app can have applied a condition in SQL.
        if self.applied.sql.is_some() && self.sql.is_none() {
            self.show_sql(window, cx);
        }
        let edited = self.draft.as_ref().and_then(|draft| draft.position);
        let chips: Vec<AnyElement> = (0..self.applied.conditions.len())
            .filter(|position| Some(*position) != edited)
            .map(|position| self.render_chip(position, cx))
            .collect();
        let draft = self.draft.take();
        let fields = draft.as_ref().map(|draft| self.render_draft(draft, cx));
        self.draft = draft;
        let has_filter = self.applied != Filter::default();
        h_flex()
            .id("filters")
            .flex_none()
            .min_h(px(36.))
            .px_4()
            .py_1p5()
            .gap_2()
            .border_b_1()
            .border_color(cx.theme().border)
            .child(quiet_icon(IconName::ListFilter, cx))
            .child(
                h_flex()
                    .flex_1()
                    .min_w_0()
                    .flex_wrap()
                    .gap_1p5()
                    .children(chips)
                    .children(fields)
                    .when(self.draft.is_none(), |this| {
                        this.child(
                            Button::new("add-condition")
                                .ghost()
                                .xsmall()
                                .icon(Icon::new(IconName::Plus))
                                .label("Add a condition")
                                .on_click(cx.listener(|this, _, window, cx| this.add(window, cx))),
                        )
                    })
                    .children(self.sql.as_ref().map(|(input, _)| {
                        div().flex_1().min_w(px(240.)).child(
                            Input::new(input)
                                .xsmall()
                                .font_family(cx.theme().mono_font_family.clone())
                                .aria_label("Condition in SQL"),
                        )
                    })),
            )
            .when(has_filter, |this| {
                this.child(
                    Button::new("clear-conditions")
                        .ghost()
                        .xsmall()
                        .label("Clear")
                        .on_click(cx.listener(|this, _, _, cx| this.clear(cx))),
                )
            })
            .child(
                Button::new("sql-condition")
                    .ghost()
                    .xsmall()
                    .label("SQL")
                    .tooltip("Write a condition in SQL")
                    .selected(self.sql.is_some())
                    .on_click(cx.listener(|this, _, window, cx| this.toggle_sql(window, cx))),
            )
    }
}

/// Returns the condition that selects the rows with a value.
pub fn equals(column: &str, value: &Value) -> Condition {
    Condition {
        column: column.to_owned(),
        test: match value {
            Value::Null => Test::IsNull,
            value => Test::Compare(Comparison::Equal, value.clone()),
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_test_returns_to_its_operator() {
        for operator in Operator::ALL {
            let test = operator.test(Kind::Integer, "7").unwrap();
            let (returned, text) = Operator::of(&test);
            assert_eq!(returned, operator);
            assert_eq!(text, if operator.needs_value() { "7" } else { "" });
        }
    }

    #[test]
    fn a_comparison_checks_the_value() {
        let equal = Operator::Compare(Comparison::Equal);
        assert!(equal.test(Kind::Integer, "many").is_err());
        assert!(Operator::Contains.test(Kind::Integer, "many").is_ok());
    }
}
