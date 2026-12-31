//! The tabs of the window.

use gpui_kit::{
    AnyElement, App, Context, Entity, Focusable as _, InteractiveElement as _, IntoElement,
    MouseButton, ParentElement as _, SharedString, Styled as _, Window,
    component::{
        ActiveTheme as _, Icon, Sizable as _,
        button::{Button, ButtonVariants as _},
        h_flex,
        tab::{self, TabBar},
    },
    div,
};

use yorozu_core::Place;

use super::Shell;
use crate::{
    actions::{CloseTab, NewEditor, WINDOW_CONTEXT, dispatch},
    assets::IconName,
    model::ConnectionId,
    theme::{BODY, connection_color},
    ui::{
        compare::CompareTab,
        console::ConsoleTab,
        documents::DocumentsTab,
        elements::Placeholder,
        keys::KeysTab,
        sidebar::{place_icon, place_name},
        sql::SqlTab,
        table::TableTab,
    },
};

/// A tab of the window.
pub struct Tab {
    /// Identifies the tab after its position changed.
    id: usize,
    pub content: Content,
}

/// What a tab shows.
#[derive(Clone)]
pub enum Content {
    Table(Entity<TableTab>),
    Sql(Entity<SqlTab>),
    Compare(Entity<CompareTab>),
    Documents(Entity<DocumentsTab>),
    Keys(Entity<KeysTab>),
    Console(Entity<ConsoleTab>),
}

impl Content {
    /// Returns the connection that gives the tab its color.
    pub fn connection(&self, cx: &App) -> Option<ConnectionId> {
        match self {
            Self::Table(tab) => Some(tab.read(cx).connection().clone()),
            Self::Sql(tab) => tab.read(cx).connection().cloned(),
            Self::Compare(tab) => tab.read(cx).connection().cloned(),
            Self::Documents(tab) => Some(tab.read(cx).connection().clone()),
            Self::Keys(tab) => Some(tab.read(cx).connection().clone()),
            Self::Console(tab) => tab.read(cx).connection().cloned(),
        }
    }

    pub(super) fn view(&self) -> AnyElement {
        match self {
            Self::Table(tab) => tab.clone().into_any_element(),
            Self::Sql(tab) => tab.clone().into_any_element(),
            Self::Compare(tab) => tab.clone().into_any_element(),
            Self::Documents(tab) => tab.clone().into_any_element(),
            Self::Keys(tab) => tab.clone().into_any_element(),
            Self::Console(tab) => tab.clone().into_any_element(),
        }
    }

    fn title(&self, cx: &App) -> SharedString {
        match self {
            Self::Table(tab) => tab.read(cx).table().name.clone().into(),
            Self::Sql(tab) => tab.read(cx).title(),
            Self::Compare(_) => "Comparison".into(),
            Self::Documents(tab) => place_name(tab.read(cx).place()),
            Self::Keys(tab) => place_name(tab.read(cx).place()),
            Self::Console(tab) => tab.read(cx).title(),
        }
    }

    fn icon(&self, cx: &App) -> IconName {
        match self {
            Self::Table(_) => IconName::Table2,
            Self::Sql(_) => IconName::FileCode,
            Self::Compare(_) => IconName::GitCompareArrows,
            Self::Documents(tab) => place_icon(tab.read(cx).place().kind),
            Self::Keys(tab) => place_icon(tab.read(cx).place().kind),
            Self::Console(_) => IconName::SquareTerminal,
        }
    }

    fn focus(&self, window: &mut Window, cx: &mut App) {
        let handle = match self {
            Self::Table(tab) => tab.focus_handle(cx),
            Self::Sql(tab) => tab.focus_handle(cx),
            Self::Compare(tab) => tab.focus_handle(cx),
            Self::Documents(tab) => tab.focus_handle(cx),
            Self::Keys(tab) => tab.focus_handle(cx),
            Self::Console(tab) => tab.focus_handle(cx),
        };
        handle.focus(window, cx);
    }

