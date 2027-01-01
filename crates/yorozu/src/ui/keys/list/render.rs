//! The layout of the list of the keys.

use std::ops::Range;

use gpui_kit::{
    AnyElement, App, ClickEvent, Context, Hsla, InteractiveElement as _, IntoElement, MouseButton,
    ParentElement as _, Rems, Role, SharedString, StatefulInteractiveElement as _, Styled as _,
    Window,
    component::{
        ActiveTheme as _, Sizable as _, StyledExt as _, h_flex,
        input::Copy,
        list::ListItem,
        menu::{ContextMenuExt as _, PopupMenu, PopupMenuItem},
        scroll::Scrollbar,
        tag::Tag,
    },
    div,
    prelude::FluentBuilder as _,
    px, rems, uniform_list,
};
use yorozu_core::{KeyChange, KeyEntry, KeyKind, KeyName};

use super::ListRow;
use crate::ui::keys::bytes;
use crate::{
    actions::{Collapse, Confirm, Expand, SelectNext, SelectPrevious, TREE_CONTEXT},
    assets::IconName,
    format,
    theme::{BODY, CAPTION, connection_color, pending_color},
    ui::{
        changes::period,
        elements::{button_caption, button_tag, open_state, quiet_icon},
        keys::{
            KeysTab,
            scan::now,
            select::{Extent, RowId},
            size,
            tree::Row,
        },
    },
};

const ROW_HEIGHT: f32 = 28.;
/// The space for each level of the tree.
const INDENT: f32 = 14.;
pub const EXPIRY_WIDTH: f32 = 84.;
pub const SIZE_WIDTH: f32 = 72.;
/// The width of the mark for a type with a short word. The marks grow with the text.
const MARK_WIDTH: Rems = rems(3.);
/// The largest width of the mark with the name of an unknown type.
const MAX_MARK_WIDTH: Rems = rems(6.);

/// Returns a short word for a type. An unknown type has the name from the server.
fn kind_word(kind: &KeyKind) -> &str {
    match kind {
        KeyKind::Text => "TEXT",
        KeyKind::List => "LIST",
        KeyKind::Set => "SET",
        KeyKind::SortedSet => "ZSET",
        KeyKind::Hash => "HASH",
        KeyKind::Stream => "STRM",
        KeyKind::Json => "JSON",
        KeyKind::Unknown(_) | KeyKind::Hidden => kind.name(),
    }
}

/// Returns the color for a type. The two types of sets share a color, and their words
/// differ.
fn kind_color(kind: KeyKind, cx: &App) -> Hsla {
    let number = match kind {
        KeyKind::Hash => 0,
        KeyKind::Stream => 1,
        KeyKind::List => 2,
        KeyKind::Set | KeyKind::SortedSet => 3,
        KeyKind::Json => 4,
        KeyKind::Text => 5,
        KeyKind::Unknown(_) | KeyKind::Hidden => return cx.theme().muted_foreground,
    };
    connection_color(number, cx)
}

/// Shows a type with a word and a color. VoiceOver does not read the short word. The caller adds
/// the name of the type to an element.
pub fn kind_mark(kind: KeyKind, cx: &App) -> Tag {
    let color = kind_color(kind, cx);
    let word: SharedString = kind_word(&kind).to_owned().into();
    button_tag(word, color)
        .justify_center()
        .min_w(MARK_WIDTH)
        .max_w(MAX_MARK_WIDTH)
}

/// Returns the size of a key: bytes for a text, and elements for the other types.
fn length(entry: &KeyEntry) -> Option<String> {
    let length = entry.length?;
    Some(match entry.kind {
        KeyKind::Text => size(length),
        _ => format::digits(length as usize),
    })
}

/// Returns the word for the changes of a key.
fn change_word(changes: impl Iterator<Item = bool>) -> Option<&'static str> {
    let mut word = None;
    for is_deletion in changes {
        word = Some(if is_deletion { "Deleted" } else { "Changed" });
    }
    word
}

/// A command that changes one key.
type ChangeKey = fn(&mut KeysTab, KeyName, &mut Window, &mut Context<KeysTab>);

