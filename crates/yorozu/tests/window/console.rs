//! The consoles of the databases without SQL.

mod products;
mod search;

use yorozu::ui::console::{ConsoleTab, View, open_and_run};
use yorozu_core::{Data, Error, KeyItems, Place, PlaceKind};

use super::{
    demo::stores::{CATALOG, DocumentServer, RECOMMENDATIONS, Request, SESSIONS},
    *,
};

const PURCHASES: &str = "MATCH p = (c:Customer {name: \"Mina Sato\"})-[:BOUGHT]->(:Product)\
                         -[:IN_CATEGORY]->(:Category) RETURN p";

impl Desk<'_> {
    /// Opens a console with a text. The connection must be open.
    pub(super) fn open_console(
        &mut self,
        connection: &str,
        text: &'static str,
    ) -> Entity<ConsoleTab> {
        let id = gpui_kit::SharedString::from(connection.to_owned());
        self.shell(|shell, window, cx| shell.open_editor(Some(id), None, window, cx));
        let console = self.console();
        if !text.is_empty() {
            self.act(|window, cx| {
                console.update(cx, |tab, cx| {
                    let draft = yorozu::model::drafts::Draft {
                        sql: text.into(),
                        ..tab.draft(cx)
                    };
                    tab.show(draft, window, cx);
                });
            });
        }
        console
    }

    fn console(&mut self) -> Entity<ConsoleTab> {
        self.cx
            .update(|cx| self.shell.read(cx).console().cloned())
            .expect("the tab shows a console")
    }

    fn console_log(&mut self, console: &Entity<ConsoleTab>) -> Vec<String> {
        self.cx.update(|cx| {
            let console = console.read(cx);
            console.messages().map(ToString::to_string).collect()
        })
    }

    /// Returns the view and the number of the documents or rows of every result.
    pub(super) fn console_results(&mut self, console: &Entity<ConsoleTab>) -> Vec<(View, usize)> {
        self.cx.update(|cx| console.read(cx).results().collect())
    }

    /// Returns the database for the commands, and whether the server has not created it.
    pub(super) fn console_place(&mut self, console: &Entity<ConsoleTab>) -> (String, bool) {
        self.cx.update(|cx| {
            let console = console.read(cx);
            let place = console.place(cx).expect("the console has a database");
            (place.name().to_owned(), console.is_missing(&place, cx))
        })
    }

    /// Selects a database like the menu above the editor.
    fn select_console_place(&mut self, console: &Entity<ConsoleTab>, place: Place) {
        self.act(|_, cx| console.update(cx, |tab, cx| tab.set_place(Some(place), cx)));
    }

    /// Returns the rows of the visible table.
    pub(super) fn console_table_rows(&mut self, console: &Entity<ConsoleTab>) -> Vec<Vec<Value>> {
        self.cx.update(|cx| {
            let grid = console.read(cx).grid().expect("the tab shows a table");
            let rows = grid.read(cx).rows(cx).iter();
            rows.map(|row| row.values.clone()).collect()
        })
    }

    fn console_tree_value(&mut self, console: &Entity<ConsoleTab>) -> Arc<Data> {
        self.cx.update(|cx| {
            let tree = console.read(cx).tree().expect("the tab shows a tree");
            tree.read(cx).value().clone()
        })
    }

    /// Returns the texts of the history, and whether they failed.
    fn console_history(&mut self) -> Vec<(String, bool)> {
        let settings = Store::in_folder(&self.folder.path().join("settings"));
        let (history, _) = yorozu::model::History::load(settings);
        let runs = history.runs().iter();
        runs.map(|run| (run.sql.to_string(), run.has_failed))
            .collect()
    }

    /// Selects the file in the panel of macOS, and returns the exported text.
    fn console_export_result(&mut self, name: &str) -> String {
        let path = self.folder.path().join(name);
        self.press("shift-cmd-e");
        self.click("export-file");
        let target = path.clone();
        self.cx.simulate_new_path_selection(|_| Some(target));
        self.act(|_, _| {});
        std::fs::read_to_string(path).unwrap()
    }

    pub(super) fn console_has(&mut self, id: impl Into<ElementId>) -> bool {
        let id = id.into();
        self.act(|window, _| window.try_find(id).is_some())
    }
}

