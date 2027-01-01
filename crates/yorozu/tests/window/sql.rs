//! The SQL editor.

use super::*;

#[gpui_kit::test]
fn a_dangerous_statement_waits_for_the_user(cx: &mut TestAppContext) {
    let mut desk = Desk::new(cx);
    let sql = desk.open_sql("staging", "DELETE FROM search_terms");
    desk.press("cmd-enter");
    assert_eq!(desk.answers(&sql).0, [""; 0]);
    desk.click("run-anyway");
    assert_eq!(desk.answers(&sql).0, ["2 rows changed"]);
}

#[gpui_kit::test]
fn a_mistake_does_not_show_a_password(cx: &mut TestAppContext) {
    let mut desk = Desk::new(cx);
    let sql = desk.open_sql("staging", "UPDATE customers SET pasword 'hunter2'");
    desk.press("cmd-enter");
    desk.click("run-anyway");
    let masked = "UPDATE customers SET pasword <hidden>";
    let messages = desk.answers(&sql).0;
    assert_eq!(messages, ["near \"<hidden>\": syntax error (1)"]);
    let excerpts = desk.cx.update(|cx| sql.read(cx).excerpts());
    assert_eq!(excerpts, [masked]);
    let settings = Store::in_folder(&desk.folder.path().join("settings"));
    let (history, _) = yorozu::model::History::load(settings);
    let run = &history.runs()[0];
    assert_eq!(run.sql, masked);
    assert!(run.has_failed);
}

#[gpui_kit::test]
fn a_protected_connection_refuses_a_change(cx: &mut TestAppContext) {
    let mut desk = Desk::new(cx);
    let sql = desk.open_sql("production", "SELECT 1; DELETE FROM orders WHERE id = 1");
    desk.press("shift-cmd-enter");
    // Not even the first statement runs.
    assert_eq!(desk.answers(&sql), (Vec::new(), Vec::new()));
    desk.press("cmd-enter");
    assert_eq!(desk.answers(&sql).1, [1]);
}

#[gpui_kit::test]
fn a_result_has_more_rows_on_the_server(cx: &mut TestAppContext) {
    let mut desk = Desk::new(cx);
    let sql = desk.open_sql("staging", "SELECT * FROM orders; SELECT 1");
    desk.press("cmd-enter");
    assert_eq!(desk.answers(&sql).1, [1_000]);
    desk.click("load-more");
    assert_eq!(desk.answers(&sql).1, [1_240]);
}

#[gpui_kit::test]
fn an_open_transaction_keeps_the_tab(cx: &mut TestAppContext) {
    let mut desk = Desk::new(cx);
    let sql = desk.open_sql(
        "staging",
        "BEGIN; DELETE FROM search_terms WHERE hits > 0; SELECT nothing",
    );
    desk.press("shift-cmd-enter");
    let (messages, _) = desk.answers(&sql);
    assert_eq!(messages[..2], ["Done", "2 rows changed"]);
    assert!(messages[2].contains("nothing"), "{messages:?}");

    desk.press("cmd-w");
    desk.press("escape");
    assert!(desk.cx.update(|cx| desk.shell.read(cx).sql().is_some()));
    desk.click("roll-back");
    assert_eq!(
        desk.answers(&sql).0.last().unwrap(),
        "The changes are discarded"
    );
    desk.press("cmd-w");
    assert!(desk.cx.update(|cx| desk.shell.read(cx).sql().is_none()));
}

#[gpui_kit::test]
fn the_next_start_shows_the_editors_again(cx: &mut TestAppContext) {
    let mut desk = Desk::new(cx);
    desk.open_sql("staging", "SELECT 7");
    desk.press("cmd-enter");
    desk.press("cmd-down");
    desk.write(" + 1");
    let settings = Store::in_folder(&desk.folder.path().join("settings"));
    let (store, secrets) = (settings.clone(), desk.secrets.clone());
    let shell = desk.act(|window, cx| cx.new(|cx| Shell::new(store, secrets, window, cx)));
    let text = desk.cx.update(|cx| {
        let sql = shell.read(cx).sql().unwrap().read(cx);
        assert_eq!(sql.connection().unwrap(), "staging");
        sql.editor().read(cx).value()
    });
    assert_eq!(text, "SELECT 7 + 1");
    let (history, _) = yorozu::model::History::load(settings);
    assert_eq!(history.runs()[0].sql, "SELECT 7");
}

#[gpui_kit::test]
fn the_editor_suggests_the_tables(cx: &mut TestAppContext) {
    let mut desk = Desk::new(cx);
    let sql = desk.open_sql("staging", "SELECT * FROM ");
    desk.press("cmd-down");
    for key in ["o", "r", "d", "e", "r", "_"] {
        desk.press(key);
    }
    desk.press("enter");
    let text = desk.cx.update(|cx| sql.read(cx).editor().read(cx).value());
    assert_eq!(text, "SELECT * FROM order_items");
}

#[gpui_kit::test]
fn the_history_stays_until_the_user_confirms(cx: &mut TestAppContext) {
    let mut desk = Desk::new(cx);
    desk.open_sql("staging", "SELECT 7");
    desk.press("cmd-enter");
    let settings = Store::in_folder(&desk.folder.path().join("settings"));
    let runs = || {
        yorozu::model::History::load(settings.clone())
            .0
            .runs()
            .len()
    };
    desk.press("cmd-,");
    desk.select_page(1);
    desk.click("clear-history");
    desk.press("enter");
    assert_eq!(runs(), 1);
    desk.click("clear-history");
    desk.click("perform");
    assert_eq!(runs(), 0);
}

