//! The columns, the indexes, and the references of a table.

use gpui_kit::{
    AnyElement, App, AppContext as _, Context, InteractiveElement as _, IntoElement,
    ParentElement as _, SharedString, Styled as _,
    component::{
        ActiveTheme as _, Icon, Sizable as _, StyledExt as _, h_flex,
        scroll::ScrollableElement as _, v_flex,
    },
    div,
    prelude::FluentBuilder as _,
    px,
};
use relata_core::{ColumnDefinition, Control, ForeignKey, Object, TableStructure};

use super::{TableTab, is_reference};
use crate::{
    assets::IconName,
    theme::{BODY, CAPTION},
    ui::elements::{code, copy, icon_button, reading},
};

/// The width of the columns with a fixed content.
const TYPE_WIDTH: f32 = 160.;
const FLAG_WIDTH: f32 = 90.;
const NAME_WIDTH: f32 = 220.;

impl TableTab {
    /// Reads the CREATE statement once.
    pub(super) fn read_definition(&mut self, cx: &mut Context<Self>) {
        let Some(structure) = self.structure.clone().filter(|_| self.definition.is_none()) else {
            return;
        };
        let connection = self.connection.clone();
        let table = structure.name.clone();
        let reading = cx.background_spawn(async move {
            let object = Object::Relation(&structure.name, structure.kind);
            connection
                .main()
                .create_statement(&object, &Control::default())
        });
        cx.spawn(async move |this, cx| {
            let result = reading.await;
            let _ = this.update(cx, |this, cx| {
                if *this.table() == table {
                    this.definition = Some(
                        result
                            .map(SharedString::from)
                            .map_err(|error| error.to_string().into()),
                    );
                    cx.notify();
                }
            });
        })
        .detach();
    }

    pub(super) fn render_structure(&self, cx: &mut Context<Self>) -> AnyElement {
        let Some(structure) = self.structure.clone() else {
            return reading("Reading the structure…", cx).into_any_element();
        };
        v_flex()
            .id("structure")
            .size_full()
            .overflow_y_scrollbar()
            .child(
                v_flex()
                    .p_4()
                    .gap_5()
                    .children(structure.comment.clone().map(|comment| {
                        div()
                            .text_size(BODY)
                            .text_color(cx.theme().muted_foreground)
                            .child(comment)
                    }))
                    .child(columns(&structure, cx))
                    .when(!structure.indexes.is_empty(), |this| {
                        this.child(indexes(&structure, cx))
                    })
                    .when(!structure.foreign_keys.is_empty(), |this| {
                        this.child(group(
                            "References",
                            structure
                                .foreign_keys
                                .iter()
                                .map(|key| reference_row(key, cx))
                                .collect(),
                            cx,
                        ))
                    })
                    .when(!structure.referenced_by.is_empty(), |this| {
                        this.child(group(
                            "Referenced by",
                            structure
                                .referenced_by
                                .iter()
                                .map(|key| reference_row(key, cx))
                                .collect(),
                            cx,
                        ))
                    })
                    .when(!structure.triggers.is_empty(), |this| {
                        this.child(group(
                            "Triggers",
                            structure
                                .triggers
                                .iter()
                                .map(|trigger| {
                                    row(cx)
                                        .child(cell(trigger.name.clone(), Some(NAME_WIDTH)))
                                        .child(cell(trigger.event.clone(), None))
                                        .into_any_element()
                                })
                                .collect(),
                            cx,
                        ))
                    })
                    .children(self.render_definition(cx)),
            )
            .into_any_element()
    }

    fn render_definition(&self, cx: &App) -> Option<AnyElement> {
        let theme = cx.theme();
        let (text, is_error) = match self.definition.as_ref()? {
            Ok(text) => (text.clone(), false),
            Err(error) => (error.clone(), true),
        };
        let copied = text.to_string();
        Some(
            v_flex()
                .gap_1p5()
                .child(
                    h_flex()
                        .h_6()
                        .gap_1()
                        .child(title("Definition"))
                        .when(!is_error, |this| {
                            this.child(
                                icon_button("copy-definition", IconName::Copy, "Copy the SQL")
                                    .xsmall()
                                    .on_click(move |_, window, cx| {
                                        copy(copied.clone(), "the SQL", window, cx);
                                    }),
                            )
                        }),
                )
                .child(
                    div()
                        .px_3()
                        .py_2p5()
                        .rounded(theme.radius)
                        .bg(theme.muted)
                        .child(code(text, cx).text_size(CAPTION)),
                )
                .into_any_element(),
        )
    }
}