#[gpui_kit::test]
fn documents_have_a_tree_and_a_table(cx: &mut TestAppContext) {
    let mut desk = Desk::new(cx);
    desk.open_catalog();
    let console = desk.open_console(
        CATALOG,
        "db.orders.find({ status: 'open' })\n\ndb.products.countDocuments({})",
    );
    // The cursor is at the end of the text.
    desk.press("cmd-up");
    desk.press("cmd-enter");
    let results = desk.console_results(&console);
    assert_eq!(results.len(), 1);
    let (view, count) = results[0];
    assert_eq!(view, View::Tree);
    let tree = desk.console_tree_value(&console);
    assert_eq!(tree.count(), Some(count));
    desk.act(|window, cx| console.update(cx, |tab, cx| tab.show_view(View::Table, window, cx)));
    assert_eq!(desk.console_table_rows(&console).len(), count);

    desk.press("shift-cmd-enter");
    let results = desk.console_results(&console);
    assert_eq!(results.len(), 2);
    assert!(matches!(results[1], (View::Tree | View::Text, 1)));
}

#[gpui_kit::test]
fn the_limit_ends_a_result(cx: &mut TestAppContext) {
    let mut desk = Desk::new(cx);
    desk.open_catalog();
    desk.cx
        .update(|cx| Settings::update(cx, |values| values.result_limit = 200));
    let console = desk.open_console(CATALOG, "db.orders.find({})");
    desk.press("cmd-enter");
    assert_eq!(desk.console_results(&console), [(View::Tree, 200)]);
    let note = desk.cx.update(|cx| console.read(cx).note());
    let expected = "Yorozu shows the first 200 documents. Raise the limit to read more.";
    assert_eq!(note.as_deref(), Some(expected));
}

#[gpui_kit::test]
fn an_error_stops_the_commands_and_shows_its_position(cx: &mut TestAppContext) {
    let mut desk = Desk::new(cx);
    desk.open_catalog();
    let text = "db.products.countDocuments({})\ndb.orders.find({ a: })\ndb.orders.find({})";
    let console = desk.open_console(CATALOG, text);
    desk.press("shift-cmd-enter");
    let log = desk.console_log(&console);
    assert_eq!(log.len(), 1, "{log:?}");
    assert_eq!(desk.console_results(&console).len(), 1);
    // The message has a button for the position in the second line.
    desk.click(("position", 0_usize));
    let cursor = desk
        .cx
        .update(|cx| console.read(cx).editor().read(cx).cursor());
    assert_eq!(&text[cursor..cursor + 1], "}");
    // The history has the failed command too.
    let runs = desk.console_history();
    assert_eq!(runs[0], ("db.orders.find({ a: })".to_owned(), true));
    assert!(!runs[1].1);
}

#[gpui_kit::test]
fn the_history_hides_a_password(cx: &mut TestAppContext) {
    let mut desk = Desk::new(cx);
    desk.open_sessions();
    let console = desk.open_console(SESSIONS, "AUTH leo s3cret");
    desk.press("cmd-enter");
    assert_eq!(desk.console_log(&console).len(), 1);
    let runs = desk.console_history();
    assert_eq!(runs.len(), 1);
    assert!(!runs[0].0.contains("s3cret"), "{runs:?}");
}

#[gpui_kit::test]
fn an_incomplete_change_keeps_its_explanation(cx: &mut TestAppContext) {
    let mut desk = Desk::new(cx);
    let server = desk.open_sessions();
    let text = "The server set 1 of 2 keys, and the connection ended.";
    server.fail_next(Request::Run, Error::Incomplete(text.to_owned()));
    let console = desk.open_console(SESSIONS, "SET a 1");
    desk.press("cmd-enter");
    let log = desk.console_log(&console);
    assert!(log[0].contains(text), "{log:?}");
}

#[gpui_kit::test]
fn a_dangerous_command_waits_for_the_user(cx: &mut TestAppContext) {
    let mut desk = Desk::new(cx);
    let server = desk.open_sessions();
    let console = desk.open_console(SESSIONS, "FLUSHDB");
    desk.press("cmd-enter");
    assert!(desk.console_log(&console).is_empty());
    assert!(server.items("page:home").is_some());
    desk.click("cancel-run");
    assert!(!desk.console_has("run-anyway"));
    desk.press("cmd-enter");
    desk.click("run-anyway");
    assert_eq!(desk.console_log(&console).len(), 1);
    assert_eq!(server.items("page:home"), None);
}