    /// Reads the content again.
    pub(super) fn refresh(&self, window: &mut Window, cx: &mut App) {
        match self {
            Self::Table(tab) => tab.update(cx, |tab, cx| tab.refresh(window, cx)),
            Self::Sql(_) | Self::Console(_) => {}
            Self::Compare(tab) => tab.update(cx, |tab, cx| tab.run(window, cx)),
            Self::Documents(tab) => tab.update(cx, |tab, cx| tab.refresh(window, cx)),
            Self::Keys(tab) => tab.update(cx, |tab, cx| tab.refresh(window, cx)),
        }
    }

    /// Writes the rows to a file.
    pub(super) fn export(&self, window: &mut Window, cx: &mut App) {
        match self {
            Self::Table(tab) => tab.update(cx, |tab, cx| tab.export(window, cx)),
            Self::Sql(tab) => tab.update(cx, |tab, cx| tab.export(window, cx)),
            Self::Compare(tab) => tab.update(cx, |tab, cx| tab.export(window, cx)),
            Self::Documents(tab) => tab.update(cx, |tab, cx| tab.export(window, cx)),
            Self::Keys(tab) => tab.update(cx, |tab, cx| tab.export(window, cx)),
            Self::Console(tab) => tab.update(cx, |tab, cx| tab.export(window, cx)),
        }
    }

    /// Moves the keyboard focus to the search or to the conditions.
    pub(super) fn find(&self, window: &mut Window, cx: &mut App) {
        match self {
            Self::Table(tab) => tab.update(cx, |tab, cx| tab.find(window, cx)),
            Self::Documents(tab) => tab.update(cx, |tab, cx| tab.find(window, cx)),
            Self::Keys(tab) => tab.update(cx, |tab, cx| tab.find(window, cx)),
            // The editor has a search of its own.
            Self::Sql(_) | Self::Compare(_) | Self::Console(_) => {}
        }
    }

    /// Returns whether the tab has changes that the user can review.
    pub(super) fn has_changes(&self, cx: &App) -> bool {
        match self {
            Self::Table(_) | Self::Documents(_) | Self::Keys(_) => {
                self.unfinished_work(cx).is_some()
            }
            // The unfinished work of an editor is a transaction.
            Self::Sql(_) | Self::Compare(_) | Self::Console(_) => false,
        }
    }

    /// Shows the changes that the database does not have yet.
    pub(super) fn review(&self, window: &mut Window, cx: &mut App) {
        match self {
            Self::Table(tab) => tab.update(cx, |tab, cx| tab.review(window, cx)),
            Self::Documents(tab) => tab.update(cx, |tab, cx| tab.review(window, cx)),
            Self::Keys(tab) => tab.update(cx, |tab, cx| tab.review(window, cx)),
            Self::Sql(_) | Self::Compare(_) | Self::Console(_) => {}
        }
    }

    /// Discards the changes that the database does not have yet.
    pub(super) fn discard_changes(&self, window: &mut Window, cx: &mut App) {
        match self {
            Self::Table(tab) => tab.update(cx, |tab, cx| tab.discard_pending(window, cx)),
            Self::Documents(tab) => tab.update(cx, |tab, cx| tab.discard_pending(window, cx)),
            Self::Keys(tab) => tab.update(cx, |tab, cx| tab.discard_pending(window, cx)),
            Self::Sql(_) | Self::Compare(_) | Self::Console(_) => {}
        }
    }

    /// Returns whether the content comes from one place of a connection. The tab closes with
    /// the connection.
    fn belongs_to(&self, id: &ConnectionId, cx: &App) -> bool {
        match self {
            Self::Table(tab) => tab.read(cx).connection() == id,
            Self::Documents(tab) => tab.read(cx).connection() == id,
            Self::Keys(tab) => tab.read(cx).connection() == id,
            Self::Sql(_) | Self::Compare(_) | Self::Console(_) => false,
        }
    }

