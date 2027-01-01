//! The names in the sidebar after a command or another user changed them.

use std::sync::{Mutex, MutexGuard, PoisonError};

use yorozu::model::Connections;
use yorozu_core::{
    Backend, Console, DataStore, Error, Place, PlaceEntry, PlaceKind, ServerInfo, Structure,
};

use super::*;
use crate::demo::stores::{ARCHIVE, CATALOG, DocumentServer, Request, TIMELINE, TimelineServer};

/// The position of "Read the names again" in the menu of a connection.
const READ_AGAIN: usize = 3;
const COUPONS: &str = "Table coupons";

type Databases = Vec<(&'static str, Vec<&'static str>)>;

/// A MongoDB server whose databases and collections a test selects. The address of the
/// connection contains no database.
#[derive(Clone, Debug)]
struct NamedServer {
    console: DocumentServer,
    content: Arc<Mutex<Content>>,
}

#[derive(Debug)]
struct Content {
    databases: Databases,
    /// How often the app read the names of the databases.
    readings: usize,
}

impl NamedServer {
    fn new(databases: Databases) -> Self {
        let content = Content {
            databases,
            readings: 0,
        };
        Self {
            console: DocumentServer::new(),
            content: Arc::new(Mutex::new(content)),
        }
    }

    fn content(&self) -> MutexGuard<'_, Content> {
        self.content.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn readings(&self) -> usize {
        self.content().readings
    }

    fn replace(&self, databases: Databases) {
        self.content().databases = databases;
    }
}

impl Backend for NamedServer {
    fn info(&self) -> ServerInfo {
        ServerInfo {
            database: None,
            ..self.console.info()
        }
    }

    fn places(&self, parent: Option<&Place>, _: &Control) -> Result<Vec<PlaceEntry>, Error> {
        let mut content = self.content();
        let entry = |place: Place| PlaceEntry {
            is_system: place.name() == "admin",
            place,
            count: None,
        };
        let Some(parent) = parent else {
            content.readings += 1;
            let names = content.databases.iter().map(|(name, _)| *name);
            let places = names.map(|name| Place::new(PlaceKind::Database, [name]));
            return Ok(places.map(entry).collect());
        };
        let databases = content.databases.iter();
        let names = databases.filter(|(name, _)| *name == parent.name());
        let places = names.flat_map(|(database, names)| {
            let places = names.iter();
            places.map(|name| Place::new(PlaceKind::Collection, [*database, *name]))
        });
        Ok(places.map(entry).collect())
    }

    fn structure(&self, place: &Place, control: &Control) -> Result<Structure, Error> {
        self.console.structure(place, control)
    }

    fn console(&self) -> &dyn Console {
        self.console.console()
    }
}

impl Desk<'_> {
    /// Performs an operation of the connections without its results.
    fn begin_on_connections(
        &mut self,
        act: impl FnOnce(&mut Connections, &mut Context<Connections>),
    ) {
        let shell = self.shell.clone();
        self.begin(|_, cx| {
            let connections = shell.read(cx).connections().clone();
            connections.update(cx, act);
        });
    }

    fn open_named(&mut self, server: &NamedServer) {
        let backend = Box::new(server.clone());
        self.begin_on_connections(|all, cx| {
            let profile = all.entry(CATALOG).unwrap().saved.profile.clone();
            let store = DataStore::with_backend(profile, backend).unwrap();
            all.show_store(CATALOG, store, cx);
        });
        self.finish();
    }

    /// Returns the rows below the connection to the named server.
    fn named_rows(&mut self) -> Vec<String> {
        self.rows_of("Shop catalog, connected")
    }

    fn rows_of(&mut self, connection: &str) -> Vec<String> {
        let rows = self.sidebar_rows().into_iter();
        let rows = rows.skip_while(|row| row != connection).skip(1);
        rows.take_while(|row| !row.ends_with("connected")).collect()
    }

    /// Clicks the first row with the name.
    fn click_named_row(&mut self, name: &str) {
        let position = self.sidebar_rows().iter().position(|row| row == name);
        self.click_row(position.unwrap_or_else(|| panic!("no row has the name {name}")));
    }

    /// Selects the command in the menu of a connection.
    fn read_names_again(&mut self, connection: &str) {
        let rows = self.sidebar_rows();
        let position = rows.iter().position(|row| row == connection).unwrap();
        self.act(|window, cx| window.within("connections").right_click(position, cx));
        for _ in 0..READ_AGAIN {
            self.press("down");
        }
        self.press("enter");
    }

    fn has_row(&mut self, name: &str) -> bool {
        self.sidebar_rows().iter().any(|row| row == name)
    }

    /// Runs all statements in a new editor for the staging database.
    fn run_sql(&mut self, sql: &'static str) -> Entity<SqlTab> {
        let tab = self.open_sql("staging", sql);
        self.press("shift-cmd-enter");
        tab
    }

    /// Creates a table without the editor, like another user.
    fn create_elsewhere(&mut self) {
        self.stored("staging", "CREATE TABLE coupons (id INTEGER)");
    }
}