#[gpui_kit::test]
fn a_change_without_danger_runs_at_once(cx: &mut TestAppContext) {
    let mut desk = Desk::new(cx);
    let server = desk.open_sessions();
    let console = desk.open_console(SESSIONS, "SET a 1");
    desk.press("cmd-enter");
    assert_eq!(desk.console_log(&console), ["OK"]);
    assert_eq!(server.items("a"), Some(KeyItems::Text(b"1".into())));
}

#[gpui_kit::test]
fn a_protected_connection_returns_to_the_command(cx: &mut TestAppContext) {
    let mut desk = Desk::new(cx);
    desk.protect(SESSIONS);
    let server = desk.open_sessions();
    let console = desk.open_console(SESSIONS, "GET page:home\nSET a 1");
    desk.press("shift-cmd-enter");
    // Not even the first command runs.
    assert!(desk.console_results(&console).is_empty());
    assert!(!desk.console_has("run-anyway"));
    desk.click("allow");
    desk.write("Sessions");
    desk.press("enter");
    // The command still waits for the user.
    assert_eq!(server.items("a"), None);
    desk.click("run-anyway");
    assert_eq!(server.items("a"), Some(KeyItems::Text(b"1".into())));
    assert_eq!(desk.console_log(&console), ["OK"]);
}

#[gpui_kit::test]
fn a_permission_that_ended_asks_again(cx: &mut TestAppContext) {
    let mut desk = Desk::new(cx);
    desk.protect(SESSIONS);
    let server = desk.open_sessions();
    desk.open_console(SESSIONS, "SET a 1");
    desk.allow_changes(SESSIONS);
    desk.press("cmd-enter");
    assert!(server.items("a").is_some());
    desk.cx
        .executor()
        .advance_clock(Duration::from_secs(16 * 60));
    desk.cx.run_until_parked();
    desk.press("cmd-a");
    desk.write("DEL a");
    desk.press("cmd-enter");
    assert!(server.items("a").is_some());
    assert!(desk.console_has("allow"));
}

#[gpui_kit::test]
fn a_running_command_stops(cx: &mut TestAppContext) {
    let mut desk = Desk::new(cx);
    desk.open_catalog();
    let console = desk.open_console(CATALOG, "db.orders.find({})");
    desk.begin(|window, cx| window.press("cmd-enter", cx));
    let work = desk.cx.update(|cx| console.read(cx).unfinished_work());
    assert!(work.unwrap().contains("running"));
    desk.begin(|window, cx| window.press("cmd-.", cx));
    desk.finish();
    assert_eq!(desk.console_log(&console), ["Stopped"]);
    assert!(desk.console_results(&console).is_empty());
    let work = desk.cx.update(|cx| console.read(cx).unfinished_work());
    assert_eq!(work, None);
}

#[gpui_kit::test]
fn an_old_answer_does_not_replace_a_new_text(cx: &mut TestAppContext) {
    let mut desk = Desk::new(cx);
    desk.open_catalog();
    let console = desk.open_console(CATALOG, "db.orders.find({})");
    desk.begin(|window, cx| window.press("cmd-enter", cx));
    let tab = console.clone();
    desk.act(|window, cx| {
        tab.update(cx, |tab, cx| {
            let draft = yorozu::model::drafts::Draft {
                sql: "db.products.countDocuments({})".into(),
                ..tab.draft(cx)
            };
            tab.show(draft, window, cx);
        });
    });
    assert!(desk.console_results(&console).is_empty());
    desk.press("cmd-enter");
    assert_eq!(desk.console_results(&console).len(), 1);
}

#[gpui_kit::test]
fn a_running_command_keeps_the_tab(cx: &mut TestAppContext) {
    let mut desk = Desk::new(cx);
    desk.open_catalog();
    desk.open_console(CATALOG, "db.orders.find({})");
    desk.begin(|window, cx| window.press("cmd-enter", cx));
    desk.begin(|window, cx| window.press("cmd-w", cx));
    // The question about the running command is visible.
    let is_open = desk.cx.update(|cx| desk.shell.read(cx).console().is_some());
    assert!(is_open);
    desk.finish();
}