fn title(text: &'static str) -> impl IntoElement {
    div().text_size(BODY).font_semibold().child(text)
}

/// Shows rows below a title.
fn group(name: &'static str, rows: Vec<AnyElement>, cx: &App) -> AnyElement {
    v_flex()
        .gap_1p5()
        .child(title(name))
        .child(
            v_flex()
                .border_t_1()
                .border_color(cx.theme().border)
                .children(rows),
        )
        .into_any_element()
}

fn row(cx: &App) -> gpui_kit::Div {
    h_flex()
        .min_h(px(28.))
        .gap_3()
        .border_b_1()
        .border_color(cx.theme().border)
        .text_size(BODY)
}

/// Shows a text. A cell without a width uses the rest of the row.
fn cell(text: impl Into<SharedString>, width: Option<f32>) -> gpui_kit::Div {
    let cell = div().min_w_0().truncate().child(text.into());
    match width {
        Some(width) => cell.flex_none().w(px(width)),
        None => cell.flex_1(),
    }
}

fn columns(structure: &TableStructure, cx: &App) -> AnyElement {
    let muted = cx.theme().muted_foreground;
    let icon = |column: &ColumnDefinition| {
        if structure.primary_key.contains(&column.name) {
            Some(IconName::KeyRound)
        } else if is_reference(structure, &column.name) {
            Some(IconName::Link)
        } else {
            None
        }
    };
    let rows = structure
        .columns
        .iter()
        .map(|column| {
            let mut notes: Vec<String> = Vec::new();
            if column.is_auto_increment {
                notes.push("automatic number".to_owned());
            }
            if let Some(default) = &column.default {
                notes.push(format!("default {default}"));
            }
            if let Some(expression) = &column.generated {
                notes.push(format!("generated {expression}").trim_end().to_owned());
            }
            if let Some(comment) = &column.comment {
                notes.push(comment.clone());
            }
            row(cx)
                .child(
                    h_flex()
                        .flex_none()
                        .w(px(NAME_WIDTH))
                        .gap_1p5()
                        .child(div().flex_none().size(px(14.)).children(
                            icon(column).map(|icon| Icon::new(icon).xsmall().text_color(muted)),
                        ))
                        .child(cell(column.name.clone(), None).font_medium()),
                )
                .child(cell(column.type_name.to_lowercase(), Some(TYPE_WIDTH)).text_color(muted))
                .child(
                    cell(
                        if column.is_nullable && !column.is_auto_increment {
                            "allows NULL"
                        } else {
                            "required"
                        },
                        Some(FLAG_WIDTH),
                    )
                    .text_color(muted),
                )
                .child(cell(notes.join(", "), None).text_color(muted))
                .into_any_element()
        })
        .collect();
    group("Columns", rows, cx)
}

fn indexes(structure: &TableStructure, cx: &App) -> AnyElement {
    let muted = cx.theme().muted_foreground;
    let rows = structure
        .indexes
        .iter()
        .map(|index| {
            let kind = match (index.is_primary, index.is_unique) {
                (true, _) => "primary key",
                (false, true) => "unique",
                (false, false) => "",
            };
            let condition = index
                .condition
                .as_ref()
                .map(|condition| format!(" where {condition}"))
                .unwrap_or_default();
            row(cx)
                .child(cell(index.name.clone(), Some(NAME_WIDTH)).font_medium())
                .child(cell(kind, Some(FLAG_WIDTH)).text_color(muted))
                .child(cell(
                    format!("{}{condition}", index.columns.join(", ")),
                    None,
                ))
                .child(cell(index.method.clone(), Some(FLAG_WIDTH)).text_color(muted))
                .into_any_element()
        })
        .collect();
    group("Indexes", rows, cx)
}

fn reference_row(key: &ForeignKey, cx: &App) -> AnyElement {
    let muted = cx.theme().muted_foreground;
    let side = |table: &str, columns: &[String]| format!("{table} ({})", columns.join(", "));
    let actions = [("on delete", &key.on_delete), ("on update", &key.on_update)]
        .into_iter()
        .filter(|(_, action)| !action.is_empty() && !action.eq_ignore_ascii_case("no action"))
        .map(|(event, action)| format!("{event} {}", action.to_lowercase()))
        .collect::<Vec<_>>()
        .join(", ");
    row(cx)
        .child(cell(side(&key.table.name, &key.columns), Some(NAME_WIDTH)))
        .child(Icon::new(IconName::ArrowRight).xsmall().text_color(muted))
        .child(cell(side(&key.target.name, &key.target_columns), None))
        .child(cell(actions, None).text_color(muted))
        .into_any_element()
}
