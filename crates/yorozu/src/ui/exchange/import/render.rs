//! The layout of the sheet for the import.

use gpui_kit::{
    AnyElement, App, Context, InteractiveElement as _, IntoElement, ParentElement as _, Render,
    StatefulInteractiveElement as _, Styled as _, Window,
    component::{
        ActiveTheme as _, Disableable as _, Icon, Sizable as _, StyledExt as _, WindowExt as _,
        alert::AlertVariant,
        button::{Button, ButtonVariants as _},
        h_flex,
        menu::{DropdownMenu as _, PopupMenuItem},
        spinner::Spinner,
        switch::Switch,
        v_flex,
    },
    div,
    prelude::FluentBuilder as _,
    px,
};
use yorozu_core::{Delimiter, ImportCheck, TextEncoding};

use super::{Check, Sheet, Work};
use crate::{
    assets::IconName,
    format,
    model::Entry,
    theme::{BODY, CAPTION},
    ui::{
        dialogs::{hint, protection, take_focus},
        elements::{boxed_alert, caption},
    },
};

const COLUMNS_HEIGHT: f32 = 280.;
const PROBLEMS_HEIGHT: f32 = 120.;
const FILE_COLUMN_WIDTH: f32 = 200.;
const TABLE_COLUMN_WIDTH: f32 = 240.;
const MENU_HEIGHT: f32 = 320.;

fn delimiter_name(delimiter: Delimiter) -> &'static str {
    match delimiter {
        Delimiter::Comma => "Comma",
        Delimiter::Tab => "Tab",
        Delimiter::Semicolon => "Semicolon",
        Delimiter::Pipe => "Vertical bar",
    }
}

impl Sheet {
    /// Shows how the app reads the file.
    fn render_options(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let options = self.plan.options;
        let sheet = cx.weak_entity();
        let delimiter = Button::new("delimiter")
            .outline()
            .small()
            .label(delimiter_name(options.delimiter))
            .dropdown_caret(true)
            .dropdown_menu({
                let sheet = sheet.clone();
                move |menu, _, _| {
                    Delimiter::ALL.into_iter().fold(menu, |menu, delimiter| {
                        let sheet = sheet.clone();
                        menu.item(
                            PopupMenuItem::new(delimiter_name(delimiter))
                                .checked(delimiter == options.delimiter)
                                .on_click(move |_, window, cx| {
                                    let _ = sheet.update(cx, |sheet, cx| {
                                        sheet.set_options(
                                            |options| options.delimiter = delimiter,
                                            window,
                                            cx,
                                        );
                                    });
                                }),
                        )
                    })
                }
            });
        let encoding = Button::new("encoding")
            .outline()
            .small()
            .label(options.encoding.name())
            .dropdown_caret(true)
            .dropdown_menu(move |menu, _, _| {
                TextEncoding::ALL.into_iter().fold(menu, |menu, encoding| {
                    let sheet = sheet.clone();
                    menu.item(
                        PopupMenuItem::new(encoding.name())
                            .checked(encoding == options.encoding)
                            .on_click(move |_, window, cx| {
                                let _ = sheet.update(cx, |sheet, cx| {
                                    sheet.set_options(
                                        |options| options.encoding = encoding,
                                        window,
                                        cx,
                                    );
                                });
                            }),
                    )
                })
            });
        h_flex()
            .gap_2()
            .text_size(BODY)
            .child("Delimiter")
            .child(delimiter)
            .child(div().pl_3().child("Encoding"))
            .child(encoding)
            .child(div().flex_1())
            .child(
                Switch::new("has-header")
                    .small()
                    .label("The first line has names")
                    .checked(options.has_header)
                    .on_click(cx.listener(|this, checked: &bool, window, cx| {
                        let has_header = *checked;
                        this.set_options(|options| options.has_header = has_header, window, cx);
                    })),
            )
    }