#[gpui_kit::test]
fn an_example_fills_an_empty_console(cx: &mut TestAppContext) {
    let mut desk = Desk::new(cx);
    desk.open_recommendations();
    let console = desk.open_console(RECOMMENDATIONS, "");
    desk.click(("example", 0_usize));
    let text = desk
        .cx
        .update(|cx| console.read(cx).editor().read(cx).value());
    assert!(text.starts_with("MATCH"), "{text}");
    assert!(desk.console_results(&console).is_empty());
    desk.press("cmd-enter");
    assert_eq!(desk.console_results(&console).len(), 1);
}

#[gpui_kit::test]
fn a_text_from_another_tab_runs(cx: &mut TestAppContext) {
    let mut desk = Desk::new(cx);
    desk.open_recommendations();
    let place = Place::new(PlaceKind::Database, ["neo4j"]);
    desk.shell(|shell, window, cx| {
        let id = RECOMMENDATIONS.into();
        open_and_run(shell, id, Some(place), PURCHASES, window, cx);
    });
    let console = desk.console();
    assert_eq!(desk.console_results(&console).len(), 1);
}

#[gpui_kit::test]
fn a_dangerous_text_from_another_tab_waits_for_the_user(cx: &mut TestAppContext) {
    let mut desk = Desk::new(cx);
    let server = desk.open_sessions();
    desk.shell(|shell, window, cx| {
        open_and_run(shell, SESSIONS.into(), None, "FLUSHDB", window, cx);
    });
    assert!(server.items("page:home").is_some());
    desk.click("run-anyway");
    assert_eq!(server.items("page:home"), None);
}

#[gpui_kit::test]
fn the_plan_of_a_command_is_a_tree(cx: &mut TestAppContext) {
    let mut desk = Desk::new(cx);
    desk.open_recommendations();
    let console = desk.open_console(RECOMMENDATIONS, PURCHASES);
    desk.press("alt-cmd-e");
    assert_eq!(desk.console_results(&console).len(), 1);
    assert!(desk.console_tree_value(&console).count().is_some());
    desk.open_sessions();
    desk.open_console(SESSIONS, "GET a");
    assert!(!desk.console_has("explain"));
}

#[gpui_kit::test]
fn a_tree_becomes_json_and_a_table_becomes_csv(cx: &mut TestAppContext) {
    let mut desk = Desk::new(cx);
    desk.open_catalog();
    let console = desk.open_console(CATALOG, "db.orders.find({ status: 'open' })");
    desk.press("cmd-enter");
    let count = desk.console_results(&console)[0].1;
    let json = desk.console_export_result("result.json");
    let documents: Vec<serde_json::Value> = serde_json::from_str(&json).unwrap();
    assert_eq!(documents.len(), count);
    desk.act(|window, cx| console.update(cx, |tab, cx| tab.show_view(View::Table, window, cx)));
    let csv = desk.console_export_result("result.csv");
    assert_eq!(csv.lines().count(), count + 1);
}

#[gpui_kit::test]
fn the_editor_suggests_the_collections(cx: &mut TestAppContext) {
    let mut desk = Desk::new(cx);
    desk.open_catalog();
    let console = desk.open_console(CATALOG, "db.");
    desk.press("cmd-down");
    desk.write("o");
    desk.press("enter");
    let text = desk
        .cx
        .update(|cx| console.read(cx).editor().read(cx).value());
    assert_eq!(text, "db.order_totals");
}

fn database(name: &str) -> Place {
    Place::new(PlaceKind::Database, [name])
}

#[gpui_kit::test]
fn a_command_uses_the_database_of_the_connection_before_it_exists(cx: &mut TestAppContext) {
    let mut desk = Desk::new(cx);
    let server = desk.open_new_catalog();
    let orders = |database: &str| Place::new(PlaceKind::Collection, [database, "orders"]);
    let before = server.documents_of(&orders("crm")).len();
    let console = desk.open_console(CATALOG, "db.orders.insertOne({ total: 1 })");
    assert_eq!(desk.console_place(&console), ("shop".to_owned(), true));
    desk.press("cmd-enter");
    assert_eq!(server.documents_of(&orders("shop")).len(), 1);
    assert_eq!(server.documents_of(&orders("crm")).len(), before);

    // The first document created the database.
    assert_eq!(desk.console_place(&console), ("shop".to_owned(), false));
}

