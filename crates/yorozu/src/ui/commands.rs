//! The palette with the tables, the connections, and the commands.

use gpui_kit::{Context, Window};
use yorozu_core::RelationKind;

use super::{
    Shell,
    palette::{self, Entry},
    sidebar::{place_group, place_icon, place_name},
};
use crate::{
    actions::{
        About, AddConnection, Export, LargerText, NewComparison, NewEditor, OpenFile, Refresh,
        ResetTextSize, ShowHistory, ShowSettings, SmallerText, ToggleInspector, ToggleProtection,
        ToggleSidebar,
    },
    assets::IconName,
    model::State,
};

/// The number of statements among the tables and the commands.
const RECENT_STATEMENTS: usize = 20;

impl Shell {
    /// Shows everything that the user can open or run.
    pub(super) fn show_commands(&self, window: &mut Window, cx: &mut Context<Self>) {
        let entries = [
            self.names(cx),
            self.place_entries(cx),
            self.connection_entries(cx),
            self.reading_entries(cx),
            self.commands(),
            self.history_entries(RECENT_STATEMENTS, cx),
        ]
        .concat();
        palette::open(
            "Search names, connections, and commands",
            entries,
            window,
            cx,
        );
    }

    /// Returns the tables and the views of all open connections.
    fn names(&self, cx: &Context<Self>) -> Vec<Entry> {
        let shell = cx.weak_entity();
        let connections = self.connections().read(cx);
        let mut entries = Vec::new();
        for entry in connections.entries() {
            let id = &entry.saved.id;
            let schemas = entry.open().map(|open| &*open.schemas).unwrap_or_default();
            for schema in schemas.iter().filter(|schema| !schema.schema.is_system) {
                let Some(content) = &schema.content else {
                    continue;
                };
                for relation in &content.relations {
                    let (group, icon) = match relation.kind {
                        RelationKind::Table => ("Tables", IconName::Table2),
                        _ => ("Views", IconName::Eye),
                    };
                    let (shell, id) = (shell.clone(), id.clone());
                    let table = relation.name.clone();
                    let detail = format!("{}, {}", entry.saved.name, table.schema);
                    let run = move |window: &mut Window, cx: &mut gpui_kit::App| {
                        let _ = shell.update(cx, |shell, cx| {
                            shell.open_table(&id, &table, window, cx);
                        });
                    };
                    let name = relation.name.name.clone();
                    entries.push(Entry::call(group, icon, name, run).detail(detail));
                }
                for routine in &content.routines {
                    let (shell, id, routine) = (shell.clone(), id.clone(), routine.clone());
                    let detail = format!("{}, {}", entry.saved.name, routine.schema);
                    let name = format!("{}({})", routine.name, routine.arguments);
                    let run = move |window: &mut Window, cx: &mut gpui_kit::App| {
                        let _ = shell.update(cx, |shell, cx| {
                            shell.open_routine(&id, &routine, window, cx);
                        });
                    };
                    entries.push(
                        Entry::call("Functions", IconName::SquareFunction, name, run)
                            .detail(detail),
                    );
                }
            }
        }
        entries
    }

    /// Returns the places of all open databases without SQL.
    fn place_entries(&self, cx: &Context<Self>) -> Vec<Entry> {
        let shell = cx.weak_entity();
        let connections = self.connections().read(cx);
        let places = connections.entries().iter().flat_map(|entry| {
            let places = entry.store().map(|open| open.contents());
            places
                .unwrap_or_default()
                .into_iter()
                .map(move |place| (entry, &place.place))
        });
        places
            .map(|(entry, place)| {
                let detail = match place.path.as_slice() {
                    [database, _, ..] => format!("{}, {database}", entry.saved.name),
                    _ => entry.saved.name.to_string(),
                };
                let (shell, id) = (shell.clone(), entry.saved.id.clone());
                let (name, icon) = (place_name(place), place_icon(place.kind));
                let place = place.clone();
                let group = place_group(place.kind);
                let run = move |window: &mut Window, cx: &mut gpui_kit::App| {
                    let _ = shell.update(cx, |shell, cx| {
                        shell.open_place(&id, &place, window, cx);
                    });
                };
                Entry::call(group, icon, name, run).detail(detail)
            })
            .collect()
    }

