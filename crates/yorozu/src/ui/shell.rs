//! The window with the title bar, the connections, and the tabs.

mod comparisons;
mod editors;
mod tabs;

use std::{path::Path, pin::pin, rc::Rc, sync::Arc, time::Duration};

use futures_util::future::select;
use gpui_kit::{
    AnyElement, App, AppContext as _, Context, Entity, ExternalPaths, FocusHandle, Focusable,
    InteractiveElement as _, IntoElement, ParentElement as _, PathPromptOptions, Render,
    Styled as _, Subscription, Task, Window,
    component::{
        ActiveTheme as _, WindowExt as _,
        dialog::DialogId,
        resizable::{h_resizable, resizable_panel},
        v_flex,
    },
    div,
    prelude::FluentBuilder as _,
    px,
};
use yorozu_core::{Opens, Place, TableName, Target};

pub(super) use self::tabs::{Content, Tab};
use super::{
    console,
    dialogs::{self, Dialog},
    documents::{DocumentsEvent, DocumentsTab},
    keys::KeysTab,
    notices,
    sidebar::{Sidebar, SidebarEvent},
    table::TableTab,
    welcome,
};
use crate::{
    actions::{
        About, AddConnection, CloseTab, CloseWindow, DiscardChanges, Export, FilterSidebar, Find,
        Import, Minimize, NewComparison, NewEditor, NextTab, OpenFile, PreviousTab, Quit, Refresh,
        ReviewChanges, ShowCommands, ShowHistory, ShowSettings, ShowTab, ToggleInspector,
        ToggleProtection, ToggleSidebar, WINDOW_CONTEXT, Zoom,
    },
    model::{
        ConnectionId, Connections, ConnectionsEvent, Entry, History, PasswordSource,
        SavedConnection, State,
    },
    secrets::Secrets,
    settings::Settings,
    store::Store,
    theme::{self, protected_color},
};

/// The name that GPUI uses to show the area for dropped files.
const DROP_GROUP: &str = "window";
const SIDEBAR_WIDTH: f32 = 240.;
const SIDEBAR_WIDTHS: (f32, f32) = (180., 420.);
/// The line at the top of the window for a protected connection.
const PROTECTED_LINE: f32 = 3.;
/// The longest time that the servers have to end the connections.
const CLOSE_TIME: Duration = Duration::from_secs(3);

/// The content of the window.
pub struct Shell {
    focus: FocusHandle,
    connections: Entity<Connections>,
    sidebar: Entity<Sidebar>,
    tabs: Vec<Tab>,
    selected: usize,
    /// The number of the next tab.
    next_tab: usize,
    store: Store,
    history: Entity<History>,
    /// The number in the title of the next editor.
    next_editor: usize,
    /// Saves the texts of the editors after a delay.
    saving: Option<Task<()>>,
    /// Ends after the servers have ended the connections. The window closes earlier.
    ending: Option<Task<()>>,
    /// The last question whether the window can close.
    question: Option<DialogId>,
    _subscriptions: Vec<Subscription>,
}

