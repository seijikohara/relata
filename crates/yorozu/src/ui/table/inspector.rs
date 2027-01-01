//! The selected value, the values of its row, and the rows that refer to it.

use std::time::Duration;

use gpui_kit::{
    AnyElement, App, AppContext as _, Context, InteractiveElement as _, IntoElement,
    ParentElement as _, Rems, Role, SharedString, StatefulInteractiveElement as _, Styled as _,
    Window,
    component::{
        ActiveTheme as _, Icon, Sizable as _, StyledExt as _,
        button::Button,
        button::ButtonVariants as _,
        description_list::{DescriptionItem, DescriptionList},
        h_flex,
        scroll::ScrollableElement as _,
        spinner::Spinner,
        v_flex,
    },
    div,
    prelude::FluentBuilder as _,
    px, rems,
};
use yorozu_core::{Control, Filter, Value};

use super::{Link, Station, TableTab, trail};
use crate::{
    assets::IconName,
    format,
    theme::{BODY, CAPTION, pending_color},
    ui::{
        elements::{Described as _, button_caption, caption, code, copy, icon_button, readable},
        grid::{RowMark, cell_text, tabular_figures},
    },
};

/// The time without another selection before the app counts the rows.
const COUNT_DELAY: Duration = Duration::from_millis(200);
/// The part of a value that the panel shows. The text system lays out the whole
/// text.
const VALUE_LIMIT: usize = 20_000;
/// The number of bytes in a line of hexadecimal digits.
const BYTES_PER_LINE: usize = 8;
const VALUE_HEIGHT: f32 = 220.;
/// The width of the names of the columns.
const LABEL_WIDTH: Rems = rems(6.);

/// Rows of another table that refer to the selected row.
#[derive(Clone, Debug)]
pub(super) struct Referrer {
    pub link: Link,
    pub count: Option<u64>,
}

/// Returns a value in several lines. The second value tells whether the text is
/// complete.
fn pretty(value: &Value) -> (String, bool) {
    let text = match value {
        Value::Json(text) => serde_json::from_str::<serde_json::Value>(text)
            .and_then(|json| serde_json::to_string_pretty(&json))
            .unwrap_or_else(|_| text.clone()),
        Value::Bytes(bytes) => bytes
            .chunks(BYTES_PER_LINE)
            .take(VALUE_LIMIT / (BYTES_PER_LINE * 3))
            .map(|line| {
                line.iter()
                    .map(|byte| format!("{byte:02x}"))
                    .collect::<Vec<_>>()
                    .join(" ")
            })
            .collect::<Vec<_>>()
            .join("\n"),
        other => other.to_string(),
    };
    match text.char_indices().nth(VALUE_LIMIT) {
        Some((end, _)) => (text[..end].to_owned(), false),
        None => (text, true),
    }
}

impl TableTab {
    /// Finds the rows that refer to the selected row, and counts them.
    pub(super) fn update_referrers(&mut self, cx: &mut Context<Self>) {
        let row = self.grid.read(cx).selected_cell(cx).map(|(row, _)| row);
        let links = match (
            &self.structure,
            row.and_then(|row| self.content.rows.get(row)),
        ) {
            (Some(structure), Some(row)) => trail::referrers(structure, row),
            _ => Vec::new(),
        };
        if links
            .iter()
            .eq(self.referrers.iter().map(|referrer| &referrer.link))
        {
            return;
        }
        self.referrers = links
            .into_iter()
            .map(|link| Referrer { link, count: None })
            .collect();
        self.count_referrers(cx);
    }

    /// Goes from the selected row to the rows of `table` that refer to it.
    pub fn follow_referrer(&mut self, table: &str, window: &mut Window, cx: &mut Context<Self>) {
        let link = self
            .referrers
            .iter()
            .map(|referrer| &referrer.link)
            .find(|link| link.target.name == table)
            .cloned();
        let row = self.grid.read(cx).selected_cell(cx).map(|(row, _)| row);
        if let (Some(link), Some(row)) = (link, row) {
            self.follow(row, &link, window, cx);
        }
    }