#[gpui_kit::test]
fn the_history_contains_no_password_of_a_statement(cx: &mut TestAppContext) {
    let mut desk = Desk::new(cx);
    let statement = "ALTER ROLE leo WITH PASSWORD 'se@cret' VALID UNTIL '2027-01-01'";
    desk.open_sql("staging", statement);
    desk.press("cmd-enter");
    let settings = Store::in_folder(&desk.folder.path().join("settings"));
    let (history, _) = yorozu::model::History::load(settings);
    assert_eq!(
        history.runs()[0].sql,
        "ALTER ROLE leo WITH PASSWORD <hidden> VALID UNTIL '2027-01-01'"
    );
}

#[gpui_kit::test]
fn the_password_of_an_address_reaches_only_the_server(cx: &mut TestAppContext) {
    let mut desk = Desk::new(cx);
    let statement = "SELECT 'https://leo:hunter2@example.com/a' AS address";
    let masked = statement.replace("hunter2", "<hidden>");
    let sql = desk.open_sql("staging", statement);
    desk.press("cmd-enter");
    let (excerpts, values) = desk.cx.update(|cx| {
        let sql = sql.read(cx);
        let grid = sql.grids().next().unwrap().read(cx);
        (sql.excerpts(), format!("{:?}", grid.rows(cx)[0].values))
    });
    assert_eq!(excerpts, [masked.as_str()]);
    assert!(values.contains("leo:hunter2@"), "{values}");

    desk.press("alt-cmd-e");
    let excerpts = desk.cx.update(|cx| sql.read(cx).excerpts());
    assert!(excerpts.contains(&masked), "{excerpts:?}");
    assert!(!excerpts.concat().contains("hunter2"), "{excerpts:?}");

    let settings = Store::in_folder(&desk.folder.path().join("settings"));
    let (history, _) = yorozu::model::History::load(settings);
    assert_eq!(history.runs()[0].sql, masked);
}

#[gpui_kit::test]
fn the_format_command_follows_the_setting_for_keywords(cx: &mut TestAppContext) {
    let mut desk = Desk::new(cx);
    let sql = desk.open_sql("staging", "select  1 as One");
    let mut format = |uppercase_keywords| {
        desk.cx.update(|cx| {
            Settings::update(cx, |values| values.uppercase_keywords = uppercase_keywords);
        });
        desk.press("shift-cmd-f");
        let text = desk.cx.update(|cx| sql.read(cx).editor().read(cx).value());
        text.trim_end().to_owned()
    };
    assert_eq!(format(false), "select 1 as One");
    assert_eq!(format(true), "SELECT 1 AS One");
    // Without the setting, the command keeps the case of the text.
    assert_eq!(format(false), "SELECT 1 AS One");
}

#[gpui_kit::test]
fn the_keys_stop_a_statement_in_the_editor(cx: &mut TestAppContext) {
    let mut desk = Desk::new(cx);
    let sql = desk.open_sql(
        "staging",
        "WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM n LIMIT 5000000) \
         SELECT COUNT(*) FROM n",
    );
    desk.act(|window, cx| {
        window.press("cmd-enter", cx);
        window.press("cmd-.", cx);
    });
    let (messages, rows) = desk.answers(&sql);
    assert_eq!(rows, [0; 0], "{messages:?}");
}

#[gpui_kit::test]
fn a_statement_that_fails_shows_only_the_rows_before_the_failure(cx: &mut TestAppContext) {
    let mut desk = Desk::new(cx);
    let cases: [(&str, &[usize]); 2] = [
        (
            "SELECT abs(column1) FROM (VALUES (-9223372036854775808), (1))",
            &[],
        ),
        (
            "SELECT abs(column1) FROM (VALUES (1), (-9223372036854775808))",
            &[1],
        ),
    ];
    for (statement, expected) in cases {
        let sql = desk.open_sql("staging", statement);
        desk.press("cmd-enter");
        let (messages, rows) = desk.answers(&sql);
        assert_eq!(messages, ["integer overflow (1)"], "{statement}");
        assert_eq!(rows, expected, "{statement}");
    }
}

#[gpui_kit::test]
fn a_running_statement_keeps_its_tab(cx: &mut TestAppContext) {
    let mut desk = Desk::new(cx);
    let sql = desk.open_sql("staging", "SELECT 7");
    desk.begin(|window, cx| window.press("cmd-enter", cx));
    desk.begin(|window, cx| {
        let editor = sql.read(cx).editor().clone();
        editor.update(cx, |editor, cx| editor.replace_all("", window, cx));
    });
    let shell = desk.shell.clone();
    desk.begin(|window, cx| {
        shell.update(cx, |shell, cx| {
            shell.open_sql(Some("staging".into()), "SELECT 8", window, cx);
        });
    });
    let opened = desk.cx.update(|cx| desk.shell.read(cx).sql().cloned());
    assert_ne!(opened, Some(sql.clone()));
    desk.finish();
    assert_eq!(desk.answers(&sql).1, [1]);
}

#[gpui_kit::test]
fn the_messages_hide_a_password(cx: &mut TestAppContext) {
    let mut desk = Desk::new(cx);
    let statement = "ALTER ROLE leo WITH PASSWORD 'se@cret'";
    let sql = desk.open_sql("staging", statement);
    for key in ["cmd-enter", "alt-cmd-e"] {
        desk.press(key);
        let texts = desk.cx.update(|cx| sql.read(cx).excerpts());
        assert_eq!(texts, ["ALTER ROLE leo WITH PASSWORD <hidden>"], "{key}");
    }
}