impl Focusable for Shell {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Shell {
    /// Creates the content of the window from the files in `store`.
    pub fn new(
        store: Store,
        secrets: Arc<dyn Secrets>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let (history, history_problem) = History::load(store.clone());
        if let Some(problem) = history_problem {
            log::error!("The history is not available: {problem}");
        }
        let (connections, problem) = Connections::load(store.clone(), secrets);
        let connections = cx.new(|_| connections);
        let sidebar = cx.new(|cx| Sidebar::new(connections.clone(), window, cx));
        let subscriptions = vec![
            cx.observe_window_appearance(window, |_, window, cx| {
                theme::apply(window.appearance(), cx);
            }),
            cx.observe_global::<Settings>(|_, cx| cx.notify()),
            cx.observe(&connections, |_, _, cx| cx.notify()),
            cx.subscribe_in(&connections, window, Self::handle_connection),
            cx.subscribe_in(&sidebar, window, Self::handle_sidebar),
            cx.on_focus_lost(window, Self::keep_focus),
        ];
        let shell = cx.weak_entity();
        window.on_window_should_close(cx, move |window, cx| {
            if shell.upgrade().is_none() {
                return true;
            }
            // AppKit uses the window until the answer, so the window closes later.
            let shell = shell.clone();
            let closing = window.spawn(cx, async move |cx| {
                let _ = shell.update_in(cx, |shell, window, cx| shell.close(window, cx));
            });
            closing.detach();
            false
        });
        let focus = cx.focus_handle();
        focus.focus(window, cx);
        if let Some(problem) = problem {
            // The window can show a notice only after it has its content.
            window.defer(cx, move |window, cx| {
                notices::show_error("Yorozu cannot read all connections", problem, window, cx);
            });
        }
        let mut shell = Self {
            focus,
            connections,
            sidebar,
            tabs: Vec::new(),
            selected: 0,
            next_tab: 0,
            store,
            history: cx.new(|_| history),
            next_editor: 0,
            saving: None,
            ending: None,
            question: None,
            _subscriptions: subscriptions,
        };
        shell.restore_editors(window, cx);
        shell
    }

    /// Moves the keyboard focus to the window after the element with the focus
    /// disappeared. Without a focus, the commands of the window have no keys.
    ///
    /// The window itself has no operation for the key Return, so a second press performs
    /// nothing.
    fn keep_focus(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        // The library keeps the focus in an open dialog.
        if window.has_active_dialog(cx) {
            return;
        }
        self.focus.focus(window, cx);
        // GPUI draws no frame for a focus that changes now.
        window.defer(cx, |window, _| window.refresh());
    }

    /// Returns the connections.
    pub fn connections(&self) -> &Entity<Connections> {
        &self.connections
    }

    /// Returns the statements that ran before.
    pub(super) fn history(&self) -> &Entity<History> {
        &self.history
    }