    /// Shows where each column of the file goes.
    fn render_columns(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let border = cx.theme().border;
        let rows: Vec<_> = (0..self.plan.import.columns().len())
            .map(|column| {
                let target = self.render_target(column, cx);
                h_flex()
                    .gap_3()
                    .px_3()
                    .py_1()
                    .border_t_1()
                    .border_color(border)
                    .text_size(BODY)
                    .child(
                        div()
                            .flex_none()
                            .w(px(FILE_COLUMN_WIDTH))
                            .truncate()
                            .font_medium()
                            .child(self.plan.import.columns()[column].clone()),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .child(caption(self.plan.examples[column].clone(), cx).truncate()),
                    )
                    .child(div().flex_none().w(px(TABLE_COLUMN_WIDTH)).child(target))
            })
            .collect();
        let theme = cx.theme();
        let title = |text: &'static str| caption(text, cx).font_medium();
        v_flex()
            .rounded(theme.radius)
            .border_1()
            .border_color(border)
            .overflow_hidden()
            .child(
                h_flex()
                    .flex_none()
                    .gap_3()
                    .px_3()
                    .py_1p5()
                    .bg(theme.sidebar)
                    .child(title("In the file").w(px(FILE_COLUMN_WIDTH)))
                    .child(title("First values").flex_1())
                    .child(title("In the table").w(px(TABLE_COLUMN_WIDTH))),
            )
            .child(
                div()
                    .id("import-columns")
                    .max_h(px(COLUMNS_HEIGHT))
                    .overflow_y_scroll()
                    .children(rows),
            )
    }

    fn render_target(&self, column: usize, cx: &mut Context<Self>) -> AnyElement {
        let names: Vec<(usize, String)> = self
            .target
            .table
            .columns
            .iter()
            .enumerate()
            // The database calculates the other columns.
            .filter(|(_, definition)| definition.generated.is_none())
            .map(|(index, definition)| {
                (
                    index,
                    format!(
                        "{}  {}",
                        definition.name,
                        definition.type_name.to_lowercase()
                    ),
                )
            })
            .collect();
        let selected = self.plan.import.targets()[column];
        let label = selected.map_or_else(
            || "Not imported".to_owned(),
            |index| self.target.table.columns[index].name.clone(),
        );
        let sheet = cx.weak_entity();
        Button::new(("import-column", column))
            .outline()
            .small()
            .label(label)
            .when(selected.is_none(), |this| {
                this.text_color(cx.theme().muted_foreground)
            })
            .dropdown_caret(true)
            .dropdown_menu(move |menu, _, _| {
                let choices = std::iter::once((None, "Not imported".to_owned())).chain(
                    names
                        .iter()
                        .map(|(index, name)| (Some(*index), name.clone())),
                );
                let menu = menu.scrollable(true).max_h(px(MENU_HEIGHT));
                choices.fold(menu, |menu, (target, name)| {
                    let sheet = sheet.clone();
                    menu.item(
                        PopupMenuItem::new(name)
                            .checked(target == selected)
                            .on_click(move |_, window, cx| {
                                let _ = sheet.update(cx, |sheet, cx| {
                                    sheet.assign(column, target, window, cx);
                                });
                            }),
                    )
                })
            })
            .into_any_element()
    }

    /// Shows whether the values fit the table.
    fn render_check(&self, cx: &App) -> AnyElement {
        let theme = cx.theme();
        let line = |icon: IconName, color, text: String| {
            h_flex()
                .gap_2()
                .text_size(BODY)
                .child(Icon::new(icon).small().text_color(color))
                .child(div().min_w_0().child(text))
        };
        match &self.check {
            Check::Running(_) => h_flex()
                .gap_2()
                .text_size(BODY)
                .child(Spinner::new().small())
                .child("Checking the values…")
                .into_any_element(),
            Check::Failed(problem) => {
                line(IconName::CircleAlert, theme.red, problem.to_string()).into_any_element()
            }
            Check::Done(check) if check.rows == 0 => line(
                IconName::CircleAlert,
                theme.red,
                "The file has no rows below the names.".to_owned(),
            )
            .into_any_element(),
            Check::Done(check) if check.problem_count == 0 => {
                let rows = format::count(check.rows as usize, "row");
                let text = if Self::is_small(check.rows) {
                    format!("The types of all values fit. {rows} go to the changes for a review.")
                } else {
                    format!(
                        "The types of all values fit. Yorozu writes {rows} in one transaction, \
                         and cannot undo the import."
                    )
                };
                line(IconName::CircleCheck, theme.green, text).into_any_element()
            }
            Check::Done(check) => {
                let title = format!(
                    "{} in {}. Correct the file, or change the columns.",
                    format::count(check.problem_count as usize, "problem"),
                    format::count(check.rows as usize, "row"),
                );
                v_flex()
                    .gap_1()
                    .child(line(IconName::CircleAlert, theme.red, title))
                    .child(render_problems(check, cx))
                    .into_any_element()
            }
        }
    }

