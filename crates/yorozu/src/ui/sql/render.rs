//! The layout of a tab with an SQL editor.

use gpui_kit::{
    AnyElement, Context, InteractiveElement as _, IntoElement, ParentElement as _, Render,
    SharedString, StatefulInteractiveElement as _, Styled as _, Window,
    component::{
        ActiveTheme as _, Disableable as _, Sizable as _,
        button::{Button, ButtonVariants as _},
        empty::EmptyContent,
        h_flex,
        input::Editor,
        menu::{DropdownMenu as _, PopupMenuItem},
        resizable::{resizable_panel, v_resizable},
        spinner::Spinner,
        tab::{Tab, TabBar},
        v_flex,
    },
    div,
    prelude::FluentBuilder as _,
    px,
};

use super::{Activity, Question, Shown, SqlEvent, SqlTab, answers::Answer, log::render_line};
use crate::{
    actions::{
        Commit, ExplainStatement, Export, FormatSql, RollBack, RunAll, RunStatement, SQL_CONTEXT,
        StopStatement, ToggleProtection, WINDOW_CONTEXT, dispatch,
    },
    assets::IconName,
    format,
    model::State,
    settings::Settings,
    theme::{BODY, connection_color, protected_color},
    ui::{
        elements::{banner, caption, empty, icon_button, reading, tag},
        grid::tabular_figures,
    },
};

const HEADER_HEIGHT: f32 = 44.;
const FOOTER_HEIGHT: f32 = 28.;
const EDITOR_HEIGHT: f32 = 300.;
const EDITOR_HEIGHTS: (f32, f32) = (96., 2_000.);

impl SqlTab {
    /// Shows the connection, and lets the user select another one.
    fn render_connection(&self, cx: &mut Context<Self>) -> AnyElement {
        let connections = self.connections.read(cx);
        let entry = self.id.as_ref().and_then(|id| connections.entry(id));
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
        let (this, current) = (cx.weak_entity(), self.id.clone());
        Button::new("sql-connection")
            .outline()
            .small()
            .child(
                h_flex()
                    .gap_2()
                    .children(color.map(|color| div().size_2().rounded_full().bg(color)))
                    .child(label),
            )
            .dropdown_caret(true)
            .disabled(!self.can_change_connection())
            .tooltip("The connection that runs the statements")
            .dropdown_menu(move |menu, _, _| {
                choices.iter().fold(menu, |menu, (id, name)| {
                    let (this, id) = (this.clone(), id.clone());
                    menu.item(
                        PopupMenuItem::new(name.clone())
                            .checked(current.as_ref() == Some(&id))
                            .on_click(move |_, _, cx| {
                                let _ = this.update(cx, |this, cx| {
                                    this.set_connection(Some(id.clone()), cx);
                                });
                            }),
                    )
                })
            })
            .into_any_element()
    }

    fn render_run(&self, is_ready: bool, cx: &mut Context<Self>) -> AnyElement {
        if self.is_running() {
            return Button::new("stop")
                .danger()
                .small()
                .icon(IconName::Square)
                .label("Stop")
                .tooltip_with_action("Stop the statement", &StopStatement, Some(SQL_CONTEXT))
                .on_click(cx.listener(|this, _, _, _| this.stop()))
                .into_any_element();
        }
        Button::new("run")
            .primary()
            .small()
            .icon(IconName::Play)
            .label("Run")
            .disabled(!is_ready)
            .tooltip_with_action(
                "Run the selected text, or the statement at the cursor",
                &RunStatement,
                Some(SQL_CONTEXT),
            )
            .on_click(cx.listener(|this, _, window, cx| this.run_selection(window, cx)))
            .into_any_element()
    }

    fn render_header(&self, cx: &mut Context<Self>) -> AnyElement {
        let is_ready = self.id.is_some() && !self.is_empty(cx) && !self.is_running();
        let command = |id: &'static str, label: &'static str| {
            Button::new(id)
                .ghost()
                .small()
                .label(label)
                .disabled(!is_ready)
        };
        h_flex()
            .flex_none()
            .h(px(HEADER_HEIGHT))
            .gap_1()
            .px_4()
            .border_b_1()
            .border_color(cx.theme().border)
            .child(self.render_connection(cx))
            .child(div().w_2())
            .child(self.render_run(is_ready, cx))
            .child(
                command("run-all", "Run all")
                    .tooltip_with_action("Run every statement", &RunAll, Some(SQL_CONTEXT))
                    .on_click(cx.listener(|this, _, window, cx| this.run_all(window, cx))),
            )
            .child(
                command("explain", "Explain")
                    .tooltip_with_action(
                        "Show how the server would run the statement",
                        &ExplainStatement,
                        Some(SQL_CONTEXT),
                    )
                    .on_click(cx.listener(|this, _, window, cx| this.explain(window, cx))),
            )
            .child(
                command("format", "Format")
                    .icon(IconName::WandSparkles)
                    .tooltip_with_action(
                        "Arrange the lines and the keywords",
                        &FormatSql,
                        Some(SQL_CONTEXT),
                    )
                    .on_click(cx.listener(|this, _, window, cx| this.format(window, cx))),
            )
            .child(div().flex_1())
            .when(self.is_in_transaction(), |this| {
                this.child(self.render_transaction(cx))
            })
            .into_any_element()
    }