    /// Returns the part of a database without SQL that the tab shows.
    pub(super) fn place<'a>(&self, cx: &'a App) -> Option<(&'a ConnectionId, &'a Place)> {
        match self {
            Self::Documents(tab) => {
                let tab = tab.read(cx);
                Some((tab.connection(), tab.place()))
            }
            Self::Keys(tab) => {
                let tab = tab.read(cx);
                Some((tab.connection(), tab.place()))
            }
            Self::Table(_) | Self::Sql(_) | Self::Compare(_) | Self::Console(_) => None,
        }
    }

    /// Explains what the user loses if the tab closes now.
    pub(super) fn unfinished_work(&self, cx: &App) -> Option<String> {
        match self {
            Self::Table(tab) => tab.read(cx).unfinished_work(cx),
            Self::Sql(tab) => tab.read(cx).unfinished_work().map(str::to_owned),
            Self::Compare(_) => None,
            Self::Documents(tab) => tab.read(cx).unfinished_work(),
            Self::Keys(tab) => tab.read(cx).unfinished_work(cx),
            Self::Console(tab) => tab.read(cx).unfinished_work(),
        }
    }
}

impl Shell {
    /// Returns the selected tab.
    pub(in crate::ui) fn tab(&self) -> Option<&Tab> {
        self.tabs.get(self.selected)
    }

    /// Returns the table of the selected tab.
    pub fn table(&self) -> Option<&Entity<TableTab>> {
        match &self.tab()?.content {
            Content::Table(tab) => Some(tab),
            _ => None,
        }
    }

    /// Returns the SQL editor of the selected tab.
    pub fn sql(&self) -> Option<&Entity<SqlTab>> {
        match &self.tab()?.content {
            Content::Sql(tab) => Some(tab),
            _ => None,
        }
    }

    /// Returns the comparison of the selected tab.
    pub fn comparison(&self) -> Option<&Entity<CompareTab>> {
        match &self.tab()?.content {
            Content::Compare(tab) => Some(tab),
            _ => None,
        }
    }

    /// Returns the documents of the selected tab.
    pub fn documents(&self) -> Option<&Entity<DocumentsTab>> {
        match &self.tab()?.content {
            Content::Documents(tab) => Some(tab),
            _ => None,
        }
    }

    /// Returns the keys of the selected tab.
    pub fn keys(&self) -> Option<&Entity<KeysTab>> {
        match &self.tab()?.content {
            Content::Keys(tab) => Some(tab),
            _ => None,
        }
    }

    /// Returns the console of the selected tab.
    pub fn console(&self) -> Option<&Entity<ConsoleTab>> {
        match &self.tab()?.content {
            Content::Console(tab) => Some(tab),
            _ => None,
        }
    }

    /// Adds a tab at the end, and shows it.
    pub(super) fn add_tab(
        &mut self,
        content: Content,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.next_tab += 1;
        self.tabs.push(Tab {
            id: self.next_tab,
            content,
        });
        self.select(self.tabs.len() - 1, window, cx);
    }

    /// Shows a tab.
    pub fn select(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        self.selected = index;
        if let Some(tab) = self.tab() {
            tab.content.focus(window, cx);
            let title = tab.content.title(cx);
            window.set_window_title(&title);
        }
        self.show_place(cx);
        cx.notify();
    }

    /// Marks the table or the place of the selected tab in the sidebar.
    pub(super) fn show_place(&mut self, cx: &mut Context<Self>) {
        if let Some((id, place)) = self.tab().and_then(|tab| tab.content.place(cx)) {
            let (id, place) = (id.clone(), place.clone());
            self.sidebar
                .update(cx, |sidebar, cx| sidebar.select_place(&id, &place, cx));
            return;
        }
        let Some(tab) = self.table().map(|tab| tab.read(cx)) else {
            return;
        };
        let (id, table) = (tab.connection().clone(), tab.table().clone());
        self.sidebar
            .update(cx, |sidebar, cx| sidebar.select_table(&id, &table, cx));
    }

    /// Closes a tab, and shows its neighbor.
    pub(super) fn close_tab(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(tab) = self.tabs.get(index) else {
            return;
        };
        let (id, work) = (tab.id, tab.content.unfinished_work(cx));
        let remove = move |shell: &mut Self, window: &mut Window, cx: &mut Context<Self>| {
            // Other tabs can have closed while the user decided.
            if let Some(index) = shell.tabs.iter().position(|tab| tab.id == id) {
                shell.remove_tab(index, window, cx);
            }
        };
        self.ask_to_discard("Close", work, remove, window, cx);
    }