    fn render_buttons(&self, is_protected: bool, cx: &mut Context<Self>) -> AnyElement {
        let buttons = h_flex().justify_end().gap_2();
        if let Work::Running { control, count } = &self.work {
            let control = control.clone();
            let progress = format!("{} written", format::count(*count as usize, "row"));
            return buttons
                .child(Spinner::new().small())
                .child(div().flex_1().text_size(BODY).child(progress))
                .child(
                    Button::new("stop-import")
                        .outline()
                        .label("Stop")
                        .on_click(move |_, _, _| control.cancel()),
                )
                .into_any_element();
        }
        let ready = self.ready_rows();
        let is_direct = ready.is_some_and(|rows| !Self::is_small(rows));
        let perform = if is_direct && is_protected {
            Button::new("allow-import")
                .primary()
                .icon(IconName::LockOpen)
                .label("Allow changes…")
                .on_click(cx.listener(|this, _, window, cx| {
                    let target = &this.target;
                    protection::allow_changes(&target.connections, &target.id, window, cx);
                }))
        } else {
            let label = match ready {
                Some(rows) if is_direct => {
                    format!("Import {}", format::count(rows as usize, "row"))
                }
                Some(rows) => format!("Add {} to the changes", format::count(rows as usize, "row")),
                None => "Add to the changes".to_owned(),
            };
            Button::new("perform-import")
                .primary()
                .label(label)
                .disabled(ready.is_none())
                .on_click(cx.listener(|this, _, window, cx| this.start(window, cx)))
        };
        let cancel = Button::new("cancel-import")
            .outline()
            .label("Cancel")
            .on_click(|_, window, cx| window.close_dialog(cx));
        buttons
            .child(take_focus(cancel, &self.focus[0]))
            .child(take_focus(perform, &self.focus[1]))
            .into_any_element()
    }
}

fn render_problems(check: &ImportCheck, cx: &App) -> impl IntoElement + use<> {
    let hidden = check.problem_count as usize - check.problems.len();
    div()
        .id("import-problems")
        .max_h(px(PROBLEMS_HEIGHT))
        .overflow_y_scroll()
        .pl_6()
        .children(
            check
                .problems
                .iter()
                .map(|problem| div().py_0p5().text_size(CAPTION).child(problem.to_string())),
        )
        .when(hidden > 0, |this| {
            this.child(hint(
                format!("and {}", format::count(hidden, "more problem")),
                cx,
            ))
        })
}

impl Render for Sheet {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let connections = self.target.connections.read(cx);
        let is_protected = connections
            .entry(&self.target.id)
            .is_some_and(Entry::is_protected);
        let needs_permission =
            is_protected && self.ready_rows().is_some_and(|rows| !Self::is_small(rows));
        let failure = match &self.work {
            Work::Failed(problem) => Some(problem.clone()),
            _ => None,
        };
        v_flex()
            .gap_4()
            .child(caption(format::path(&self.path), cx).truncate())
            .child(self.render_options(cx))
            .child(self.render_columns(cx))
            .child(self.render_check(cx))
            .when(needs_permission, |this| {
                let text = "This connection is protected. Allow changes before the import.";
                let icon = IconName::Lock;
                this.child(boxed_alert("protected", icon, AlertVariant::Warning, text))
            })
            .children(failure.map(|problem| {
                let icon = IconName::CircleAlert;
                boxed_alert("failure", icon, AlertVariant::Error, problem)
            }))
            .child(self.render_buttons(is_protected, cx))
    }
}