    fn count_referrers(&mut self, cx: &mut Context<Self>) {
        self.referrer_control.cancel();
        let control = Control::default();
        self.referrer_control = control.clone();
        let links: Vec<Link> = self
            .referrers
            .iter()
            .map(|referrer| referrer.link.clone())
            .collect();
        let connection = self.connection.clone();
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(COUNT_DELAY).await;
            for (index, link) in links.into_iter().enumerate() {
                if control.is_canceled() {
                    return;
                }
                let filter: Filter = Station::at(&link).filter;
                let counting = cx.background_spawn({
                    let (connection, control) = (connection.clone(), control.clone());
                    async move {
                        let session = connection.main();
                        let structure = session.table(&link.target, &control)?;
                        session.count_rows(&structure, &filter, &control)
                    }
                });
                let result = counting.await;
                let is_current = this.update(cx, |this, cx| {
                    if control.is_canceled() {
                        return;
                    }
                    match (result, this.referrers.get_mut(index)) {
                        (Ok(count), Some(referrer)) => referrer.count = Some(count),
                        (Err(error), _) => log::warn!("The rows cannot be counted: {error}"),
                        _ => {}
                    }
                    cx.notify();
                });
                if is_current.is_err() {
                    return;
                }
            }
        })
        .detach();
    }

    /// Shows the values of the selected row.
    pub(super) fn render_inspector(&self, cx: &mut Context<Self>) -> AnyElement {
        let grid = self.grid.read(cx);
        let selected = grid
            .selected_cell(cx)
            .and_then(|(row, column)| Some((row, column, grid.rows(cx).get(row)?.clone())));
        let columns = grid.columns(cx).to_vec();
        let panel = v_flex()
            .size_full()
            .border_l_1()
            .border_color(cx.theme().border)
            .bg(cx.theme().sidebar);
        let Some((row, column, content)) = selected else {
            return panel
                .child(caption("Select a cell to see the complete value and its row.", cx).p_4())
                .into_any_element();
        };
        let (Some(value), Some(description)) = (content.values.get(column), columns.get(column))
        else {
            return panel.into_any_element();
        };
        let values = columns.iter().zip(&content.values).enumerate();
        let values = values.map(|(index, (column, value))| {
            let is_changed = content.mark == RowMark::Added || content.changed.contains(&index);
            pair(index, &column.name, value, is_changed, cx)
        });
        let values = DescriptionList::horizontal()
            .columns(1)
            .bordered(false)
            .small()
            .label_width(LABEL_WIDTH)
            .children(values.collect::<Vec<_>>());
        let value = self
            .render_lines(&description.name, cx)
            .unwrap_or_else(|| self.render_value(&description.name, value, cx));
        panel
            .child(
                v_flex()
                    .id("inspector")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scrollbar()
                    .child(value)
                    .child(section("Row", cx))
                    .child(div().px_4().pb_3().child(values))
                    .child(self.render_referrers(row, cx)),
            )
            .into_any_element()
    }

    fn render_value(&self, name: &SharedString, value: &Value, cx: &App) -> AnyElement {
        let (text, is_complete) = pretty(value);
        let copied = value.to_string();
        let theme = cx.theme();
        v_flex()
            .px_4()
            .pt_3()
            .pb_1()
            .gap_1p5()
            .child(
                h_flex()
                    .h_6()
                    .gap_2()
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_size(BODY)
                            .font_semibold()
                            .child(readable(name.clone())),
                    )
                    .child(
                        icon_button("copy-value", IconName::Copy, "Copy the value")
                            .xsmall()
                            .on_click(move |_, window, cx| {
                                copy(copied.clone(), "the value", window, cx);
                            }),
                    ),
            )
            .child(
                div()
                    .id("value")
                    .max_h(px(VALUE_HEIGHT))
                    .overflow_y_scroll()
                    .px_2p5()
                    .py_2()
                    .rounded(theme.radius)
                    .border_1()
                    .border_color(theme.border)
                    .bg(theme.background)
                    .child(if value.is_null() {
                        div()
                            .italic()
                            .text_size(BODY)
                            .text_color(theme.muted_foreground)
                            .child(readable("NULL"))
                    } else if text.is_empty() {
                        caption("Empty text", cx)
                    } else {
                        code(text, cx).text_size(CAPTION)
                    }),
            )
            .when(!is_complete, |this| {
                this.child(caption(
                    "The value is longer. Copy it to see all of it.",
                    cx,
                ))
            })
            .into_any_element()
    }

    fn render_referrers(&self, row: usize, cx: &mut Context<Self>) -> AnyElement {
        if self.referrers.is_empty() {
            return div().into_any_element();
        }
        let rows: Vec<AnyElement> = self
            .referrers
            .iter()
            .enumerate()
            .map(|(index, referrer)| {
                let link = referrer.link.clone();
                let column = link
                    .values
                    .iter()
                    .map(|(column, _)| column.as_str())
                    .collect::<Vec<_>>()
                    .join(", ");
                let is_empty = referrer.count == Some(0);
                let description = match referrer.count {
                    Some(count) => format!("{column}, {}", format::count(count as usize, "row")),
                    None => column.clone(),
                };
                Button::new(("referrer", index))
                    .ghost()
                    .small()
                    .w_full()
                    .accessibility_label(format!("Show the rows of {}", link.target.name))
                    .accessibility_description(description)
                    .child(
                        h_flex()
                            .w_full()
                            .gap_2()
                            .text_size(BODY)
                            .when(is_empty, |this| {
                                this.text_color(cx.theme().muted_foreground)
                            })
                            .child(
                                div()
                                    .min_w_0()
                                    .truncate()
                                    .child(SharedString::from(link.target.name.clone())),
                            )
                            .child(button_caption(column, cx).flex_1().min_w_0().truncate())
                            .child(match referrer.count {
                                Some(count) => div()
                                    .flex_none()
                                    .font_features(tabular_figures())
                                    .child(format::digits(count as usize))
                                    .into_any_element(),
                                None => Spinner::new().xsmall().into_any_element(),
                            })
                            .child(Icon::new(IconName::ArrowRight).xsmall()),
                    )
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.follow(row, &link, window, cx);
                    }))
                    .into_any_element()
            })
            .collect();
        v_flex()
            .child(section("Referenced by", cx))
            .child(v_flex().px_2().pb_3().children(rows))
            .into_any_element()
    }
}

