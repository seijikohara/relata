//! The requests of a search engine.

use super::{
    super::demo::stores::{SEARCH, SearchServer},
    *,
};

const PLACES: &str = "GET /_cat/indices";
const SEARCHES: &str = "\
// The open orders
GET /orders/_search
{
  \"query\": { \"term\": { \"status\": \"open\" } },
  \"size\": 5
}

GET /products/_count
";

impl Desk<'_> {
    /// Connects to the server, and opens a console with a text.
    fn search_console(&mut self, text: &'static str) -> (SearchServer, Entity<ConsoleTab>) {
        let server = self.open_search();
        let console = self.open_console(SEARCH, text);
        (server, console)
    }

    fn console_question(&mut self, console: &Entity<ConsoleTab>) -> Vec<String> {
        self.cx.update(|cx| console.read(cx).question())
    }

    fn console_cursor(&mut self, console: &Entity<ConsoleTab>) -> usize {
        self.cx
            .update(|cx| console.read(cx).editor().read(cx).cursor())
    }
}

fn status(server: &SearchServer, path: &str) -> u16 {
    server.send("GET", path, "").0
}

#[gpui_kit::test]
fn the_examples_of_a_search_engine_run(cx: &mut TestAppContext) {
    let mut desk = Desk::new(cx);
    let server = desk.open_search();
    for (example, start) in [
        (
            0_usize,
            "GET /orders/_search\n{\n  \"query\": { \"match_all\": {} }\n}",
        ),
        (1, "GET /_cat/indices"),
        (2, "GET /_cluster/health"),
    ] {
        let console = desk.open_console(SEARCH, "");
        desk.click(("example", example));
        assert_eq!(desk.console_text(&console), start);
        assert!(desk.console_results(&console).is_empty());
        desk.press("cmd-enter");
        assert_eq!(desk.console_results(&console).len(), 1, "{start}");
        let count = "2,400 documents match. The search took 4 ms.";
        let expected = if example == 0 {
            vec![count]
        } else {
            Vec::new()
        };
        assert_eq!(desk.console_log(&console), expected, "{start}");
        // A search engine has no database, so the header shows none.
        assert_eq!(desk.cx.update(|cx| console.read(cx).place(cx)), None);
    }
    assert!(server.changes().is_empty());
}

#[gpui_kit::test]
fn only_the_request_at_the_cursor_runs(cx: &mut TestAppContext) {
    let mut desk = Desk::new(cx);
    let (_, console) = desk.search_console(SEARCHES);
    desk.press("cmd-up");
    desk.press("down");
    desk.press("cmd-enter");
    assert_eq!(desk.console_results(&console), [(View::Tree, 5)]);
    desk.press("shift-cmd-enter");
    let results = desk.console_results(&console);
    assert_eq!(results.len(), 2, "{results:?}");
    assert_eq!(results[0], (View::Tree, 5));
    let runs = desk.console_history();
    // The history has a repeated request once.
    assert_eq!(runs.len(), 2);
    assert_eq!(runs[0], ("GET /products/_count".to_owned(), false));
}

#[gpui_kit::test]
fn a_table_of_the_server_is_a_table(cx: &mut TestAppContext) {
    let mut desk = Desk::new(cx);
    let (_, console) = desk.search_console(PLACES);
    desk.press("cmd-enter");
    assert_eq!(desk.console_results(&console), [(View::Table, 2)]);
    let rows = desk.console_table_rows(&console);
    assert!(rows[0].contains(&Value::Text("orders-2026".into())));
}