    /// Returns the connection of the selected tab.
    pub(super) fn current_connection<'a>(&self, cx: &'a App) -> Option<&'a Entry> {
        let id = self.tab()?.content.connection(cx)?;
        self.connections.read(cx).entry(&id)
    }

    fn handle_connection(
        &mut self,
        _: &Entity<Connections>,
        event: &ConnectionsEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match event {
            ConnectionsEvent::Opened(_) => {}
            ConnectionsEvent::Closed(id) => self.remove_content(id, window, cx),
            ConnectionsEvent::Failed(id, error) => {
                let connections = self.connections.read(cx);
                let name = connections.entry(id).map(|entry| entry.saved.name.clone());
                let title = format!("Yorozu cannot connect to {}", name.unwrap_or_default());
                notices::show_error(title, error.clone(), window, cx);
            }
        }
        cx.notify();
    }

    fn handle_sidebar(
        &mut self,
        _: &Entity<Sidebar>,
        event: &SidebarEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match event {
            SidebarEvent::Connect(id) => self.connect(id, window, cx),
            SidebarEvent::Disconnect(id) => self.disconnect(id, window, cx),
            SidebarEvent::ReadNames(id) => self.read_names(id, cx),
            SidebarEvent::Edit(id) => self.edit_connection(id, window, cx),
            SidebarEvent::Duplicate(id) => self.duplicate_connection(id, window, cx),
            SidebarEvent::Delete(id) => self.delete_connection(id, window, cx),
            SidebarEvent::OpenTable(id, table) => self.open_table(id, table, window, cx),
            SidebarEvent::OpenPlace(id, place) => self.open_place(id, place, window, cx),
            SidebarEvent::CopyName(name) => {
                super::elements::copy(name.clone(), "the name", window, cx);
            }
            SidebarEvent::OpenEditor(id, place) => {
                self.open_editor(Some(id.clone()), place.clone(), window, cx);
            }
            SidebarEvent::OpenRoutine(id, routine) => self.open_routine(id, routine, window, cx),
        }
    }

    /// Connects, and asks for the password if the user did not store it.
    pub fn connect(&mut self, id: &ConnectionId, window: &mut Window, cx: &mut Context<Self>) {
        let connections = self.connections.read(cx);
        let Some(entry) = connections.entry(id) else {
            return;
        };
        if !matches!(entry.state, State::Closed) {
            return;
        }
        if entry.saved.password == PasswordSource::Ask {
            dialogs::protection::ask_password(&self.connections, id, window, cx);
        } else {
            self.connections
                .update(cx, |connections, cx| connections.connect(id, None, cx));
        }
    }

    /// Ends a connection. The tabs with its content close.
    pub fn disconnect(&mut self, id: &ConnectionId, window: &mut Window, cx: &mut Context<Self>) {
        let (id, work) = (id.clone(), self.work_of(id, cx));
        let end = move |shell: &mut Self, _: &mut Window, cx: &mut Context<Self>| {
            shell
                .connections
                .update(cx, |connections, cx| connections.disconnect(&id, cx));
        };
        self.ask_to_discard("Disconnect", work, end, window, cx);
    }

    /// Reads the names in the database of an open connection again.
    pub(super) fn read_names(&self, id: &ConnectionId, cx: &mut Context<Self>) {
        self.connections
            .update(cx, |connections, cx| connections.refresh(id, cx));
    }

    /// Explains what the user loses if a connection ends now.
    fn work_of(&self, id: &ConnectionId, cx: &App) -> Option<String> {
        self.tabs.iter().find_map(|tab| {
            let is_affected = tab.content.connection(cx).as_ref() == Some(id);
            is_affected.then(|| tab.content.unfinished_work(cx))?
        })
    }

    /// Performs an operation. If it discards unfinished work, the user has to
    /// confirm it first. Returns the dialog with the question.
    fn ask_to_discard(
        &mut self,
        verb: &'static str,
        work: Option<String>,
        perform: impl Fn(&mut Self, &mut Window, &mut Context<Self>) + 'static,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<DialogId> {
        if work.is_none() {
            perform(self, window, cx);
            return None;
        }
        let shell = cx.weak_entity();
        let perform = move |window: &mut Window, cx: &mut App| {
            let _ = shell.update(cx, |shell, cx| perform(shell, window, cx));
        };
        dialogs::ask_to_discard(verb, work, perform, window, cx)
    }

    /// Shows the settings of a connection.
    pub fn edit_connection(&self, id: &ConnectionId, window: &mut Window, cx: &mut Context<Self>) {
        let connections = self.connections.read(cx);
        if let Some(saved) = connections.entry(id).map(|entry| entry.saved.clone()) {
            self.show_settings(saved, window, cx);
        }
    }

    fn show_settings(&self, saved: SavedConnection, window: &mut Window, cx: &mut Context<Self>) {
        let shell = cx.weak_entity();
        let work_of = move |id: &ConnectionId, cx: &App| {
            let shell = shell.upgrade()?;
            shell.read(cx).work_of(id, cx)
        };
        dialogs::connection::edit(&self.connections, saved, Rc::new(work_of), window, cx);
    }

    /// Shows the settings of a copy. The app adds the copy after the user saves it.
    pub fn duplicate_connection(
        &mut self,
        id: &ConnectionId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let connections = self.connections.read(cx);
        let Some(original) = connections.entry(id).map(|entry| entry.saved.clone()) else {
            return;
        };
        let color = dialogs::connection::next_color(&self.connections, cx);
        let copy = SavedConnection {
            password: original.password,
            ..SavedConnection::new(format!("{} copy", original.name), color, original.profile)
        };
        // The Keychain has no password for the copy, so the user has to enter it.
        self.show_settings(copy, window, cx);
    }

    /// Asks, and then forgets a connection.
    pub fn delete_connection(
        &self,
        id: &ConnectionId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(entry) = self.connections.read(cx).entry(id) else {
            return;
        };
        let (title, explanation) = describe_deletion(&entry.saved.name, self.work_of(id, cx));
        let (shell, id) = (cx.weak_entity(), id.clone());
        Dialog::new(title, "Delete").dangerous().confirm(
            explanation,
            move |window, cx| {
                let _ = shell.update(cx, |shell, cx| {
                    let result = shell
                        .connections
                        .update(cx, |connections, cx| connections.remove(&id, cx));
                    shell.report_write(result, window, cx);
                });
            },
            window,
            cx,
        );
    }

    /// Tells the user that the file with the connections is not writable.
    fn report_write(
        &self,
        result: std::io::Result<()>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Err(error) = result {
            let title = "Yorozu cannot save the connections";
            notices::show_error(title, error.to_string(), window, cx);
        }
    }

    /// Opens a SQLite file. The app adds a connection for a new file.
    pub fn open_file(&mut self, file: &Path, window: &mut Window, cx: &mut Context<Self>) {
        let known = self
            .connections
            .read(cx)
            .entries()
            .iter()
            .find_map(|entry| {
                let is_same =
                    matches!(&entry.saved.profile.target, Target::Sqlite(path) if path == file);
                is_same.then(|| entry.saved.id.clone())
            });
        let id = known.unwrap_or_else(|| {
            let color = dialogs::connection::next_color(&self.connections, cx);
            let saved = SavedConnection::for_file(file, color);
            let id = saved.id.clone();
            let result = self
                .connections
                .update(cx, |connections, cx| connections.save(saved, cx));
            self.report_write(result, window, cx);
            id
        });
        self.connect(&id, window, cx);
    }

    fn select_file(&self, window: &mut Window, cx: &mut Context<Self>) {
        let selection = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some("Open".into()),
        });
        cx.spawn_in(window, async move |this, cx| {
            // Without a panel, a result with an error or without a file exists.
            let Ok(Ok(Some(files))) = selection.await else {
                return;
            };
            for file in files {
                let _ = this.update_in(cx, |this, window, cx| this.open_file(&file, window, cx));
            }
        })
        .detach();
    }

    fn open_dropped(&mut self, paths: &ExternalPaths, window: &mut Window, cx: &mut Context<Self>) {
        for file in paths.paths() {
            self.open_file(file, window, cx);
        }
    }

    /// Shows a table. A table that a tab shows already gets no second tab.
    pub fn open_table(
        &mut self,
        id: &ConnectionId,
        table: &TableName,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let position = self.tabs.iter().position(|tab| match &tab.content {
            Content::Table(tab) => {
                let tab = tab.read(cx);
                tab.connection() == id && tab.first_table() == table
            }
            _ => false,
        });
        if let Some(position) = position {
            self.select(position, window, cx);
            return;
        }
        let Some(open) = self.connections.read(cx).open(id) else {
            return;
        };
        let (connections, connection) = (self.connections.clone(), open.connection.clone());
        let (id, table) = (id.clone(), table.clone());
        let tab = cx.new(|cx| TableTab::new(connections, id, connection, table, window, cx));
        // The commands for changes and the title depend on the tab.
        cx.observe(&tab, |this, _, cx| {
            this.show_place(cx);
            cx.notify();
        })
        .detach();
        self.add_tab(Content::Table(tab), window, cx);
    }

    /// Opens a console for a command of a tab with documents.
    fn handle_documents(
        &mut self,
        tab: &Entity<DocumentsTab>,
        event: &DocumentsEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let DocumentsEvent::RunText { place, text } = event;
        let id = tab.read(cx).connection().clone();
        console::open_and_run(self, id, Some(place.clone()), text.clone(), window, cx);
    }

    /// Shows the documents or the keys of a place. A place that a tab shows already gets no
    /// second tab.
    pub fn open_place(
        &mut self,
        id: &ConnectionId,
        place: &Place,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let is_shown = |tab: &Tab| tab.content.place(cx) == Some((id, place));
        if let Some(position) = self.tabs.iter().position(is_shown) {
            self.select(position, window, cx);
            return;
        }
        let Some(open) = self.connections.read(cx).store(id) else {
            return;
        };
        let (connections, store) = (self.connections.clone(), open.store.clone());
        let (id, place) = (id.clone(), place.clone());
        // The commands for changes depend on the tab.
        let content = match place.kind.opens() {
            Opens::Documents => {
                let tab = cx.new(|cx| DocumentsTab::new(connections, id, store, place, window, cx));
                cx.observe(&tab, |_, _, cx| cx.notify()).detach();
                cx.subscribe_in(&tab, window, Self::handle_documents)
                    .detach();
                Content::Documents(tab)
            }
            Opens::Keys => {
                let tab = cx.new(|cx| KeysTab::new(connections, id, store, place, window, cx));
                cx.observe(&tab, |_, _, cx| cx.notify()).detach();
                Content::Keys(tab)
            }
            Opens::Places => return,
        };
        self.add_tab(content, window, cx);
    }

    /// Protects the connection of the tab, or asks to allow changes.
    fn toggle_protection(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(entry) = self.current_connection(cx) else {
            return;
        };
        let id = entry.saved.id.clone();
        if !entry.saved.profile.is_protected || !entry.is_open() {
            return;
        }
        if entry.is_protected() {
            dialogs::protection::allow_changes(&self.connections, &id, window, cx);
        } else {
            self.connections
                .update(cx, |connections, cx| connections.protect(&id, cx));
        }
    }

    /// Closes the window, unless the user wants to keep unfinished work.
    fn close(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.can_close(window, cx) {
            self.end(window, cx);
        }
    }

    /// Returns whether the window has no unfinished work. Otherwise it asks the
    /// user, and closes after the confirmation.
    fn can_close(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let work = self
            .tabs
            .iter()
            .find_map(|tab| tab.content.unfinished_work(cx));
        if work.is_none() {
            return true;
        }
        // The user can repeat the request while the question is open.
        let is_asking = self.question.is_some() && window.active_dialog(cx) == self.question;
        if !is_asking {
            self.question = self.ask_to_discard("Close", work, Self::end, window, cx);
        }
        false
    }

    /// Returns whether the app can quit now. Otherwise the window asks the user.
    ///
    /// A logout waits for the answer of this function, so it does not wait for the
    /// servers.
    pub fn can_quit(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let can_quit = self.can_close(window, cx);
        if can_quit {
            self.save_editors(cx);
        } else {
            // The request can come from the Dock while another app is active.
            cx.activate(true);
            window.activate_window();
        }
        can_quit
    }

    /// Closes the window, and ends the connections.
    ///
    /// The window does not wait for the servers. If the user opens the app meanwhile, macOS
    /// informs only an app without a window. See [`Self::take_ending`].
    fn end(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.save_editors(cx);
        let closing = self
            .connections
            .update(cx, |connections, cx| connections.close_all(cx));
        let timer = cx.background_executor().timer(CLOSE_TIME);
        // The task ends after one of both.
        self.ending = Some(cx.background_spawn(async move {
            select(closing, pin!(timer)).await;
        }));
        window.remove_window();
    }

    /// Returns the task that ends the connections after the window closed. The app quits after
    /// the end of the task. Returns `None` if nothing closes the connections.
    pub fn take_ending(&mut self) -> Option<Task<()>> {
        self.ending.take()
    }

    fn render_content(&self, cx: &mut Context<Self>) -> AnyElement {
        let has_connections = !self.connections.read(cx).entries().is_empty();
        if !has_connections && self.tabs.is_empty() {
            return welcome::render().into_any_element();
        }
        let page = v_flex()
            .size_full()
            .min_w_0()
            .bg(cx.theme().background)
            .children(self.render_tabs(cx))
            .child(div().flex_1().min_h_0().child(match self.tab() {
                Some(tab) => tab.content.view(),
                None => Self::render_no_tab().into_any_element(),
            }));
        if Settings::get(cx).hides_sidebar {
            return page.into_any_element();
        }
        h_resizable("columns")
            .child(
                resizable_panel()
                    .size(px(SIDEBAR_WIDTH))
                    .size_range(px(SIDEBAR_WIDTHS.0)..px(SIDEBAR_WIDTHS.1))
                    .child(self.sidebar.clone()),
            )
            .child(resizable_panel().child(page))
            .into_any_element()
    }

    /// Adds the commands that work in every state of the window.
    fn add_app_commands<E: gpui_kit::InteractiveElement>(element: E, cx: &mut Context<Self>) -> E {
        dialogs::settings::text_size_commands(element)
            .on_action(cx.listener(|this, _: &Quit, window, cx| this.close(window, cx)))
            .on_action(cx.listener(|this, _: &CloseWindow, window, cx| this.close(window, cx)))
            .on_action(|_: &Minimize, window, _| window.minimize_window())
            .on_action(|_: &Zoom, window, _| window.zoom_window())
            .on_action(|_: &About, window, cx| dialogs::settings::about(window, cx))
            .on_action(cx.listener(|this, _: &ShowSettings, window, cx| {
                dialogs::settings::open(&this.history, window, cx);
            }))
            .on_action(cx.listener(|this, _: &AddConnection, window, cx| {
                dialogs::connection::add(&this.connections, window, cx);
            }))
            .on_action(cx.listener(|this, _: &NewEditor, window, cx| {
                let connection = this.connection_for_editor(cx);
                this.open_editor(connection, None, window, cx);
            }))
            .on_action(cx.listener(|this, _: &NewComparison, window, cx| {
                this.open_comparison(window, cx);
            }))
            .on_action(cx.listener(|this, _: &ShowHistory, window, cx| {
                this.show_history(window, cx);
            }))
            .on_action(cx.listener(|this, _: &OpenFile, window, cx| this.select_file(window, cx)))
            .on_action(cx.listener(|this, _: &ShowCommands, window, cx| {
                this.show_commands(window, cx);
            }))
            .on_action(|_: &ToggleSidebar, _, cx| {
                Settings::update(cx, |values| values.hides_sidebar = !values.hides_sidebar);
            })
            .on_action(cx.listener(|this, _: &FilterSidebar, window, cx| {
                Settings::update(cx, |values| values.hides_sidebar = false);
                this.sidebar
                    .update(cx, |sidebar, cx| sidebar.focus_filter(window, cx));
            }))
    }

    /// Adds the commands that need a tab. macOS disables their menu items in a
    /// window without a tab.
    fn add_tab_commands<E: gpui_kit::InteractiveElement>(element: E, cx: &mut Context<Self>) -> E {
        element
            .on_action(cx.listener(|this, _: &CloseTab, window, cx| {
                this.close_tab(this.selected, window, cx);
            }))
            .on_action(cx.listener(|this, _: &NextTab, window, cx| {
                this.select((this.selected + 1) % this.tabs.len(), window, cx);
            }))
            .on_action(cx.listener(|this, _: &PreviousTab, window, cx| {
                let count = this.tabs.len();
                this.select((this.selected + count - 1) % count, window, cx);
            }))
            .on_action(cx.listener(|this, tab: &ShowTab, window, cx| {
                if tab.0 < this.tabs.len() {
                    this.select(tab.0, window, cx);
                }
            }))
            .on_action(cx.listener(|this, _: &ToggleProtection, window, cx| {
                this.toggle_protection(window, cx);
            }))
            .on_action(cx.listener(|this, _: &Refresh, window, cx| {
                if let Some(tab) = this.tab() {
                    tab.content.refresh(window, cx);
                }
            }))
            .on_action(cx.listener(|this, _: &Find, window, cx| {
                if let Some(tab) = this.tab() {
                    tab.content.find(window, cx);
                }
            }))
            .on_action(cx.listener(|this, _: &Export, window, cx| {
                if let Some(tab) = this.tab() {
                    tab.content.export(window, cx);
                }
            }))
            .on_action(|_: &ToggleInspector, _, cx| {
                Settings::update(cx, |values| {
                    values.shows_inspector = !values.shows_inspector;
                });
            })
    }

    /// Adds the commands that need changes in the selected tab.
    fn add_change_commands<E: gpui_kit::InteractiveElement>(
        element: E,
        cx: &mut Context<Self>,
    ) -> E {
        element
            .on_action(cx.listener(|this, _: &ReviewChanges, window, cx| {
                if let Some(tab) = this.tab() {
                    tab.content.review(window, cx);
                }
            }))
            .on_action(cx.listener(|this, _: &DiscardChanges, window, cx| {
                if let Some(tab) = this.tab() {
                    tab.content.discard_changes(window, cx);
                }
            }))
    }
}

