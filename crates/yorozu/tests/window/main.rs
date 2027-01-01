//! Operates the window like a user, with the databases of an invented shop.

#[path = "../../examples/screenshots/demo.rs"]
mod demo;

mod changes;
mod compare;
mod connections;
mod console;
mod data_editor;
mod data_tree;
mod dialogs;
mod documents;
mod fields;
mod files;
mod focus;
mod graph;
mod held_keys;
mod keys;
mod menu;
mod menu_keys;
mod narrow;
mod quit;
mod review;
mod selection;
mod settings;
mod sidebar;
mod sql;
mod stage;
mod stores;
mod structure;
mod voiceover;

use std::{sync::Arc, time::Duration};

use gpui_kit::{
    AnyWindowHandle, App, AppContext as _, Context, ElementId, Entity, KeyDownEvent, Keystroke,
    PlatformInput, TestAppContext, VisualTestContext, Window,
    base::Root,
    component::{WindowExt as _, input::AnyInputState},
    test::{TestEventExt as _, TestWindowExt as _},
};
use tempfile::TempDir;
use yorozu::{
    actions,
    secrets::{Memory, Secrets},
    settings::{Settings, Values},
    store::Store,
    theme,
    ui::{Shell, repeats::HeldKey, sql::SqlTab, table::TableTab},
};
use yorozu_core::{Control, Event, Statement, TableName, Value};

/// Longer than every delay of the window.
const DELAY: Duration = Duration::from_secs(1);
/// More than the controls of every tab.
const FOCUS_LIMIT: usize = 80;

/// The window, and the folder with the databases.
struct Desk<'a> {
    cx: &'a mut TestAppContext,
    window: AnyWindowHandle,
    shell: Entity<Shell>,
    secrets: Arc<Memory>,
    folder: TempDir,
}

impl<'a> Desk<'a> {
    fn new(cx: &'a mut TestAppContext) -> Self {
        let folder = tempfile::tempdir().unwrap();
        let store = demo::create(folder.path()).unwrap();
        Self::with_store(store, folder, cx)
    }

    fn with_store(store: Store, folder: TempDir, cx: &'a mut TestAppContext) -> Self {
        // The databases have threads of their own.
        cx.executor().allow_parking();
        let secrets = Arc::new(Memory::default());
        let mut shell = None;
        cx.update(|cx| {
            gpui_kit::init(cx);
            theme::init(cx);
            Settings::temporary(Values::default(), cx);
            actions::init(cx);
        });
        let window = cx.add_window(|window, cx| {
            let view = cx.new(|cx| Shell::new(store, secrets.clone(), window, cx));
            shell = Some(view.clone());
            Root::new(view, window, cx)
        });
        let mut desk = Self {
            window: window.into(),
            shell: shell.unwrap(),
            secrets,
            folder,
            cx,
        };
        desk.act(|_, _| {});
        desk
    }

    /// Draws the window, performs a step, and waits for its results.
    fn act<R>(&mut self, act: impl FnOnce(&mut Window, &mut App) -> R) -> R {
        let result = self.begin(act);
        self.finish();
        result
    }

    /// Draws the window, and performs a step without its results. The databases answer
    /// after [`Self::finish`], so a test can check the window while it waits.
    fn begin<R>(&mut self, act: impl FnOnce(&mut Window, &mut App) -> R) -> R {
        self.cx
            .update_window(self.window, |_, window, cx| {
                window.render_frame(cx);
                act(window, cx)
            })
            .unwrap()
    }

    /// Waits for the answers of the databases and for the delays of the window.
    fn finish(&mut self) {
        self.cx.run_until_parked();
        self.cx.executor().advance_clock(DELAY);
        self.cx.run_until_parked();
    }

    /// Presses keys one after another. Spaces separate the keys.
    fn press(&mut self, keys: &str) {
        for key in keys.split(' ') {
            self.act(|window, cx| window.press(key, cx));
        }
    }

    fn write(&mut self, text: &str) {
        self.act(|window, cx| window.input(text, cx));
    }

    /// Moves the keyboard focus with Tab until an element has it.
    fn focus_on(&mut self, id: impl Into<ElementId>) {
        let id = format!("{:?}", id.into());
        for _ in 0..FOCUS_LIMIT {
            if self.focused_element().as_deref() == Some(&id) {
                return;
            }
            self.press("tab");
        }
        panic!("the key Tab does not reach {id}");
    }

    /// Returns the identifier of the element with the keyboard focus.
    fn focused_element(&mut self) -> Option<String> {
        let tree = self.accessibility_tree();
        let focus = tree["gpui_focus"].as_str()?;
        Some(tree["nodes"][focus]["element_id"].as_str()?.to_owned())
    }

