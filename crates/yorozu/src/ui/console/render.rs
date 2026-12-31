//! The layout of a console.

use gpui_kit::{
    AnyElement, Context, InteractiveElement as _, IntoElement, ParentElement as _, Render,
    SharedString, Styled as _, Window,
    component::{
        ActiveTheme as _, Disableable as _, Sizable as _,
        button::{Button, ButtonVariants as _},
        h_flex,
        input::Editor,
        menu::{DropdownMenu as _, PopupMenuItem},
        resizable::{resizable_panel, v_resizable},
        v_flex,
    },
    div,
    prelude::FluentBuilder as _,
    px,
};
use yorozu_core::{DatabaseKind, Place, PlaceKind};

use super::{ConsoleTab, run::is_refused};
use crate::{
    actions::{
        ExplainStatement, RunAll, RunStatement, SQL_CONTEXT, StopStatement, ToggleProtection,
        dispatch,
    },
    assets::IconName,
    format,
    settings::{RESULT_LIMITS, Settings},
    theme::{connection_color, protected_color},
    ui::elements::{banner, caption},
};

const HEADER_HEIGHT: f32 = 44.;
const EDITOR_HEIGHT: f32 = 220.;
/// The smallest height shows three lines. The largest one has no meaning.
const EDITOR_HEIGHTS: (f32, f32) = (96., 2_000.);
/// The widest name of a database in the header.
const PLACE_WIDTH: f32 = 200.;

/// Explains a database that the server creates with its first document.
const MISSING: &str = "not created yet";

/// Returns the name of a database for the screen. A number needs a noun.
fn place_name(place: &Place) -> SharedString {
    match place.kind {
        PlaceKind::KeySpace => format!("Database {}", place.name()).into(),
        _ => place.name().to_owned().into(),
    }
}

impl ConsoleTab {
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
            .filter(|entry| matches!(entry.saved.kind(), DatabaseKind::Store(_)))
            .map(|entry| (entry.saved.id.clone(), entry.saved.name.clone()))
            .collect();
        let (this, current) = (cx.weak_entity(), self.id.clone());
        Button::new("console-connection")
            .outline()
            .small()
            .accessibility_label(format!("Connection: {label}"))
            .child(
                h_flex()
                    .gap_2()
                    .children(color.map(|color| div().size_2().rounded_full().bg(color)))
                    .child(label),
            )
            .dropdown_caret(true)
            .disabled(self.is_running())
            .tooltip("The connection that runs the commands")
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

    /// Shows the database for the commands, and lets the user select another one.
    fn render_place(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let current = self.place(cx)?;
        let is_missing = self.is_missing(&current, cx);
        let label = |place: &Place, is_missing: bool| match (place_name(place), is_missing) {
            (name, true) => SharedString::from(format!("{name}, {MISSING}")),
            (name, false) => name,
        };
        let choices: Vec<(Place, SharedString)> = self
            .places(cx)
            .into_iter()
            .map(|place| {
                let label = label(&place, self.is_missing(&place, cx));
                (place, label)
            })
            .collect();
        let this = cx.weak_entity();
        let button = Button::new("console-place")
            .outline()
            .small()
            .accessibility_label(format!("Database: {}", label(&current, is_missing)))
            .child(
                div()
                    .max_w(px(PLACE_WIDTH))
                    .truncate()
                    .child(place_name(&current)),
            )
            .when(is_missing, |this| {
                this.child(caption(MISSING, cx).flex_none())
            })
            .dropdown_caret(true)
            .disabled(self.is_running() || choices.is_empty())
            .tooltip("The database for the commands")
            .dropdown_menu(move |menu, _, _| {
                let menu = menu.scrollable(true);
                choices.iter().fold(menu, |menu, (place, label)| {
                    let (this, choice) = (this.clone(), place.clone());
                    menu.item(
                        PopupMenuItem::new(label.clone())
                            .checked(current == *place)
                            .on_click(move |_, _, cx| {
                                let _ = this.update(cx, |this, cx| {
                                    this.set_place(Some(choice.clone()), cx);
                                });
                            }),
                    )
                })
            });
        Some(button.into_any_element())
    }