/// Returns the name of a column and its value in one line.
fn pair(
    index: usize,
    name: &SharedString,
    value: &Value,
    is_changed: bool,
    cx: &App,
) -> DescriptionItem {
    let name = div()
        .id(("name", index))
        .truncate()
        .text_size(BODY)
        .child(readable(name.clone()));
    let value = div()
        .id(("value", index))
        .truncate()
        .text_size(BODY)
        .font_features(tabular_figures())
        .when(is_changed, |this| this.text_color(pending_color(cx)))
        .when(value.is_null(), |this| {
            this.italic().text_color(cx.theme().muted_foreground)
        })
        .child(readable(cell_text(value)));
    DescriptionItem::new(name.into_any_element()).value(value.into_any_element())
}

/// Shows the title of a part of the panel.
fn section(title: &'static str, cx: &App) -> impl IntoElement {
    div()
        .id(title)
        .role(Role::Heading)
        .aria_label(title)
        .px_4()
        .pt_3()
        .pb_1()
        .text_size(CAPTION)
        .font_semibold()
        .text_color(cx.theme().muted_foreground)
        .child(title)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_document_has_one_value_per_line() {
        let text = |value: Value| pretty(&value).0;
        assert_eq!(
            text(Value::Json(r#"{"a":1}"#.to_owned())),
            "{\n  \"a\": 1\n}"
        );
        assert_eq!(text(Value::Json("{".to_owned())), "{");
        assert_eq!(
            text(Value::Bytes((0..10).collect())),
            "00 01 02 03 04 05 06 07\n08 09"
        );
    }

    #[test]
    fn a_long_value_is_not_complete() {
        let (text, is_complete) = pretty(&Value::Text("é".repeat(VALUE_LIMIT + 1)));
        assert_eq!(text.chars().count(), VALUE_LIMIT);
        assert!(!is_complete);
        assert!(pretty(&Value::Text("é".repeat(VALUE_LIMIT))).1);
    }
}