    /// Repeats a key like macOS while the user holds it, and releases it.
    fn repeat(&mut self, key: &'static str) {
        self.cx.update(|cx| cx.set_global(HeldKey(|| true)));
        let keystroke = Keystroke::parse(key).unwrap().with_simulated_ime();
        // macOS writes no text while the user holds the Command key.
        let types = !keystroke.modifiers.platform;
        let character = keystroke.key_char.clone().filter(|_| types);
        for _ in 0..3 {
            let event = KeyDownEvent {
                keystroke: keystroke.clone(),
                is_held: true,
                prefer_character_input: false,
            };
            let character = character.clone();
            self.act(|window, cx| {
                let result = window.dispatch_event(PlatformInput::KeyDown(event), cx);
                // macOS writes the character if no part of the window uses the key.
                if let Some(character) = character.filter(|_| result.propagate) {
                    window.input(&character, cx);
                }
            });
        }
        self.cx.update(|cx| cx.set_global(HeldKey(|| false)));
        self.act(|window, cx| window.key_up(key, cx));
    }

    /// Presses a key, and holds it.
    fn hold(&mut self, key: &'static str) {
        self.act(|window, cx| window.key_down(key, false, cx));
        self.repeat(key);
    }

    /// Returns the text of the field with the keyboard focus.
    fn focused_text(&mut self) -> Option<String> {
        self.act(|window, cx| {
            let text = match window.focused_input(cx)? {
                AnyInputState::Input(state) => state.read(cx).value(),
                AnyInputState::Textarea(state) => state.read(cx).value(),
                AnyInputState::Editor(state) => state.read(cx).value(),
                AnyInputState::Otp(state) => state.read(cx).value().clone(),
            };
            Some(text.to_string())
        })
    }

    fn has_dialog(&mut self) -> bool {
        self.act(|window, cx| window.has_active_dialog(cx))
    }

    fn click(&mut self, id: impl Into<ElementId>) {
        self.act(|window, cx| window.click(id, cx));
    }

    /// Returns the name of an element for VoiceOver.
    fn label(&mut self, id: impl Into<ElementId>) -> Option<String> {
        let id = id.into();
        self.act(|window, _| {
            let element = window.try_find(id)?;
            element.label().map(ToString::to_string)
        })
    }

    fn has(&mut self, id: &'static str) -> bool {
        self.act(|window, _| window.try_find(id).is_some())
    }

    /// Returns the tree that VoiceOver reads.
    fn accessibility_tree(&mut self) -> serde_json::Value {
        VisualTestContext::from_window(self.window, self.cx).simulate_accessibility_activation();
        let tree = self.act(|window, _| window.debug_a11y_tree_json().unwrap());
        serde_json::from_str(&tree).unwrap()
    }

    /// Returns the text of an important state. The component `Alert` keeps its text only for
    /// VoiceOver, so a test cannot find it by its identifier.
    fn alert(&mut self, id: &'static str) -> Option<String> {
        let id = format!("{:?}", ElementId::from(id));
        let tree = self.accessibility_tree();
        let nodes = &tree["nodes"];
        let is_alert = |node: &&serde_json::Value| {
            node["element_id"] == id.as_str() && node["aria"]["role"] == "Alert"
        };
        let alert = nodes.as_object()?.values().find(is_alert)?;
        let text = alert["children"][0].as_str()?;
        Some(nodes[text]["aria"]["value"].as_str()?.to_owned())
    }

    /// Clicks a choice of a bar.
    fn select_tab(&mut self, bar: impl Into<ElementId>, index: usize) {
        self.act(|window, cx| window.within(bar).click(index, cx));
    }

    /// Clicks a value of a choice in a dialog.
    fn select_value(&mut self, choice: &'static str, index: usize) {
        self.act(|window, cx| window.within(choice).click(index, cx));
    }

    /// Clicks the control in a header that changes the order of the rows.
    fn click_sort(&mut self, column: usize) {
        self.act(|window, cx| window.click(("icon-sort", column), cx));
    }

    fn shell(&mut self, act: impl FnOnce(&mut Shell, &mut Window, &mut Context<Shell>)) {
        let shell = self.shell.clone();
        self.act(|window, cx| shell.update(cx, |shell, cx| act(shell, window, cx)));
    }

    fn open(&mut self, connection: &str, table: &str) {
        let id = connection.to_owned().into();
        self.shell(|shell, window, cx| shell.connect(&id, window, cx));
        let table = TableName {
            schema: "main".to_owned(),
            name: table.to_owned(),
        };
        self.shell(|shell, window, cx| shell.open_table(&id, &table, window, cx));
    }