#[gpui_kit::test]
fn only_a_change_reads_the_databases_again(cx: &mut TestAppContext) {
    let mut desk = Desk::new(cx);
    let server = desk.open_new_catalog();
    // The next reading of the databases would show the error.
    server.fail_next(Request::Places, Error::Closed);
    let problem = |desk: &mut Desk<'_>| {
        desk.cx.update(|cx| {
            let connections = desk.shell.read(cx).connections().read(cx);
            let places = connections.store(CATALOG).unwrap().places(None).unwrap();
            places.problem.is_some()
        })
    };
    let console = desk.open_console(CATALOG, "db.orders.find({})");
    desk.press("cmd-enter");
    assert_eq!(desk.console_place(&console), ("shop".to_owned(), true));
    assert!(!problem(&mut desk));

    let console = desk.open_console(CATALOG, "db.orders.unknown({ total: 1 })");
    desk.press("cmd-enter");
    assert_eq!(desk.console_place(&console), ("shop".to_owned(), true));
    assert!(!problem(&mut desk));

    desk.open_console(CATALOG, "db.orders.insertOne({ total: 1 })");
    desk.press("cmd-enter");
    assert!(problem(&mut desk));
}

#[gpui_kit::test]
fn the_database_of_the_connection_needs_no_list(cx: &mut TestAppContext) {
    let mut desk = Desk::new(cx);
    let server = DocumentServer::new();
    server.fail_next(Request::Places, Error::Closed);
    desk.show_store(CATALOG, &server);
    let console = desk.open_console(CATALOG, "db.orders.find({})");
    assert_eq!(desk.console_place(&console), ("shop".to_owned(), false));
}

#[gpui_kit::test]
fn a_question_names_the_selected_database(cx: &mut TestAppContext) {
    let mut desk = Desk::new(cx);
    desk.open_new_catalog();
    let console = desk.open_console(CATALOG, "db.orders.deleteMany({})");
    desk.select_console_place(&console, database("crm"));
    desk.press("cmd-enter");
    let question = desk.cx.update(|cx| console.read(cx).question());
    assert_eq!(question.len(), 2, "{question:?}");
    assert_eq!(question[1], "The selected database is crm.");
}

impl Desk<'_> {
    /// Selects the newest command of the history that contains a text.
    fn open_from_history(&mut self, text: &str) -> Entity<ConsoleTab> {
        self.press("cmd-y");
        self.write(text);
        self.press("enter");
        self.console()
    }

    fn console_text(&mut self, console: &Entity<ConsoleTab>) -> String {
        self.cx
            .update(|cx| console.read(cx).editor().read(cx).value().to_string())
    }

    /// Writes a history without databases, like an earlier version, and restarts.
    fn with_old_history(cx: &mut TestAppContext) -> Desk<'_> {
        let folder = tempfile::tempdir().unwrap();
        let store = demo::create(folder.path()).unwrap();
        let old = serde_json::json!([{
            "sql": "db.orders.find({ old: 1 })", "connection": CATALOG,
            "connection_name": "Shop catalog", "time": 0,
            "duration": { "secs": 0, "nanos": 1 }, "rows": 1, "has_failed": false,
        }]);
        std::fs::write(folder.path().join("settings/history.json"), old.to_string()).unwrap();
        Desk::with_store(store, folder, cx)
    }
}

#[gpui_kit::test]
fn the_history_returns_to_the_database_of_a_command(cx: &mut TestAppContext) {
    let mut desk = Desk::new(cx);
    desk.open_new_catalog();
    let console = desk.open_console(CATALOG, "db.orders.find({ total: 7 })");
    desk.select_console_place(&console, database("crm"));
    desk.press("cmd-enter");
    desk.select_console_place(&console, database("shop"));
    desk.press("cmd-a");
    desk.press("backspace");
    // The empty console takes the text.
    let opened = desk.open_from_history("total: 7");
    assert_eq!(opened, console);
    assert_eq!(desk.console_place(&console).0, "crm");
}