#[gpui_kit::test]
fn a_result_keeps_the_digits_of_the_server(cx: &mut TestAppContext) {
    let mut desk = Desk::new(cx);
    let (server, _) = desk.search_console("GET /products/_doc/lamp");
    let digits = "12345678901234567890.10";
    let content = format!(r#"{{"price": {digits}}}"#);
    assert_eq!(
        server.send("PUT", "/products/_doc/lamp", &content).0,
        201,
        "{content}"
    );
    desk.press("cmd-enter");
    let json = desk.console_export_result("lamp.json");
    assert!(json.contains(digits), "{json}");
}

#[gpui_kit::test]
fn a_protected_search_engine_accepts_only_reading(cx: &mut TestAppContext) {
    let mut desk = Desk::new(cx);
    desk.protect(SEARCH);
    let text = "GET /_cat/indices\n\nPUT /returns\n";
    let (server, console) = desk.search_console(text);
    desk.press("shift-cmd-enter");
    // Not even the first request runs.
    assert!(desk.console_results(&console).is_empty());
    assert!(!desk.console_has("run-anyway"));
    assert!(server.changes().is_empty());
    // The first request alone needs no permission.
    desk.press("cmd-up");
    desk.press("cmd-enter");
    assert_eq!(desk.console_results(&console).len(), 1);

    desk.press("shift-cmd-enter");
    desk.click("allow");
    desk.write("Shop search");
    desk.press("enter");
    // The requests still wait for the user.
    assert_eq!(status(&server, "/returns"), 404);
    desk.click("run-anyway");
    assert_eq!(status(&server, "/returns"), 200);
    assert_eq!(server.changes(), ["PUT /returns"]);
    assert_eq!(desk.console_results(&console).len(), 2);
}

#[gpui_kit::test]
fn a_deletion_of_an_index_waits_for_the_user(cx: &mut TestAppContext) {
    let mut desk = Desk::new(cx);
    let (server, console) = desk.search_console("DELETE /products");
    desk.press("cmd-enter");
    let question = desk.console_question(&console);
    let expected = "The request deletes the index products with all documents.";
    assert_eq!(question, [expected]);
    desk.click("cancel-run");
    assert!(desk.console_question(&console).is_empty());
    assert_eq!(status(&server, "/products"), 200);
    desk.press("cmd-enter");
    desk.click("run-anyway");
    assert_eq!(status(&server, "/products"), 404);
    assert_eq!(desk.console_results(&console).len(), 1);
}

#[gpui_kit::test]
fn an_error_has_its_position_in_the_editor(cx: &mut TestAppContext) {
    let mut desk = Desk::new(cx);
    // The server counts the lines of the body, and Yorozu counts the lines of the editor.
    let unknown = "GET /_cat/indices\n\nGET /orders/_search\n{\n  \"query\": {\n    \"terminal\": {}\n  }\n}\n\nPUT /returns";
    let incomplete = "GET /_cat/indices\n\nGET /orders/_search\n{\n  \"query\": }";
    for (text, part, message) in [
        (unknown, "\"terminal\"", "unknown query [terminal]"),
        (incomplete, "}", ""),
    ] {
        let (server, console) = desk.search_console(text);
        desk.press("shift-cmd-enter");
        let log = desk.console_log(&console);
        assert_eq!(log.len(), 1, "{log:?}");
        assert!(log[0].contains(message), "{log:?}");
        assert_eq!(desk.console_results(&console).len(), 1);
        // The next request does not run.
        assert!(server.changes().is_empty());
        desk.click(("position", 0_usize));
        let cursor = desk.console_cursor(&console);
        assert!(text[cursor..].starts_with(part), "{cursor}: {log:?}");
    }
}

#[gpui_kit::test]
fn a_running_request_stops(cx: &mut TestAppContext) {
    let mut desk = Desk::new(cx);
    let (server, console) = desk.search_console("POST /orders/_refresh\n\nPUT /returns");
    desk.press("cmd-a");
    desk.begin(|window, cx| window.press("cmd-enter", cx));
    let work = desk.cx.update(|cx| console.read(cx).unfinished_work());
    assert!(work.unwrap().contains("running"));
    desk.begin(|window, cx| window.press("cmd-.", cx));
    desk.finish();
    assert_eq!(desk.console_log(&console), ["Stopped"]);
    assert!(desk.console_results(&console).is_empty());
    // The next request does not run.
    assert_eq!(status(&server, "/returns"), 404);
}

#[gpui_kit::test]
fn a_stopped_change_tells_that_a_part_can_be_done(cx: &mut TestAppContext) {
    let mut desk = Desk::new(cx);
    let text = "POST /orders/_update_by_query\n{ \"query\": { \"match_all\": {} } }";
    let (server, console) = desk.search_console(text);
    let error = Error::Incomplete(Error::Canceled.to_string());
    server.fail_next(Request::Run, error.clone());
    desk.press("cmd-enter");
    assert_eq!(desk.console_log(&console), [error.to_string()]);
    assert_ne!(error.to_string(), Error::Canceled.to_string());
}