/// Returns the title and the text of the question before a deletion. `work` is
/// the work that ends with the connection.
fn describe_deletion(name: &str, work: Option<String>) -> (String, String) {
    let title = format!("Delete the connection {name}");
    let text = "Yorozu forgets the settings and the password. The database does not change.";
    match work {
        Some(work) => (
            format!("{title} and discard the changes?"),
            format!("{work} {text}"),
        ),
        None => (title, text.to_owned()),
    }
}

impl Render for Shell {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let (background, foreground, accent) = (theme.background, theme.foreground, theme.primary);
        let is_protected = self.current_connection(cx).is_some_and(Entry::is_protected);
        let content = v_flex()
            .id("window")
            .group(DROP_GROUP)
            .key_context(WINDOW_CONTEXT)
            .track_focus(&self.focus)
            .size_full()
            .bg(background)
            .text_color(foreground)
            .on_drop(cx.listener(Self::open_dropped));
        let content = Self::add_app_commands(content, cx);
        let content = if self.tabs.is_empty() {
            content
        } else {
            Self::add_tab_commands(content, cx)
        };
        let has_changes = self.tab().is_some_and(|tab| tab.content.has_changes(cx));
        let content = if has_changes {
            Self::add_change_commands(content, cx)
        } else {
            content
        };
        let can_import = self
            .table()
            .is_some_and(|table| table.read(cx).can_import());
        content
            .when(can_import, |this| {
                this.on_action(cx.listener(|this, _: &Import, window, cx| {
                    if let Some(table) = this.table().cloned() {
                        table.update(cx, |table, cx| table.import(window, cx));
                    }
                }))
            })
            .child(self.render_title_bar(cx))
            .child(div().flex_1().min_h_0().child(self.render_content(cx)))
            .when(is_protected, |this| {
                this.child(
                    div()
                        .absolute()
                        .top_0()
                        .left_0()
                        .right_0()
                        .h(px(PROTECTED_LINE))
                        .bg(protected_color(cx)),
                )
            })
            .child(
                div()
                    .absolute()
                    .inset_2()
                    .invisible()
                    .rounded(cx.theme().radius_lg)
                    .border_2()
                    .border_color(accent)
                    .bg(accent.opacity(0.12))
                    .group_drag_over::<ExternalPaths>(DROP_GROUP, |style| style.visible()),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_question_before_a_deletion_names_the_lost_work() {
        let (title, text) = describe_deletion("Shop", None);
        assert_eq!(title, "Delete the connection Shop");
        assert!(text.starts_with("Yorozu forgets the settings"));
        let work = "A transaction is open. The server discards its changes.";
        let (title, text) = describe_deletion("Shop", Some(work.to_owned()));
        assert_eq!(title, "Delete the connection Shop and discard the changes?");
        assert!(text.starts_with(work), "{text}");
    }
}