    /// Shows the largest number of documents or rows. The SQL editors use the same number.
    fn render_limit(&self, cx: &mut Context<Self>) -> AnyElement {
        let current = Settings::get(cx).result_limit();
        Button::new("console-limit")
            .ghost()
            .small()
            .label(format!("Limit {}", format::digits(current)))
            .dropdown_caret(true)
            .tooltip("The largest number of documents or rows in a result")
            .dropdown_menu(move |menu, _, _| {
                RESULT_LIMITS.iter().fold(menu, |menu, limit| {
                    menu.item(
                        PopupMenuItem::new(format::digits(*limit))
                            .checked(current == *limit)
                            .on_click(|_, _, cx| {
                                Settings::update(cx, |values| values.result_limit = *limit);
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
                .tooltip_with_action("Stop the command", &StopStatement, Some(SQL_CONTEXT))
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
                "Run the selected text, or the command at the cursor",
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
            .children(self.render_place(cx))
            .child(div().w_2())
            .child(self.render_run(is_ready, cx))
            .child(
                command("run-all", "Run all")
                    .tooltip_with_action("Run every command", &RunAll, Some(SQL_CONTEXT))
                    .on_click(cx.listener(|this, _, window, cx| this.run_all(window, cx))),
            )
            .when(self.has_plans(cx), |this| {
                this.child(
                    command("explain", "Explain")
                        .tooltip_with_action(
                            "Show how the server would run the command",
                            &ExplainStatement,
                            Some(SQL_CONTEXT),
                        )
                        .on_click(cx.listener(|this, _, window, cx| this.explain(window, cx))),
                )
            })
            .child(div().flex_1())
            .child(self.render_limit(cx))
            .into_any_element()
    }

    /// Asks for a decision below the editor. The text stays visible.
    fn render_question(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let commands = &self.question.as_ref()?.commands;
        // Without the connection, the button asks the window to connect.
        let is_refused = self
            .store(cx)
            .is_some_and(|store| is_refused(&store, commands));
        let dangers = self.question();
        let run = |label: &'static str| {
            Button::new("run-anyway")
                .xsmall()
                .label(label)
                .on_click(cx.listener(|this, _, window, cx| {
                    this.run_anyway(window, cx);
                }))
        };
        let (icon, color, texts, button) = if is_refused {
            let text = "This connection is protected, and the command can change data. Allow \
                        changes before you run the command.";
            let allow = Button::new("allow")
                .outline()
                .xsmall()
                .label("Allow changes…")
                .on_click(dispatch(ToggleProtection));
            (
                IconName::Lock,
                protected_color(cx),
                vec![text.to_owned()],
                allow,
            )
        } else if dangers.is_empty() {
            let text = "The connection accepts changes now. Run the command to continue.";
            let color = cx.theme().blue;
            (
                IconName::LockOpen,
                color,
                vec![text.to_owned()],
                run("Run").primary(),
            )
        } else {
            let button = run("Run anyway").danger();
            (IconName::TriangleAlert, cx.theme().red, dangers, button)
        };
        let texts = texts.into_iter().map(|text| div().child(text));
        let content = h_flex()
            .w_full()
            .gap_3()
            .child(v_flex().flex_1().min_w_0().gap_0p5().children(texts))
            .child(
                Button::new("cancel-run")
                    .ghost()
                    .xsmall()
                    .label("Cancel")
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.question = None;
                        cx.notify();
                    })),
            )
            .child(button);
        Some(banner(icon, color, content, cx).into_any_element())
    }
}

impl Render for ConsoleTab {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let editor = v_flex()
            .size_full()
            .child(
                div().flex_1().min_h_0().child(
                    Editor::new(&self.editor)
                        .h_full()
                        .appearance(false)
                        .aria_label("Commands"),
                ),
            )
            .children(self.render_question(cx));
        v_flex()
            .id("console")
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
            .child(self.render_header(cx))
            .child(
                div().flex_1().min_h_0().child(
                    v_resizable("console-rows")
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
