//! The results of a console, and its page without results.

use gpui_kit::{
    AnyElement, Context, InteractiveElement as _, IntoElement as _, ParentElement as _, Role,
    SharedString, StatefulInteractiveElement as _, Styled as _,
    component::{
        ActiveTheme as _, Icon, Sizable as _,
        button::{Button, ButtonVariants as _},
        h_flex,
        tab::{Tab, TabBar},
        tooltip::Tooltip,
        v_flex,
    },
    div,
    prelude::FluentBuilder as _,
    px,
};

use super::{
    Activity, ConsoleEvent, ConsoleTab, Shown, View,
    answers::{Answer, Content},
    examples::{Example, examples},
};
use crate::{
    actions::{Export, WINDOW_CONTEXT},
    assets::IconName,
    format,
    model::State,
    theme::BODY,
    ui::{
        elements::{Placeholder, caption, code, copy, icon_button, reading},
        grid::tabular_figures,
        sql::log::render_line,
    },
};

const FOOTER_HEIGHT: f32 = 28.;
/// The largest number of characters of a text on the screen. A longer text makes the
/// layout slow. The copy has all characters.
const TEXT_LIMIT: usize = 20_000;
/// The width of the list with the examples.
const EXAMPLES_WIDTH: f32 = 460.;

impl ConsoleTab {
    pub(super) fn render_results(&self, cx: &mut Context<Self>) -> AnyElement {
        if self.answers.is_empty() && self.log.is_empty() {
            if let Activity::Running { label, .. } = &self.activity {
                return reading(*label, cx).into_any_element();
            }
            return self.render_start(cx);
        }
        let answer = self.answer();
        v_flex()
            .size_full()
            .children(self.render_result_tabs(cx))
            .child(div().flex_1().min_h_0().child(match answer {
                Some(answer) => render_answer(answer, cx),
                None => self.render_log(cx),
            }))
            .children(answer.map(|answer| self.render_footer(answer, cx)))
            .into_any_element()
    }

    /// Explains the first steps in a tab without results.
    fn render_start(&self, cx: &mut Context<Self>) -> AnyElement {
        let connections = self.connections.read(cx);
        let Some(entry) = self.id.as_ref().and_then(|id| connections.entry(id)) else {
            return Placeholder::new(IconName::SquareTerminal, "Select a connection")
                .explanation("The connection above the editor runs the commands.")
                .render(cx)
                .into_any_element();
        };
        match &entry.state {
            State::Store(open) => {
                if let Some(kind) = self.kind(cx).filter(|_| self.is_empty(cx)) {
                    let contents = open.contents();
                    let collection = contents.first().map(|entry| entry.place.name());
                    return render_examples(examples(kind, collection), cx);
                }
                Placeholder::new(IconName::Play, "The results appear here")
                    .explanation(
                        "Press ⌘Return to run the command at the cursor, or ⇧⌘Return to run all \
                         commands.",
                    )
                    .render(cx)
                    .into_any_element()
            }
            State::Connecting(_) => reading("Connecting…", cx).into_any_element(),
            State::Closed | State::Open(_) => {
                let id = entry.saved.id.clone();
                let name = &entry.saved.name;
                Placeholder::new(IconName::Unplug, format!("{name} is not connected"))
                    .action(
                        Button::new("connect")
                            .outline()
                            .small()
                            .label("Connect")
                            .on_click(cx.listener(move |_, _, _, cx| {
                                cx.emit(ConsoleEvent::Connect(id.clone()));
                            })),
                    )
                    .render(cx)
                    .into_any_element()
            }
        }
    }

    /// Shows a tab for every result, and the views of the selected result.
    fn render_result_tabs(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let has_log = !self.log.is_empty();
        let count = self.answers.len();
        let has_tabs = count + usize::from(has_log) > 1;
        let views = self.answer().and_then(|answer| render_views(answer, cx));
        if !has_tabs && views.is_none() {
            return None;
        }
        let results = self.answers.iter().enumerate().map(|(index, answer)| {
            let (name, command) = (format!("Result {}", index + 1), answer.command.clone());
            Tab::new().aria_label(name.clone()).child(
                div()
                    .id(("result", index))
                    .tooltip(move |window, cx| Tooltip::new(command.clone()).build(window, cx))
                    .child(name),
            )
        });
        let messages = has_log.then(|| Tab::new().label(format!("Messages ({})", self.log.len())));
        let selected = match self.shown {
            Shown::Answer(index) => index,
            Shown::Log => count,
        };
        let tabs = has_tabs.then(|| {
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
                .children(results.chain(messages).collect::<Vec<_>>())
        });
        let bar = h_flex()
            .flex_none()
            .min_h_10()
            .gap_3()
            .px_4()
            .border_b_1()
            .border_color(cx.theme().border)
            // The line of the selected tab covers the border of the bar.
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .self_end()
                    .mb(px(-1.))
                    .children(tabs),
            )
            .children(views);
        Some(bar.into_any_element())
    }

    fn render_log(&self, cx: &mut Context<Self>) -> AnyElement {
        let lines = self.log.iter().enumerate();
        let lines = lines.map(|(index, line)| render_line(index, line, &self.editor, cx));
        v_flex()
            .id("messages")
            .size_full()
            .overflow_y_scroll()
            .children(lines.collect::<Vec<_>>())
            .into_any_element()
    }

    fn render_footer(&self, answer: &Answer, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme();
        // A text can have many megabytes, so only a click copies it.
        let text = match &answer.content {
            Content::Value(value) if value.as_text().is_some() => Some(value.clone()),
            _ => None,
        };
        let is_plan = matches!(answer.content, Content::Plan(_));
        // The table of the elements has other rows than the result.
        let count = match (answer.view, &answer.graph) {
            (View::Elements, Some(graph)) => Some(graph.read(cx).size()),
            _ => answer.content.count_text(),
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
            .children(count.map(|text| caption(text, cx).flex_none()))
            .children(answer.note().map(|note| {
                h_flex()
                    .min_w_0()
                    .gap_1()
                    .child(
                        Icon::new(IconName::TriangleAlert)
                            .xsmall()
                            .text_color(theme.yellow),
                    )
                    .child(caption(note, cx).truncate())
            }))
            .child(div().flex_1())
            .when(!is_plan, |this| {
                this.child(caption(format::duration(answer.elapsed), cx).flex_none())
            })
            .children(text.map(|text| {
                icon_button("copy-result", IconName::Copy, "Copy the text")
                    .xsmall()
                    .on_click(move |_, window, cx| {
                        let text = text.as_text().unwrap_or_default().to_owned();
                        copy(text, "text", window, cx);
                    })
            }))
            .child(
                icon_button("export-result", IconName::Download, "Export the result…")
                    .xsmall()
                    .tooltip_with_action("Export the result…", &Export, Some(WINDOW_CONTEXT))
                    .on_click(cx.listener(|this, _, window, cx| this.export(window, cx))),
            )
            .into_any_element()
    }
}