impl KeysTab {
    fn build_menu(&self, menu: PopupMenu, tab: &gpui_kit::Entity<Self>) -> PopupMenu {
        let names = self.selected_keys();
        let count = names.len();
        if count == 0 {
            return menu;
        }
        let item = |label: String, run: fn(&mut Self, &mut Window, &mut Context<Self>)| {
            let tab = tab.clone();
            PopupMenuItem::new(label).on_click(move |_, window, cx| {
                tab.update(cx, |tab, cx| {
                    // A dialog returns the focus to the list, and not to the closed menu.
                    tab.list_focus.focus(window, cx);
                    run(tab, window, cx);
                });
            })
        };
        let is_group = |id: &RowId| matches!(id, RowId::Group(_));
        let is_one = count == 1 && !self.selection.iter().any(is_group);
        let copying = if count == 1 {
            "Copy name"
        } else {
            "Copy names"
        };
        let menu = menu.item(item(copying.to_owned(), |tab, window, cx| {
            tab.copy_names(window, cx);
        }));
        let menu = match names.as_slice() {
            // The commands concern the selected key, and another key can be open.
            [name] if is_one && self.can_change_key(name) => {
                let command = |label: &'static str, run: ChangeKey| {
                    let (tab, name) = (tab.clone(), name.clone());
                    PopupMenuItem::new(label).on_click(move |_, window, cx| {
                        tab.update(cx, |tab, cx| {
                            tab.list_focus.focus(window, cx);
                            run(tab, name.clone(), window, cx);
                        });
                    })
                };
                menu.item(command("Rename…", Self::ask_for_name_of))
                    .item(command("Change the expiry…", Self::ask_for_expiry_of))
            }
            _ => menu,
        };
        let keys = format::count(count, "key");
        // The server does not have the new keys. The command explains it if no other key is
        // selected.
        let exported = match self.exported_keys().len() {
            0 => keys.clone(),
            exported => format::count(exported, "key"),
        };
        menu.separator()
            .item(item(format!("Export {exported}…"), Self::export))
            .separator()
            .item(item(
                format!("Delete or keep {keys}"),
                Self::delete_selected,
            ))
    }

    /// Shows the rows on the screen.
    ///
    /// The component `Tree` keeps the selection of the rows in a closed group, and a deletion
    /// would concern keys that the user does not see. It also selects a row before the tab can
    /// refuse to leave a changed value.
    pub(in crate::ui::keys) fn render_list(
        &self,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let has_focus = self.list_focus.is_focused(window);
        let ring = if has_focus && self.selection.cursor().is_none() {
            cx.theme().ring
        } else {
            cx.theme().transparent
        };
        let tab = cx.entity();
        div()
            .id("keys")
            .relative()
            .size_full()
            .min_h_0()
            .border_1()
            .border_color(ring)
            .track_focus(&self.list_focus)
            .key_context(TREE_CONTEXT)
            .role(Role::Tree)
            .aria_label("Keys")
            .on_action(cx.listener(|this, _: &SelectNext, window, cx| {
                this.step(true, Extent::One, window, cx);
            }))
            .on_action(cx.listener(|this, _: &SelectPrevious, window, cx| {
                this.step(false, Extent::One, window, cx);
            }))
            .on_action(cx.listener(|this, _: &Expand, _, cx| {
                if let Some(position) = this.cursor_position() {
                    this.toggle(position, Some(true), cx);
                }
            }))
            .on_action(cx.listener(|this, _: &Collapse, window, cx| this.collapse(window, cx)))
            .on_action(cx.listener(|this, _: &Confirm, window, cx| this.confirm(window, cx)))
            .on_action(cx.listener(|this, _: &Copy, window, cx| this.copy_names(window, cx)))
            .on_key_down(cx.listener(Self::press))
            .child(
                uniform_list(
                    "key-rows",
                    self.rows.len(),
                    cx.processor(move |this, range: Range<usize>, _, cx| {
                        let cursor = this.cursor_position();
                        range
                            .map(|position| {
                                let is_cursor = cursor == Some(position);
                                this.render_row(position, is_cursor, has_focus, cx)
                            })
                            .collect()
                    }),
                )
                .track_scroll(&self.scroll)
                .size_full(),
            )
            .child(Scrollbar::vertical(&self.scroll))
            .context_menu(move |menu, _, cx| tab.read(cx).build_menu(menu, &tab))
            .into_any_element()
    }

    /// Shows a row. A new key and an ended key can have the same name, so the position selects
    /// the row of the cursor.
    fn render_row(
        &self,
        position: usize,
        is_cursor: bool,
        has_focus: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let Some(row) = self.rows.get(position) else {
            return div().into_any_element();
        };
        let id = self.row_id(row);
        let is_selected = self.selection.contains(&id);
        let (content, label, depth, is_open) = self.render_row_content(row, cx);
        let theme = cx.theme();
        let border = if is_cursor && has_focus {
            theme.ring
        } else {
            theme.transparent
        };
        ListItem::new(("key", position))
            .role(Role::TreeItem)
            .aria_level(depth + 1)
            .aria_selected(is_selected)
            .when_some(is_open, |this, is_open| {
                this.aria_expanded(is_open)
                    .aria_description(open_state(is_open))
            })
            .when(is_cursor, |this| this.aria_active_descendant())
            .w_full()
            .h(px(ROW_HEIGHT))
            .p_0()
            .border_1()
            .border_color(border)
            .rounded(theme.radius)
            .selected(is_selected)
            .accessibility_label(label)
            .on_click(cx.listener(move |this, event: &ClickEvent, window, cx| {
                this.list_focus.focus(window, cx);
                let modifiers = event.modifiers();
                let extent = if modifiers.shift {
                    Extent::Range
                } else if modifiers.platform {
                    Extent::Toggle
                } else {
                    Extent::One
                };
                this.select_row(position, extent, window, cx);
                if extent == Extent::One {
                    this.toggle(position, None, cx);
                }
            }))
            // The menu contains the commands for the selected rows.
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(move |this, _, window, cx| {
                    this.list_focus.focus(window, cx);
                    let id = this.rows.get(position).map(|row| this.row_id(row));
                    if id.is_some_and(|id| !this.selection.contains(&id)) {
                        this.select_row(position, Extent::One, window, cx);
                    }
                }),
            )
            .child(content)
            .into_any_element()
    }

    /// Returns the content, the text for VoiceOver, the level, and whether a group is open.
    fn render_row_content(
        &self,
        row: &ListRow,
        cx: &App,
    ) -> (AnyElement, String, usize, Option<bool>) {
        let theme = cx.theme();
        let line = |depth: usize| {
            h_flex()
                .size_full()
                .min_w_0()
                .gap_1p5()
                .pr_3()
                .pl(px(8. + INDENT * depth as f32))
                .text_size(BODY)
        };
        let name = |part: &[u8]| -> SharedString {
            // A name can end with the colon of its group.
            match part {
                [] => "(empty)".into(),
                bytes => shorten(bytes),
            }
        };
        let (key, start, depth) = match row {
            ListRow::Read(Row::Group {
                prefix,
                start,
                depth,
                count,
                is_open,
            }) => {
                let icon = if *is_open {
                    IconName::ChevronDown
                } else {
                    IconName::ChevronRight
                };
                let name = name(&prefix[*start..]);
                let count = format::count(*count, "key");
                let content = line(*depth)
                    .child(quiet_icon(icon, cx).xsmall().flex_none())
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .font_medium()
                            .child(name.clone()),
                    )
                    .child(button_caption(count.clone(), cx).flex_none());
                return (
                    content.into_any_element(),
                    format!("{name}, {count}"),
                    *depth,
                    Some(*is_open),
                );
            }
            ListRow::Read(Row::Key {
                index,
                start,
                depth,
            }) => (&self.scan.keys[*index], *start, *depth),
            ListRow::Created(name) => {
                let kind = self.pending.created(name).map(|(items, _)| items.kind());
                let text = shorten(&name.0);
                let mut label = text.to_string();
                if let Some(kind) = kind {
                    label.push_str(&format!(", {}", kind.name()));
                }
                label.push_str(", new");
                let content = line(0)
                    .children(kind.map(|kind| kind_mark(kind, cx)))
                    .child(div().flex_1().min_w_0().truncate().child(text))
                    .child(
                        div()
                            .flex_none()
                            .text_size(CAPTION)
                            .text_color(pending_color(cx))
                            .child("New"),
                    );
                return (content.into_any_element(), label, 0, None);
            }
        };
        let entry = &key.entry;
        let changes = self.pending.of(&entry.name);
        let word =
            change_word(changes.map(|(_, change)| matches!(change, KeyChange::Delete { .. })));
        let is_deleted = word == Some("Deleted");
        let expiry = match key.remaining(now(cx)) {
            _ if key.is_gone => Some("Gone".to_owned()),
            Some(time) if time.is_zero() => Some("Expired".to_owned()),
            time => time.map(period),
        };
        let length = length(entry);
        let name = name(&entry.name.0[start..]);
        let kind = entry.kind.name();
        let mut label = format!("{}, {kind}", shorten(&entry.name.0));
        let parts = [word.map(str::to_owned), expiry.clone(), length.clone()];
        for part in parts.into_iter().flatten() {
            label.push_str(", ");
            label.push_str(&part);
        }
        let column = |width: f32, text: Option<String>| {
            button_caption(text.unwrap_or_default(), cx)
                .flex_none()
                .w(px(width))
                .text_right()
                .truncate()
        };
        let state = match word {
            Some(word) => column(EXPIRY_WIDTH, Some(word.to_owned())).text_color(if is_deleted {
                theme.red
            } else {
                pending_color(cx)
            }),
            None => column(EXPIRY_WIDTH, expiry),
        };
        let content = line(depth)
            .child(kind_mark(entry.kind, cx))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .when(is_deleted || key.is_gone, |this| {
                        this.line_through().text_color(theme.muted_foreground)
                    })
                    .child(name),
            )
            .child(state)
            .child(column(SIZE_WIDTH, length));
        (content.into_any_element(), label, depth, None)
    }
}

/// Returns the start of a name in one line. Two names never look the same, so a character
/// without a visible form has the form for the fields.
pub fn shorten(name: &[u8]) -> SharedString {
    crate::ui::data_tree::preview::shorten(&bytes::write_line(name)).into()
}