    /// Shows that the server waits for the end of the transaction.
    fn render_transaction(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let is_running = self.is_running();
        let command = |id: &'static str, label: &'static str| {
            Button::new(id)
                .outline()
                .small()
                .label(label)
                .disabled(is_running)
        };
        h_flex()
            .flex_none()
            .gap_2()
            .child(tag("Transaction open", cx.theme().blue))
            .child(
                command("commit", "Commit")
                    .tooltip_with_action("Save the changes", &Commit, Some(SQL_CONTEXT))
                    .on_click(cx.listener(|this, _, _, cx| this.end_transaction(true, cx))),
            )
            .child(
                command("roll-back", "Roll back")
                    .tooltip_with_action("Discard the changes", &RollBack, Some(SQL_CONTEXT))
                    .on_click(cx.listener(|this, _, _, cx| this.end_transaction(false, cx))),
            )
    }

    /// Asks for a decision below the editor. The text stays visible.
    fn render_question(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let cancel = Button::new("cancel-run")
            .ghost()
            .xsmall()
            .label("Cancel")
            .on_click(cx.listener(|this, _, _, cx| {
                this.question = None;
                cx.notify();
            }));
        let (icon, color, content) = match self.question.as_ref()? {
            Question::Refused(refusal) => (
                IconName::Lock,
                protected_color(cx),
                h_flex()
                    .w_full()
                    .gap_3()
                    .child(div().flex_1().min_w_0().child(refusal.to_string()))
                    .child(cancel)
                    .child(
                        Button::new("allow")
                            .outline()
                            .xsmall()
                            .label("Allow changes…")
                            .on_click(dispatch(ToggleProtection)),
                    ),
            ),
            Question::Dangers(statements) => {
                let mut reasons: Vec<&str> = statements
                    .iter()
                    .flat_map(|statement| &statement.dangers)
                    .map(|danger| danger.reason.as_str())
                    .collect();
                reasons.dedup();
                (
                    IconName::TriangleAlert,
                    cx.theme().red,
                    h_flex()
                        .w_full()
                        .gap_3()
                        .child(
                            v_flex().flex_1().min_w_0().gap_0p5().children(
                                reasons
                                    .into_iter()
                                    .map(|reason| div().child(reason.to_owned())),
                            ),
                        )
                        .child(cancel)
                        .child(
                            Button::new("run-anyway")
                                .danger()
                                .xsmall()
                                .label("Run anyway")
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.run_anyway(window, cx);
                                })),
                        ),
                )
            }
        };
        Some(banner(icon, color, content, cx).into_any_element())
    }

    fn render_results(&self, cx: &mut Context<Self>) -> AnyElement {
        if let Activity::Running { label, .. } = &self.activity
            && self.answers.is_empty()
            && self.log.is_empty()
        {
            return reading(*label, cx).into_any_element();
        }
        if self.answers.is_empty() && self.log.is_empty() {
            return self.render_start(cx);
        }
        let answer = match self.shown {
            Shown::Answer(index) => self.answers.get(index).map(|answer| (index, answer)),
            Shown::Log => None,
        };
        v_flex()
            .size_full()
            .children(self.render_result_tabs(cx))
            .child(div().flex_1().min_h_0().child(match answer {
                Some((_, answer)) => answer.grid.clone().into_any_element(),
                None => self.render_log(cx),
            }))
            .children(answer.map(|(index, answer)| self.render_footer(index, answer, cx)))
            .into_any_element()
    }

    /// Explains the first steps in a tab without results.
    fn render_start(&self, cx: &mut Context<Self>) -> AnyElement {
        let connections = self.connections.read(cx);
        let Some(entry) = self.id.as_ref().and_then(|id| connections.entry(id)) else {
            let explanation = "The connection above the editor runs the statements.";
            return empty(
                IconName::FileCode,
                "Select a connection",
                Some(explanation.into()),
            )
            .into_any_element();
        };
        match entry.state {
            State::Open(_) => {
                let explanation = "Press ⌘Return to run the statement at the cursor, or \
                                   ⇧⌘Return to run all statements.";
                empty(
                    IconName::Play,
                    "The results appear here",
                    Some(explanation.into()),
                )
                .into_any_element()
            }
            State::Closed => {
                let id = entry.saved.id.clone();
                let name = &entry.saved.name;
                let connect = Button::new("connect")
                    .outline()
                    .small()
                    .label("Connect")
                    .on_click(cx.listener(move |_, _, _, cx| {
                        cx.emit(SqlEvent::Connect(id.clone()));
                    }));
                empty(IconName::Unplug, format!("{name} is not connected"), None)
                    .content(EmptyContent::new().child(connect))
                    .into_any_element()
            }
            _ => reading("Connecting…", cx).into_any_element(),
        }
    }

    /// Shows a tab for every result, if the statements have more than one.
    fn render_result_tabs(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let has_log = !self.log.is_empty();
        if self.answers.len() + usize::from(has_log) < 2 {
            return None;
        }
        let count = self.answers.len();
        let results = self.answers.iter().enumerate().map(|(index, answer)| {
            Tab::new()
                .aria_label(format!("Result {}", index + 1))
                .child(
                    div()
                        .id(("result", index))
                        .tooltip({
                            let statement = answer.statement.clone();
                            move |window, cx| {
                                gpui_kit::component::tooltip::Tooltip::new(statement.clone())
                                    .build(window, cx)
                            }
                        })
                        .child(format!("Result {}", index + 1)),
                )
        });
        let messages = has_log.then(|| Tab::new().label(format!("Messages ({})", self.log.len())));
        let selected = match self.shown {
            Shown::Answer(index) => index,
            Shown::Log => count,
        };
        Some(
            div()
                .flex_none()
                .px_4()
                .child(
                    TabBar::new("results")
                        .underline()
                        .small()
                        .selected_index(selected)
                        .on_click(cx.listener(move |this, index: &usize, _, cx| {
                            this.shown = if *index < count {
                                Shown::Answer(*index)
                            } else {
                                Shown::Log
                            };
                            cx.notify();
                        }))
                        .children(results.chain(messages).collect::<Vec<_>>()),
                )
                .into_any_element(),
        )
    }

    fn render_log(&self, cx: &mut Context<Self>) -> AnyElement {
        let lines: Vec<_> = self
            .log
            .iter()
            .enumerate()
            .map(|(index, line)| render_line(index, line, &self.editor, cx))
            .collect();
        v_flex()
            .id("messages")
            .size_full()
            .overflow_y_scroll()
            .children(lines)
            .into_any_element()
    }

    fn render_footer(&self, index: usize, answer: &Answer, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme();
        let suffix = if answer.rest.is_some() {
            " shown, more below"
        } else {
            ""
        };
        let limit = format::digits(Settings::get(cx).result_limit());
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
                format!("{}{suffix}", format::count(answer.count, "row")),
                cx,
            ))
            .when(answer.rest.is_some(), |this| {
                this.child(
                    Button::new("load-more")
                        .ghost()
                        .xsmall()
                        .label(format!("Load {limit} more"))
                        .disabled(self.is_running())
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.read_more(index, window, cx);
                        })),
                )
            })
            .when(answer.is_reading, |this| {
                this.child(Spinner::new().xsmall())
            })
            .children(
                answer
                    .problem
                    .clone()
                    .map(|problem| caption(problem, cx).truncate().text_color(theme.red)),
            )
            .child(div().flex_1())
            .child(caption(format::duration(answer.elapsed), cx))
            .child(
                icon_button("export-result", IconName::Download, "Export the result…")
                    .xsmall()
                    .tooltip_with_action("Export the result…", &Export, Some(WINDOW_CONTEXT))
                    .on_click(cx.listener(|this, _, window, cx| this.export(window, cx))),
            )
            .into_any_element()
    }
}