    /// Opens an SQL editor with a text.
    fn open_sql(&mut self, connection: &str, sql: &'static str) -> Entity<SqlTab> {
        let id = gpui_kit::SharedString::from(connection.to_owned());
        self.shell(|shell, window, cx| shell.connect(&id, window, cx));
        self.shell(|shell, window, cx| shell.open_sql(Some(id), sql, window, cx));
        self.cx
            .update(|cx| self.shell.read(cx).sql().cloned())
            .expect("the tab shows an editor")
    }

    /// Returns the messages, and the number of rows in every result.
    fn answers(&mut self, sql: &Entity<SqlTab>) -> (Vec<String>, Vec<usize>) {
        self.cx.update(|cx| {
            let sql = sql.read(cx);
            let messages = sql.messages().map(ToString::to_string).collect();
            let grids = sql.grids().map(|grid| grid.read(cx).rows(cx).len());
            (messages, grids.collect())
        })
    }

    fn table(&mut self) -> Entity<TableTab> {
        self.cx
            .update(|cx| self.shell.read(cx).table().cloned())
            .expect("the tab shows a table")
    }

    fn select(&mut self, row: usize, column: usize) {
        let table = self.table();
        self.act(|_, cx| {
            let grid = table.read(cx).grid().clone();
            grid.update(cx, |grid, cx| grid.select(row, column, cx));
        });
    }

    /// Edits a cell like a user, and accepts the value.
    fn edit(&mut self, row: usize, column: usize, value: &str) {
        self.select(row, column);
        self.press("enter");
        self.press("cmd-a");
        self.write(value);
        self.press("enter");
    }

    /// Returns a cell of the grid.
    fn cell(&mut self, row: usize, column: usize) -> Value {
        let table = self.table();
        self.cx.update(|cx| {
            let rows = table.read(cx).grid().read(cx).rows(cx);
            rows[row].values[column].clone()
        })
    }

    /// Returns the cell whose value the open field changes.
    fn field(&mut self) -> Option<(usize, usize)> {
        let table = self.table();
        self.cx.update(|cx| table.read(cx).editing_cell())
    }

    /// Returns the statements for the changes of the table.
    fn statements(&mut self) -> Vec<String> {
        let table = self.table();
        self.cx.update(|cx| table.read(cx).statements())
    }

    fn unfinished_work(&mut self) -> Option<String> {
        let table = self.table();
        self.cx.update(|cx| table.read(cx).unfinished_work(cx))
    }

    /// Runs a statement without the window, and returns its first value.
    fn stored(&mut self, connection: &str, sql: &str) -> Value {
        let connection = self.cx.update(|cx| {
            let connections = self.shell.read(cx).connections().read(cx);
            connections.open(connection).unwrap().connection.clone()
        });
        let mut value = Value::Null;
        connection
            .main()
            .run(
                &Statement::write(sql),
                1,
                &Control::default(),
                &mut |event| {
                    if let Event::Rows(rows) = event {
                        value = rows[0][0].clone();
                    }
                },
            )
            .unwrap();
        value
    }

    /// Returns the name of the table and the values of its first column.
    fn rows(&mut self) -> (String, Vec<Value>) {
        let table = self.table();
        self.cx.update(|cx| {
            let table = table.read(cx);
            let rows = table.grid().read(cx).rows(cx);
            let values = rows.iter().map(|row| row.values[0].clone()).collect();
            (table.table().name.clone(), values)
        })
    }
}

fn text(value: &str) -> Value {
    Value::Text(value.to_owned())
}

fn integers(values: &[Value]) -> Vec<i128> {
    values
        .iter()
        .map(|value| match value {
            Value::Integer(number) => *number,
            other => panic!("{other:?} is not an integer"),
        })
        .collect()
}

#[gpui_kit::test]
fn the_trail_goes_along_the_references_and_back(cx: &mut TestAppContext) {
    let mut desk = Desk::new(cx);
    desk.open("production", "customers");
    assert_eq!(desk.rows().1.len(), 60);

    desk.select(41, 1);
    let table = desk.table();
    desk.act(|window, cx| {
        table.update(cx, |table, cx| table.follow_referrer("orders", window, cx));
    });
    let (name, orders) = desk.rows();
    assert_eq!(name, "orders");
    assert_eq!(integers(&orders), [1_007, 1_102, 1_185]);

    // The second column refers to the customer.
    desk.select(1, 1);
    desk.press("cmd-down");
    let (name, customers) = desk.rows();
    assert_eq!(name, "customers");
    assert_eq!(integers(&customers), [42]);

    desk.press("cmd-up");
    desk.press("cmd-up");
    assert_eq!(desk.rows().1.len(), 60);
    let table = desk.table();
    let selected = desk
        .cx
        .update(|cx| table.read(cx).grid().read(cx).selected_cell(cx));
    assert_eq!(selected.map(|(row, _)| row), Some(41));
}

