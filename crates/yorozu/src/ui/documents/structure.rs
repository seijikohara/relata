//! The description of a place: its fields, its indexes, and the commands that create it.

use gpui_kit::{
    AnyElement, App, AppContext as _, Context, Entity, InteractiveElement as _, IntoElement,
    ParentElement as _, Role, SharedString, StatefulInteractiveElement as _, Styled as _, Window,
    component::{
        ActiveTheme as _, Sizable as _, StyledExt as _,
        button::Button,
        h_flex,
        input::{Editor, EditorState},
        scroll::ScrollableElement as _,
        v_flex,
    },
    div,
    prelude::FluentBuilder as _,
    px, relative,
};
use yorozu_core::{Control, Error, Listing, StoreKind, Structure};

use super::DocumentsTab;
use crate::{
    assets::IconName,
    format,
    theme::BODY,
    ui::{
        console::highlight,
        elements::{Placeholder, caption, copy, icon_button, reading},
    },
};

const ROW_HEIGHT: f32 = 28.;
/// The number of rows of a table. A collection can have thousands of fields.
const SHOWN_ROWS: usize = 500;
/// The height of a line of the definition, as a multiple of the text size.
const LINE_HEIGHT: f32 = 1.5;
const DEFINITION_PADDING: f32 = 24.;
const DEFINITION_HEIGHTS: (f32, f32) = (60., 420.);

/// The state of the description.
#[derive(Default)]
pub(super) struct Description {
    /// The number of the request. An older answer has no use.
    request: u64,
    state: State,
}

#[derive(Default)]
enum State {
    #[default]
    Unknown,
    Reading(Control),
    Known(Box<Structure>, Option<Entity<EditorState>>),
    Failed(SharedString),
}

impl Description {
    /// Stops the request, and forgets the structure.
    pub fn reset(&mut self) {
        if let State::Reading(control) = &self.state {
            control.cancel();
        }
        self.request += 1;
        self.state = State::Unknown;
    }
}

impl DocumentsTab {
    /// Reads the structure once.
    pub(super) fn describe_place(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if matches!(self.description.state, State::Reading(_) | State::Known(..)) {
            return;
        }
        self.description.request += 1;
        let request = self.description.request;
        let control = Control::default();
        self.description.state = State::Reading(control.clone());
        let (store, place) = (self.store.clone(), self.place.clone());
        let reading = cx.background_spawn(async move { store.structure(&place, &control) });
        cx.spawn_in(window, async move |this, cx| {
            let result = reading.await;
            // The tab can be closed.
            let _ = this.update_in(cx, |this, window, cx| {
                if this.description.request == request {
                    this.show_structure(result, window, cx);
                }
            });
        })
        .detach();
        cx.notify();
    }

    fn show_structure(
        &mut self,
        result: Result<Structure, Error>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.description.state = match result {
            Ok(structure) => {
                let kind = self.store.kind();
                let editor = structure.definition.clone().map(|text| {
                    cx.new(|cx| {
                        let editor = EditorState::new(window, cx)
                            .line_number(false)
                            .default_value(text);
                        match kind {
                            StoreKind::MongoDb => editor.language("javascript"),
                            StoreKind::Search => editor.language(highlight::SEARCH),
                            StoreKind::Redis | StoreKind::Neo4j => editor,
                        }
                    })
                });
                if let (StoreKind::Search, Some(editor)) = (kind, &editor) {
                    editor.update(cx, |editor, cx| {
                        editor.set_highlighter_factory(highlight::factory(), cx);
                    });
                }
                State::Known(Box::new(structure), editor)
            }
            Err(Error::Canceled) => State::Failed("You stopped the request.".into()),
            Err(error) => State::Failed(error.to_string().into()),
        };
        cx.notify();
    }