#[gpui_kit::test]
fn an_old_history_keeps_the_selected_database(cx: &mut TestAppContext) {
    let mut desk = Desk::with_old_history(cx);
    desk.open_new_catalog();
    let console = desk.open_console(CATALOG, "");
    desk.select_console_place(&console, database("crm"));
    let opened = desk.open_from_history("old: 1");
    assert_eq!(desk.console_text(&opened), "db.orders.find({ old: 1 })");
    assert_eq!(desk.console_place(&opened).0, "crm");
}

#[gpui_kit::test]
fn the_history_does_not_stop_a_running_command(cx: &mut TestAppContext) {
    let mut desk = Desk::new(cx);
    desk.open_catalog();
    let console = desk.open_console(CATALOG, "db.orders.find({ total: 7 })");
    desk.press("cmd-enter");
    desk.begin(|window, cx| window.press("cmd-enter", cx));
    desk.begin(|window, cx| {
        console.update(cx, |tab, cx| {
            let editor = tab.editor().clone();
            editor.update(cx, |editor, cx| editor.replace_all("", window, cx));
        });
    });
    let id = gpui_kit::SharedString::from(CATALOG);
    let shell = desk.shell.clone();
    desk.begin(|window, cx| {
        shell.update(cx, |shell, cx| {
            shell.open_sql(Some(id), "db.products.find({})", window, cx);
        });
    });
    assert_ne!(desk.console(), console);
    desk.finish();
    assert_eq!(desk.console_results(&console).len(), 1);
}

#[gpui_kit::test]
fn the_results_hide_a_password(cx: &mut TestAppContext) {
    let mut desk = Desk::new(cx);
    let server = desk.open_sessions();
    let console = desk.open_console(SESSIONS, "AUTH leo s3cret");
    let details = |desk: &mut Desk<'_>| -> Vec<String> {
        let texts = desk.cx.update(|cx| console.read(cx).excerpts());
        assert!(texts.iter().any(|text| text.starts_with("AUTH")));
        texts
    };
    desk.press("cmd-enter");
    let texts = details(&mut desk);
    assert!(!texts.concat().contains("s3cret"), "{texts:?}");
    for error in [Error::Closed, Error::Canceled] {
        server.fail_next(Request::Run, error);
        desk.press("cmd-enter");
        let texts = details(&mut desk);
        assert!(!texts.concat().contains("s3cret"), "{texts:?}");
    }
}

#[gpui_kit::test]
fn a_file_has_more_fields_than_the_table(cx: &mut TestAppContext) {
    let mut desk = Desk::new(cx);
    desk.open_catalog();
    let fields: Vec<String> = (0..250).map(|number| format!("f{number}: 1")).collect();
    let insert = format!("db.wide.insertOne({{ {} }})", fields.join(", "));
    desk.open_console(CATALOG, insert.leak());
    desk.press("cmd-enter");
    let console = desk.open_console(CATALOG, "db.wide.find({})");
    desk.press("cmd-enter");
    let note = |desk: &mut Desk<'_>| desk.cx.update(|cx| console.read(cx).note());
    // The tree has all fields.
    assert_eq!(note(&mut desk), None);
    desk.act(|window, cx| console.update(cx, |tab, cx| tab.show_view(View::Table, window, cx)));
    assert_eq!(desk.console_table_rows(&console)[0].len(), 200);
    let expected = "The table shows the first 200 of 251 fields. An export has all fields.";
    assert_eq!(note(&mut desk).as_deref(), Some(expected));
    let csv = desk.console_export_result("wide.csv");
    let header = csv.lines().next().unwrap();
    assert_eq!(header.split(',').count(), 251);
    assert!(header.ends_with("f249"), "{header}");
}

#[gpui_kit::test]
fn a_long_text_is_copied_with_its_end(cx: &mut TestAppContext) {
    let mut desk = Desk::new(cx);
    desk.open_sessions();
    // The screen shows only the beginning of such a text.
    let text = format!("{}end", "x".repeat(200_000));
    desk.open_console(SESSIONS, format!("SET long {text}").leak());
    desk.press("cmd-enter");
    desk.open_console(SESSIONS, "GET long");
    desk.press("cmd-enter");
    desk.click("copy-result");
    let copied = desk.cx.read_from_clipboard().and_then(|item| item.text());
    assert_eq!(copied, Some(text));
}