    fn remove_tab(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        self.tabs.remove(index);
        self.save_editors(cx);
        let selected = if index < self.selected {
            self.selected - 1
        } else {
            self.selected.min(self.tabs.len().saturating_sub(1))
        };
        self.show_after_removal(selected, window, cx);
    }

    /// Closes the tabs with the content of a connection.
    pub(super) fn remove_content(
        &mut self,
        id: &ConnectionId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let selected = self.tab().map(|tab| tab.id);
        let count = self.tabs.len();
        self.tabs.retain(|tab| !tab.content.belongs_to(id, cx));
        if self.tabs.len() == count {
            return;
        }
        let position = self.tabs.iter().position(|tab| Some(tab.id) == selected);
        self.show_after_removal(position.unwrap_or_default(), window, cx);
    }

    fn show_after_removal(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        if self.tabs.is_empty() {
            self.selected = 0;
            // The commands of the window need the focus inside it.
            self.focus.focus(window, cx);
            cx.notify();
        } else {
            self.select(index, window, cx);
        }
    }

    pub(super) fn render_tabs(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        if self.tabs.is_empty() {
            return None;
        }
        let tabs = self
            .tabs
            .iter()
            .enumerate()
            .map(|(index, tab)| self.render_tab(index, tab, cx))
            .collect::<Vec<_>>();
        Some(
            TabBar::new("tabs")
                .folder()
                .menu(true)
                .selected_index(self.selected)
                .on_click(cx.listener(|this, index: &usize, window, cx| {
                    this.select(*index, window, cx);
                }))
                .children(tabs)
                .suffix(
                    h_flex().h_full().px_1p5().child(
                        Button::new("new-editor")
                            .ghost()
                            .xsmall()
                            .icon(IconName::Plus)
                            .accessibility_label("New editor")
                            .tooltip_with_action("New editor", &NewEditor, Some(WINDOW_CONTEXT))
                            .on_click(dispatch(NewEditor)),
                    ),
                )
                .into_any_element(),
        )
    }

    fn render_tab(&self, index: usize, tab: &Tab, cx: &mut Context<Self>) -> tab::Tab {
        let connections = self.connections.read(cx);
        let color = tab
            .content
            .connection(cx)
            .and_then(|id| Some(connections.entry(&id)?.saved.color))
            .map(|color| connection_color(color, cx));
        let title = tab.content.title(cx);
        let id = tab.id;
        tab::Tab::new()
            .aria_label(title.clone())
            .prefix(
                h_flex()
                    .pl_2()
                    .gap_1p5()
                    .children(color.map(|color| div().size_2().rounded_full().bg(color)))
                    .child(
                        Icon::new(tab.content.icon(cx))
                            .xsmall()
                            .text_color(cx.theme().muted_foreground),
                    ),
            )
            .child(
                div()
                    .id(("tab-title", id))
                    .max_w_48()
                    .truncate()
                    .text_size(BODY)
                    .on_mouse_down(
                        MouseButton::Middle,
                        cx.listener(move |this, _, window, cx| {
                            this.close_tab(index, window, cx);
                        }),
                    )
                    .child(title.clone()),
            )
            .suffix(
                div().pr_1().child(
                    Button::new(("close-tab", id))
                        .ghost()
                        .xsmall()
                        .icon(IconName::X)
                        .accessibility_label(format!("Close {title}"))
                        .tooltip_with_action("Close the tab", &CloseTab, Some(WINDOW_CONTEXT))
                        .on_click(cx.listener(move |this, _, window, cx| {
                            cx.stop_propagation();
                            this.close_tab(index, window, cx);
                        })),
                ),
            )
    }

    pub(super) fn render_no_tab(&self, cx: &App) -> impl IntoElement + use<> {
        Placeholder::new(IconName::Table2, "Select a name on the left")
            .explanation(
                "Connect to a database, and click a name to see its content. Press ⌘K to search \
                 all names, and ⌘T to write a statement.",
            )
            .render(cx)
    }
}