/// Lets the user select another view of a result.
fn render_views(answer: &Answer, cx: &mut Context<ConsoleTab>) -> Option<AnyElement> {
    if answer.views.len() < 2 {
        return None;
    }
    let views = answer.views.clone();
    let selected = views.iter().position(|view| *view == answer.view);
    let tabs = views.iter().map(|view| Tab::new().label(view.label()));
    let bar = TabBar::new("result-views")
        .segmented()
        .small()
        .selected_index(selected.unwrap_or_default())
        .children(tabs.collect::<Vec<_>>())
        .on_click(cx.listener(move |this, index: &usize, window, cx| {
            if let Some(view) = views.get(*index) {
                this.show_view(*view, window, cx);
            }
        }));
    Some(div().flex_none().child(bar).into_any_element())
}

fn render_answer(answer: &Answer, cx: &mut Context<ConsoleTab>) -> AnyElement {
    if let Content::Documents(_) = &answer.content
        && answer.content.count() == 0
    {
        return Placeholder::new(IconName::Braces, "The command returned no documents")
            .render(cx)
            .into_any_element();
    }
    let element = match answer.view {
        View::Graph => answer.graph.clone().map(|graph| graph.into_any_element()),
        View::Elements => answer.elements.clone().map(|grid| grid.into_any_element()),
        View::Tree => answer.tree.clone().map(|tree| tree.into_any_element()),
        View::Table => answer.grid.clone().map(|grid| grid.into_any_element()),
        View::Text => match &answer.content {
            Content::Value(value) => value.as_text().map(|text| render_text(text, cx)),
            _ => None,
        },
    };
    element.unwrap_or_else(|| div().into_any_element())
}

/// Shows a text with its line breaks.
fn render_text(text: &str, cx: &mut Context<ConsoleTab>) -> AnyElement {
    let end = text.char_indices().nth(TEXT_LIMIT).map(|(end, _)| end);
    let shown = SharedString::from(text[..end.unwrap_or(text.len())].to_owned());
    let note = end.map(|_| {
        let limit = format::digits(TEXT_LIMIT);
        format!("Yorozu shows the first {limit} characters. Copy or export the text to read more.")
    });
    v_flex()
        .id("result-text")
        .size_full()
        .overflow_y_scroll()
        .p_4()
        .gap_3()
        .child(code(shown, cx).text_size(BODY))
        .children(note.map(|note| caption(note, cx)))
        .into_any_element()
}

/// Shows commands that fill the empty editor.
fn render_examples(examples: [Example; 3], cx: &mut Context<ConsoleTab>) -> AnyElement {
    let buttons = examples.into_iter().enumerate().map(|(index, example)| {
        let text = SharedString::from(example.text);
        Button::new(("example", index))
            .ghost()
            .w_full()
            .h_auto()
            .accessibility_label(format!("{}: {text}", example.title))
            .child(
                v_flex()
                    .w_full()
                    .py_1()
                    .gap_0p5()
                    .items_start()
                    .child(caption(example.title, cx))
                    .child(code(text.clone(), cx).text_size(BODY)),
            )
            .on_click(cx.listener(move |this, _, window, cx| {
                this.set_text(text.clone(), window, cx);
                this.editor
                    .update(cx, |editor, cx| editor.focus(window, cx));
            }))
    });
    v_flex()
        .size_full()
        .items_center()
        .justify_center()
        .p_6()
        .child(
            v_flex()
                .w_full()
                .max_w(px(EXAMPLES_WIDTH))
                .gap_1()
                .child(
                    div()
                        .id("examples")
                        .role(Role::Heading)
                        .px_2p5()
                        .pb_1()
                        .text_size(BODY)
                        .child("Start with an example"),
                )
                .children(buttons),
        )
        .into_any_element()
}