#[gpui_kit::test]
fn a_table_appears_and_disappears_after_its_statement(cx: &mut TestAppContext) {
    let mut desk = Desk::new(cx);
    desk.run_sql("CREATE TABLE coupons (id INTEGER)");
    assert!(desk.has_row(COUPONS));
    desk.run_sql("ALTER TABLE coupons RENAME TO vouchers");
    assert!(!desk.has_row(COUPONS));
    assert!(desk.has_row("Table vouchers"));
    desk.run_sql("DROP TABLE vouchers");
    desk.click("run-anyway");
    assert!(!desk.has_row("Table vouchers"));
}

#[gpui_kit::test]
fn only_a_change_of_the_structure_reads_the_names_again(cx: &mut TestAppContext) {
    let mut desk = Desk::new(cx);
    desk.connect("staging");
    desk.create_elsewhere();
    desk.run_sql("INSERT INTO search_terms VALUES ('drop', 1); SELECT 'CREATE TABLE a (b INT)'");
    assert!(!desk.has_row(COUPONS));
    // The statement fails, so it changed nothing.
    desk.run_sql("CREATE TABLE orders (id INTEGER)");
    assert!(!desk.has_row(COUPONS));
    desk.run_sql("CREATE INDEX orders_status ON orders (status)");
    assert!(desk.has_row(COUPONS));
}

#[gpui_kit::test]
fn a_failure_after_a_new_table_reads_the_names(cx: &mut TestAppContext) {
    let mut desk = Desk::new(cx);
    let sql = desk.run_sql("CREATE TABLE coupons (id INTEGER); SELECT nothing");
    assert!(desk.answers(&sql).0[1].contains("nothing"));
    assert!(desk.has_row(COUPONS));
}

#[gpui_kit::test]
fn the_end_of_a_transaction_reads_the_names(cx: &mut TestAppContext) {
    let mut desk = Desk::new(cx);
    desk.run_sql("BEGIN; CREATE TABLE coupons (id INTEGER)");
    assert!(!desk.has_row(COUPONS));
    desk.click("commit");
    assert!(desk.has_row(COUPONS));

    let sql = desk.run_sql("BEGIN; CREATE TABLE vouchers (id INTEGER)");
    desk.act(|window, cx| {
        let editor = sql.read(cx).editor().clone();
        editor.update(cx, |editor, cx| editor.replace_all("COMMIT", window, cx));
    });
    assert!(!desk.has_row("Table vouchers"));
    desk.press("shift-cmd-enter");
    assert!(desk.has_row("Table vouchers"));
}