    pub(super) fn render_structure(&self, cx: &mut Context<Self>) -> AnyElement {
        let (structure, editor) = match &self.description.state {
            State::Unknown => return div().into_any_element(),
            State::Reading(control) => {
                let control = control.clone();
                let stop = Button::new("stop-structure")
                    .outline()
                    .small()
                    .label("Stop")
                    .on_click(move |_, _, _| control.cancel());
                return v_flex()
                    .size_full()
                    .child(reading("Reading the structure…", cx).flex_1())
                    .child(h_flex().flex_none().justify_center().pb_6().child(stop))
                    .into_any_element();
            }
            State::Failed(error) => {
                return Placeholder::new(IconName::CircleAlert, "Yorozu cannot read the structure")
                    .explanation(error.clone())
                    .action(
                        Button::new("retry-structure")
                            .outline()
                            .small()
                            .label("Read again")
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.describe_place(window, cx);
                            })),
                    )
                    .render(cx)
                    .into_any_element();
            }
            State::Known(structure, editor) => (structure, editor),
        };
        let listings = structure.listings.iter().enumerate();
        let definition = structure.definition.as_ref().zip(editor.as_ref());
        v_flex()
            .id("structure")
            .size_full()
            .overflow_y_scrollbar()
            .child(
                v_flex()
                    .p_4()
                    .gap_5()
                    .children(listings.map(|(index, listing)| render_listing(index, listing, cx)))
                    .children(definition.map(|(text, editor)| render_definition(text, editor, cx))),
            )
            .into_any_element()
    }
}

fn heading(text: &str) -> impl IntoElement + use<> {
    let text = SharedString::from(text.to_owned());
    div()
        .id(text.clone())
        .role(Role::Heading)
        .text_size(BODY)
        .font_semibold()
        .child(text)
}

fn render_listing(index: usize, listing: &Listing, cx: &App) -> AnyElement {
    let theme = cx.theme();
    let row = || {
        h_flex()
            .min_h(px(ROW_HEIGHT))
            .gap_3()
            .border_b_1()
            .border_color(theme.border)
            .text_size(BODY)
    };
    let cell = |position: usize, text: &str| {
        div()
            .id(position)
            .flex_1()
            .min_w_0()
            .truncate()
            .child(SharedString::from(text.to_owned()))
    };
    let hidden = listing.rows.len().saturating_sub(SHOWN_ROWS);
    let titles = listing.columns.iter().enumerate();
    let header = row()
        .text_color(theme.muted_foreground)
        .children(titles.map(|(position, title)| cell(position, title)));
    let rows = listing.rows.iter().take(SHOWN_ROWS).enumerate();
    let rows = rows.map(|(number, texts)| {
        let cells = texts.iter().enumerate().map(|(position, text)| {
            let tooltip = SharedString::from(text.clone());
            cell(position, text)
                .when(position == 0, |this| this.font_medium())
                .when(!text.is_empty(), |this| {
                    this.tooltip(move |window, cx| {
                        gpui_kit::component::tooltip::Tooltip::new(tooltip.clone())
                            .build(window, cx)
                    })
                })
        });
        row().id(("listing-row", number)).children(cells)
    });
    v_flex()
        .id(("listing", index))
        .gap_1p5()
        .child(heading(&listing.title))
        .children(
            listing
                .note
                .clone()
                .map(|note| caption(note, cx).line_height(relative(LINE_HEIGHT))),
        )
        .child(if listing.rows.is_empty() {
            caption("None", cx).into_any_element()
        } else {
            v_flex().child(header).children(rows).into_any_element()
        })
        .when(hidden > 0, |this| {
            this.child(caption(
                format!("and {}", format::count(hidden, "more row")),
                cx,
            ))
        })
        .into_any_element()
}

fn render_definition(text: &str, editor: &Entity<EditorState>, cx: &App) -> AnyElement {
    let theme = cx.theme();
    let copied = text.to_owned();
    let lines = text.lines().count() as f32;
    let height = lines * LINE_HEIGHT * f32::from(theme.mono_font_size) + DEFINITION_PADDING;
    v_flex()
        .gap_1p5()
        .child(
            h_flex().h_6().gap_1().child(heading("Definition")).child(
                icon_button("copy-definition", IconName::Copy, "Copy the definition")
                    .xsmall()
                    .on_click(move |_, window, cx| {
                        copy(copied.clone(), "the definition", window, cx);
                    }),
            ),
        )
        .child(
            div()
                .h(px(height.clamp(DEFINITION_HEIGHTS.0, DEFINITION_HEIGHTS.1)))
                .rounded(theme.radius)
                .bg(theme.muted)
                .child(
                    Editor::new(editor)
                        .readonly(true)
                        .h_full()
                        .appearance(false)
                        .aria_label("Definition"),
                ),
        )
        .into_any_element()
}