    fn connection_entries(&self, cx: &Context<Self>) -> Vec<Entry> {
        let shell = cx.weak_entity();
        let connections = self.connections().read(cx);
        let current = self.current_connection(cx).map(|entry| &entry.saved.id);
        connections
            .entries()
            .iter()
            .map(|entry| {
                let id = entry.saved.id.clone();
                let is_closed = matches!(entry.state, State::Closed);
                let verb = if is_closed {
                    "Connect to"
                } else {
                    "Disconnect"
                };
                let icon = if is_closed {
                    IconName::Plug
                } else {
                    IconName::Unplug
                };
                let is_current = current == Some(&id);
                let shell = shell.clone();
                Entry::call(
                    "Connections",
                    icon,
                    format!("{verb} {}", entry.saved.name),
                    move |window, cx| {
                        let _ = shell.update(cx, |shell, cx| {
                            if is_closed {
                                shell.connect(&id, window, cx);
                            } else {
                                shell.disconnect(&id, window, cx);
                            }
                        });
                    },
                )
                .detail(entry.saved.address())
                .checked(is_current)
            })
            .collect()
    }

    /// Returns the command that reads the names again for each open connection.
    fn reading_entries(&self, cx: &Context<Self>) -> Vec<Entry> {
        let shell = cx.weak_entity();
        let entries = self.connections().read(cx).entries().iter();
        entries
            .filter(|entry| entry.is_open())
            .map(|entry| {
                let (shell, id) = (shell.clone(), entry.saved.id.clone());
                let label = format!("Read the names again in {}", entry.saved.name);
                let run = move |_: &mut Window, cx: &mut gpui_kit::App| {
                    let _ = shell.update(cx, |shell, cx| shell.read_names(&id, cx));
                };
                Entry::call("Connections", IconName::RefreshCw, label, run)
                    .detail(entry.saved.address())
            })
            .collect()
    }

    /// Returns the commands that work now.
    fn commands(&self) -> Vec<Entry> {
        let tab = "Tab";
        let of_tab = [
            Entry::action(tab, IconName::RefreshCw, "Refresh", Refresh),
            Entry::action(tab, IconName::Download, "Export the rows…", Export),
            Entry::action(
                tab,
                IconName::LockOpen,
                "Protect or allow changes…",
                ToggleProtection,
            ),
            Entry::action(
                tab,
                IconName::PanelRight,
                "Show or hide the row details",
                ToggleInspector,
            ),
        ];
        let app = "Yorozu";
        let of_app = [
            Entry::action(app, IconName::FileCode, "New editor", NewEditor),
            Entry::action(
                app,
                IconName::GitCompareArrows,
                "New comparison",
                NewComparison,
            ),
            Entry::action(app, IconName::RotateCcwClock, "SQL history…", ShowHistory),
            Entry::action(app, IconName::Plus, "Add a connection…", AddConnection),
            Entry::action(app, IconName::Database, "Open a SQLite file…", OpenFile),
            Entry::action(
                app,
                IconName::PanelLeft,
                "Show or hide the sidebar",
                ToggleSidebar,
            ),
            Entry::action(app, IconName::Settings, "Settings…", ShowSettings),
            Entry::action(app, IconName::ArrowUp, "Larger text", LargerText),
            Entry::action(app, IconName::ArrowDown, "Smaller text", SmallerText),
            Entry::action(app, IconName::Undo2, "Original text size", ResetTextSize),
            Entry::action(app, IconName::Database, "About Yorozu", About),
        ];
        let of_tab = if self.tab().is_some() {
            of_tab.to_vec()
        } else {
            Vec::new()
        };
        [of_tab, of_app.to_vec()].concat()
    }
}