impl Desk<'_> {
    /// Opens a transaction that renames a table. Another tab then creates a table. The table is
    /// temporary, because SQLite accepts only one transaction with changes. The table of another
    /// user tells whether the app read the names.
    fn change_names_in_two_tabs(&mut self) -> Entity<SqlTab> {
        self.connect("staging");
        self.create_elsewhere();
        let first = self.run_sql("BEGIN; ALTER TABLE search_terms RENAME TO words");
        self.run_sql("CREATE TEMP TABLE notes (id INTEGER)");
        assert!(!self.has_row(COUPONS));
        first
    }

    /// Shows the first tab, which has the open transaction.
    fn show_transaction(&mut self) {
        self.press("cmd-1");
        assert!(self.has("commit"));
    }

    /// Checks that no later run reads the names without a reason.
    fn finishes_the_reading(&mut self) {
        assert!(self.has_row(COUPONS));
        self.stored("staging", "CREATE TABLE vouchers (id INTEGER)");
        self.run_sql("SELECT 1");
        assert!(!self.has_row("Table vouchers"));
    }
}

#[gpui_kit::test]
fn the_names_wait_for_the_transaction_of_another_tab(cx: &mut TestAppContext) {
    for (button, name) in [
        ("commit", "Table words"),
        ("roll-back", "Table search_terms"),
    ] {
        let mut desk = Desk::new(cx);
        desk.change_names_in_two_tabs();
        // A statement that changes no name does not read the names either.
        desk.run_sql("SELECT 1");
        assert!(!desk.has_row(COUPONS));
        desk.show_transaction();
        desk.click(button);
        assert!(desk.has_row(name));
        desk.finishes_the_reading();
    }
}

#[gpui_kit::test]
fn the_names_wait_for_the_end_of_a_tab_with_a_transaction(cx: &mut TestAppContext) {
    for is_running in [false, true] {
        let mut desk = Desk::new(cx);
        drop(desk.change_names_in_two_tabs());
        desk.show_transaction();
        if is_running {
            desk.begin(|window, cx| window.press("cmd-enter", cx));
        }
        desk.begin(|window, cx| window.press("cmd-w", cx));
        desk.begin(|window, cx| window.click("perform", cx));
        desk.finish();
        assert!(!desk.has("commit"));
        assert!(desk.has_row("Table search_terms"));
        desk.finishes_the_reading();
    }
}

#[gpui_kit::test]
fn the_menu_does_not_wait_for_a_transaction(cx: &mut TestAppContext) {
    let mut desk = Desk::new(cx);
    desk.change_names_in_two_tabs();
    desk.read_names_again("Shop staging, connected");
    assert!(desk.has_row(COUPONS));
    desk.show_transaction();
    desk.click("commit");
    assert!(desk.has_row("Table words"));
}

#[gpui_kit::test]
fn the_menu_reads_the_names_again(cx: &mut TestAppContext) {
    let mut desk = Desk::new(cx);
    desk.connect("staging");
    desk.create_elsewhere();
    assert!(!desk.has_row(COUPONS));
    desk.read_names_again("Shop staging, connected");
    assert!(desk.has_row(COUPONS));
    assert_eq!(desk.tabs(), 0);
}

#[gpui_kit::test]
fn the_list_of_commands_reads_the_names_again(cx: &mut TestAppContext) {
    let mut desk = Desk::new(cx);
    desk.connect("staging");
    desk.create_elsewhere();
    desk.press("cmd-k");
    desk.write("read the names again");
    desk.press("enter");
    assert!(desk.has_row(COUPONS));
}

#[gpui_kit::test]
fn the_filter_and_the_selection_stay(cx: &mut TestAppContext) {
    let mut desk = Desk::new(cx);
    desk.connect("staging");
    desk.press("alt-cmd-f");
    desk.write("ORDER");
    desk.press("enter");
    desk.press("down");
    let (rows, selected) = (desk.sidebar_rows(), desk.selected_row());
    assert!(selected.is_some());
    desk.stored("staging", "CREATE TABLE an_order (id INTEGER)");
    desk.create_elsewhere();
    desk.begin_on_connections(|all, cx| all.refresh("staging", cx));
    desk.finish();
    assert!(desk.has_row("Table an_order"));
    assert!(!desk.has_row(COUPONS));
    assert_eq!(desk.sidebar_rows().len(), rows.len() + 1);
    assert_eq!(desk.selected_row(), selected);
}