#[gpui_kit::test]
fn the_end_of_the_rows_loads_the_next_page(cx: &mut TestAppContext) {
    let mut desk = Desk::new(cx);
    desk.cx
        .update(|cx| Settings::update(cx, |values| values.page_size = 200));
    desk.open("production", "orders");
    let count = desk.rows().1.len();
    desk.select(count - 1, 0);
    desk.act(|_, _| {});
    assert!(desk.rows().1.len() > count, "the grid has {count} rows");
}

#[gpui_kit::test]
fn the_next_page_does_not_stop_the_count(cx: &mut TestAppContext) {
    let mut desk = Desk::new(cx);
    desk.cx
        .update(|cx| Settings::update(cx, |values| values.page_size = 200));
    desk.open("production", "orders");
    let count = desk.rows().1.len();
    let table = desk.table();
    desk.act(|window, cx| {
        window.click("count", cx);
        let grid = table.read(cx).grid().clone();
        grid.update(cx, |grid, cx| grid.select(count - 1, 0, cx));
        window.render_frame(cx);
    });
    assert!(desk.rows().1.len() > count, "the grid has {count} rows");
    // The result replaces the button.
    let button = desk.act(|window, _| window.try_find("count").is_some());
    assert!(!button, "the footer shows no result");
}

#[gpui_kit::test]
fn a_protected_connection_needs_its_name_for_changes(cx: &mut TestAppContext) {
    let mut desk = Desk::new(cx);
    desk.open("production", "products");
    let allows = |desk: &mut Desk<'_>| {
        desk.cx.update(|cx| {
            let connections = desk.shell.read(cx).connections().read(cx);
            let open = connections.open("production").unwrap();
            open.connection.allows_changes()
        })
    };
    desk.click("protection");
    desk.write("Shop staging");
    desk.press("enter");
    assert!(!allows(&mut desk));
    desk.press("cmd-a");
    desk.write("Shop production");
    desk.press("enter");
    assert!(allows(&mut desk));
    // The time ends.
    desk.cx
        .executor()
        .advance_clock(Duration::from_secs(16 * 60));
    desk.cx.run_until_parked();
    assert!(!allows(&mut desk));
}

#[gpui_kit::test]
fn a_url_fills_the_fields_and_the_file_has_no_password(cx: &mut TestAppContext) {
    let mut desk = Desk::new(cx);
    desk.press("cmd-n");
    desk.write("mysql://leo:se%40cret@db.example.com:3307/shop");
    desk.press("enter");
    let saved = desk.cx.update(|cx| {
        let connections = desk.shell.read(cx).connections().read(cx);
        connections.entries().last().unwrap().saved.clone()
    });
    assert_eq!(saved.name, "shop on db.example.com");
    assert_eq!(saved.address(), "leo@db.example.com:3307");
    assert_eq!(
        desk.secrets.read(&saved.id).unwrap().as_deref(),
        Some("se@cret")
    );
    let file = desk.folder.path().join("settings/connections.json");
    let text = std::fs::read_to_string(file).unwrap();
    assert!(text.contains("db.example.com"));
    assert!(!text.contains("cret"));
}

#[gpui_kit::test]
fn a_file_opens_once(cx: &mut TestAppContext) {
    let folder = tempfile::tempdir().unwrap();
    let file = folder.path().join("small.db");
    demo::create_shop(&file, false).unwrap();
    let mut desk = Desk::with_store(Store::temporary(), folder, cx);
    for _ in 0..2 {
        desk.shell(|shell, window, cx| shell.open_file(&file, window, cx));
    }
    let names: Vec<String> = desk.cx.update(|cx| {
        let connections = desk.shell.read(cx).connections().read(cx);
        let entries = connections.entries().iter();
        entries.map(|entry| entry.saved.name.to_string()).collect()
    });
    assert_eq!(names, ["small"]);
}

#[gpui_kit::test]
fn tables_close_with_their_connection(cx: &mut TestAppContext) {
    let mut desk = Desk::new(cx);
    desk.open("production", "orders");
    desk.open("staging", "orders");
    desk.press("cmd-1");
    let connections = desk
        .cx
        .update(|cx| desk.shell.read(cx).connections().clone());
    desk.act(|_, cx| connections.update(cx, |all, cx| all.disconnect("production", cx)));
    let table = desk.table();
    let id = desk.cx.update(|cx| table.read(cx).connection().clone());
    assert_eq!(id, "staging");
    desk.press("cmd-w");
    assert!(desk.cx.update(|cx| desk.shell.read(cx).table().is_none()));
}