impl Render for SqlTab {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let editor = v_flex()
            .size_full()
            .child(
                div().flex_1().min_h_0().child(
                    Editor::new(&self.editor)
                        .h_full()
                        .appearance(false)
                        .aria_label("SQL"),
                ),
            )
            .children(self.render_question(cx));
        v_flex()
            .id("sql")
            .key_context(SQL_CONTEXT)
            .size_full()
            .bg(cx.theme().background)
            .on_action(cx.listener(|this, _: &RunStatement, window, cx| {
                this.run_selection(window, cx);
            }))
            .on_action(cx.listener(|this, _: &RunAll, window, cx| this.run_all(window, cx)))
            .on_action(cx.listener(|this, _: &StopStatement, _, _| this.stop()))
            .on_action(cx.listener(|this, _: &ExplainStatement, window, cx| {
                this.explain(window, cx);
            }))
            .on_action(cx.listener(|this, _: &FormatSql, window, cx| this.format(window, cx)))
            .on_action(cx.listener(|this, _: &Commit, _, cx| this.end_transaction(true, cx)))
            .on_action(cx.listener(|this, _: &RollBack, _, cx| this.end_transaction(false, cx)))
            .child(self.render_header(cx))
            .child(
                div().flex_1().min_h_0().child(
                    v_resizable("sql-rows")
                        .child(
                            resizable_panel()
                                .size(px(EDITOR_HEIGHT))
                                .size_range(px(EDITOR_HEIGHTS.0)..px(EDITOR_HEIGHTS.1))
                                .child(editor),
                        )
                        .child(resizable_panel().child(self.render_results(cx))),
                ),
            )
    }
}