#[gpui_kit::test]
fn an_answer_after_the_end_of_a_connection_changes_nothing(cx: &mut TestAppContext) {
    let mut desk = Desk::new(cx);
    desk.connect("staging");
    desk.begin_on_connections(|all, cx| {
        all.refresh("staging", cx);
        all.disconnect("staging", cx);
    });
    desk.finish();
    assert_eq!(desk.state("staging"), "closed");

    let old = NamedServer::new(vec![("old", vec!["a"])]);
    let new = NamedServer::new(vec![("new", vec!["b"])]);
    desk.open_named(&old);
    desk.begin_on_connections(|all, cx| {
        all.refresh(CATALOG, cx);
        all.disconnect(CATALOG, cx);
    });
    desk.open_named(&new);
    assert_eq!(desk.named_rows(), ["Collection b"]);
}

#[gpui_kit::test]
fn a_change_in_a_console_reads_the_names_once(cx: &mut TestAppContext) {
    let mut desk = Desk::new(cx);
    let server = NamedServer::new(vec![("shop", vec!["orders"])]);
    desk.open_named(&server);
    server.replace(vec![("shop", vec!["coupons", "orders"])]);
    desk.open_console(CATALOG, "db.orders.find({})");
    desk.press("shift-cmd-enter");
    assert_eq!(server.readings(), 1);
    assert_eq!(desk.named_rows(), ["Collection orders"]);
    // The last command fails.
    let text = "db.coupons.insertOne({ a: 1 })\ndb.coupons.insertOne({ a: 2 })\ndb.a.find({ b: })";
    desk.open_console(CATALOG, text);
    desk.press("shift-cmd-enter");
    assert_eq!(server.readings(), 2);
    let expected = ["Collection coupons", "Collection orders"];
    assert_eq!(desk.named_rows(), expected);
}

#[gpui_kit::test]
fn a_change_of_an_item_does_not_read_the_names(cx: &mut TestAppContext) {
    let mut desk = Desk::new(cx);
    let server = desk.open_archive();
    let readings = server.count_of(Request::Places);
    let console = desk.open_console(ARCHIVE, "INSERT INTO \"coupons\" VALUE {'id': 'a-1'}");
    let create = |name| {
        format!(
            r#"{{"TableName": "{name}", "AttributeDefinitions": [{{"AttributeName": "id",
                "AttributeType": "S"}}], "KeySchema": [{{"AttributeName": "id", "KeyType": "HASH"}}],
                "BillingMode": "PAY_PER_REQUEST"}}"#
        )
    };
    let (status, _) = server.send("CreateTable", &create("coupons"));
    assert_eq!(status, 200);
    desk.press("shift-cmd-enter");
    assert_eq!(server.execute("SELECT * FROM \"coupons\"").len(), 1);
    assert_eq!(server.count_of(Request::Places), readings);
    assert!(!desk.has_row(COUPONS));

    desk.act(|window, cx| {
        let editor = console.read(cx).editor().clone();
        let text = format!("CreateTable {}", create("vouchers"));
        editor.update(cx, |editor, cx| editor.replace_all(text, window, cx));
    });
    desk.press("shift-cmd-enter");
    assert!(desk.has_row("Table vouchers"));
    assert!(desk.has_row(COUPONS));
    assert_eq!(server.count_of(Request::Places), readings + 1);
}

#[gpui_kit::test]
fn a_change_during_a_reading_reads_the_names_again(cx: &mut TestAppContext) {
    let mut desk = Desk::new(cx);
    let server = NamedServer::new(vec![("shop", vec!["orders"])]);
    desk.open_named(&server);
    desk.begin_on_connections(|all, cx| {
        for _ in 0..3 {
            all.refresh(CATALOG, cx);
        }
    });
    desk.finish();
    // The first reading can have started before the last change. One more reading is enough.
    assert_eq!(server.readings(), 3);
}

#[gpui_kit::test]
fn the_open_rows_stay_open(cx: &mut TestAppContext) {
    let mut desk = Desk::new(cx);
    let server = NamedServer::new(vec![
        ("crm", vec!["people"]),
        ("shop", vec!["orders"]),
        ("admin", vec![]),
    ]);
    desk.open_named(&server);
    desk.click_named_row("Database shop");
    let expected = [
        "Database crm",
        "Collection people",
        "Database shop",
        "Collection orders",
        "Database admin",
    ];
    assert_eq!(desk.named_rows(), expected);

    // The new database is the first one in the list of the server.
    server.replace(vec![
        ("a_new", vec!["b"]),
        ("crm", vec!["people"]),
        ("shop", vec!["coupons", "orders"]),
        ("admin", vec![]),
    ]);
    desk.read_names_again("Shop catalog, connected");
    let expected = [
        "Database crm",
        "Collection people",
        "Database a_new",
        "Database shop",
        "Collection coupons",
        "Collection orders",
        "Database admin",
    ];
    assert_eq!(desk.named_rows(), expected);
    // The commands of a console also keep their database.
    let console = desk.open_console(CATALOG, "");
    assert_eq!(desk.console_place(&console).0, "crm");
}

#[gpui_kit::test]
fn an_open_row_stays_open_without_the_first_database(cx: &mut TestAppContext) {
    let mut desk = Desk::new(cx);
    let all = || vec![("crm", vec![]), ("shop", vec!["orders"]), ("x", vec![])];
    let server = NamedServer::new(all());
    desk.open_named(&server);
    desk.click_named_row("Database shop");
    server.replace(vec![("shop", vec!["orders"]), ("x", vec![])]);
    desk.read_names_again("Shop catalog, connected");
    let expected = ["Database shop", "Collection orders", "Database x"];
    assert_eq!(desk.named_rows(), expected);

    // A database that returns has its new names.
    server.replace(vec![("crm", vec![]), ("x", vec![])]);
    desk.read_names_again("Shop catalog, connected");
    server.replace(all());
    desk.read_names_again("Shop catalog, connected");
    assert!(desk.has_row("Collection orders"));
}

#[gpui_kit::test]
fn a_failure_keeps_the_names(cx: &mut TestAppContext) {
    let mut desk = Desk::new(cx);
    let server = desk.open_catalog();
    let rows = desk.named_rows();
    let error = Error::ConnectionLost("The server closed the connection.".to_owned());
    server.fail_next(Request::Places, error.clone());
    desk.read_names_again("Shop catalog, connected");
    let with_problem = [vec![error.to_string()], rows.clone()].concat();
    assert_eq!(desk.named_rows(), with_problem);
    desk.read_names_again("Shop catalog, connected");
    assert_eq!(desk.named_rows(), rows);
}

#[gpui_kit::test]
fn a_server_with_only_its_own_names_has_an_instruction(cx: &mut TestAppContext) {
    let mut desk = Desk::new(cx);
    desk.show_store(TIMELINE, &TimelineServer::empty());
    let expected = [
        "No keyspaces yet. Create one in a console.",
        "Keyspace system",
        "Keyspace system_schema",
    ];
    assert_eq!(desk.rows_of("Order timeline, connected"), expected);
    // The open content of the product does not replace the instruction.
    desk.click_named_row("Keyspace system");
    let rows = desk.rows_of("Order timeline, connected");
    assert_eq!(rows[..2], expected[..2]);
    assert!(rows.len() > expected.len(), "{rows:?}");

    let server = NamedServer::new(vec![("shop", vec![]), ("admin", vec![])]);
    desk.open_named(&server);
    let expected = [
        "No collections yet. Create one in a console.",
        "Database admin",
    ];
    assert_eq!(desk.named_rows(), expected);
}
