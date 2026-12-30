//! The end of the app during unfinished work.

use relata::quit::QuitQuestion;

use super::*;

const CITY: &str = "SELECT city FROM customers WHERE id = 7";

impl Desk<'_> {
    /// Returns the question of AppKit before the app quits.
    fn question(&mut self) -> QuitQuestion {
        let question = QuitQuestion::default();
        let (window, shell) = (self.window, self.shell.clone());
        self.cx.update(|cx| question.follow(window, &shell, cx));
        question
    }

    /// Clicks a button, and returns before the background tasks answer.
    fn start(&mut self, id: &'static str) {
        self.cx
            .update_window(self.window, |_, window, cx| {
                window.render_frame(cx);
                window.click(id, cx);
            })
            .unwrap();
    }

    fn has_window(&mut self) -> bool {
        !self.cx.windows().is_empty()
    }
}

#[gpui_kit::test]
fn the_app_quits_at_once_without_unfinished_work(cx: &mut TestAppContext) {
    assert!(QuitQuestion::default().can_quit(), "there is no window");
    let mut desk = Desk::new(cx);
    let question = desk.question();
    desk.open("staging", "customers");
    assert!(question.can_quit());
    assert!(!desk.has_dialog());
}

#[gpui_kit::test]
fn the_app_saves_the_editors_before_it_quits(cx: &mut TestAppContext) {
    let mut desk = Desk::new(cx);
    let question = desk.question();
    let sql = desk.open_sql("staging", "SELECT 1");
    let window = desk.window;
    desk.cx
        .update_window(window, |_, window, cx| {
            sql.update(cx, |sql, cx| {
                let draft = relata::model::drafts::Draft {
                    sql: "SELECT 'the last words'".into(),
                    ..sql.draft(cx)
                };
                sql.show(draft, window, cx);
            });
        })
        .unwrap();
    assert!(question.can_quit());
    let file = desk.folder.path().join("settings/editors.json");
    let saved = std::fs::read_to_string(file).unwrap();
    assert!(saved.contains("the last words"), "{saved}");
}

#[gpui_kit::test]
fn the_app_asks_once_before_it_discards_changes(cx: &mut TestAppContext) {
    let mut desk = Desk::new(cx);
    let question = desk.question();
    desk.open("staging", "customers");
    desk.edit(6, 3, "Osaka");
    assert!(!question.can_quit());
    assert!(!question.can_quit());
    assert!(desk.has_dialog());
    desk.click("cancel");
    assert!(
        !desk.has_dialog(),
        "the second request opens no second question"
    );
    assert!(desk.has_window());

    // The keys lead to the same question.
    desk.press("cmd-q");
    assert!(!question.can_quit());
    desk.click("perform");
    assert!(!desk.has_window());
    assert!(question.can_quit(), "the app must not ask a closed window");
}

#[gpui_kit::test]
fn the_app_asks_while_it_applies_changes(cx: &mut TestAppContext) {
    let mut desk = Desk::new(cx);
    let question = desk.question();
    desk.open("staging", "customers");
    let old = desk.cell(6, 3);
    desk.edit(6, 3, "Osaka");
    desk.press("cmd-s");
    desk.start("apply-changes");
    let work = desk.unfinished_work().unwrap();
    assert!(work.starts_with("Relata is applying 1 change"), "{work}");
    assert!(!question.can_quit());
    desk.click("cancel");
    assert_eq!(desk.stored("staging", CITY), text("Osaka"));
    assert_eq!(desk.unfinished_work(), None);
    assert!(desk.has_window());

    // The tab has no changes while it reverts them.
    desk.click("continue");
    desk.start("apply-changes");
    let work = desk.unfinished_work().unwrap();
    assert!(work.starts_with("Relata is reverting 1 change"), "{work}");
    assert!(!question.can_quit());
    desk.click("cancel");
    assert_eq!(desk.stored("staging", CITY), old);
    assert_eq!(desk.unfinished_work(), None);
    assert!(question.can_quit());
}

#[gpui_kit::test]
fn the_user_can_quit_while_the_app_applies_changes(cx: &mut TestAppContext) {
    let mut desk = Desk::new(cx);
    let question = desk.question();
    desk.open("staging", "customers");
    desk.edit(6, 3, "Osaka");
    desk.press("cmd-s");
    desk.start("apply-changes");
    assert!(!question.can_quit());
    desk.start("perform");
    assert!(question.can_quit(), "the user has confirmed the end");
    desk.cx.run_until_parked();
    desk.cx.executor().advance_clock(DELAY);
    desk.cx.run_until_parked();
    assert!(!desk.has_window());
}

#[gpui_kit::test]
fn a_failure_ends_the_work_of_the_review(cx: &mut TestAppContext) {
    let mut desk = Desk::new(cx);
    desk.open("staging", "customers");
    desk.edit(6, 3, "Osaka");
    desk.stored("staging", "UPDATE customers SET city = 'Nara' WHERE id = 7");
    desk.press("cmd-s");
    desk.click("apply-changes");
    let work = desk.unfinished_work().unwrap();
    assert!(work.starts_with("1 change in customers"), "{work}");
}

#[gpui_kit::test]
fn the_app_asks_while_it_imports_a_file(cx: &mut TestAppContext) {
    let mut desk = Desk::new(cx);
    let question = desk.question();
    desk.open("staging", "products");
    let rows: String = (0..1_500)
        .map(|row| format!("Item {row},1.00,{row}\n"))
        .collect();
    desk.import(&format!("name,price,stock\n{rows}"));
    desk.start("perform-import");
    let work = desk.unfinished_work().unwrap();
    assert!(work.starts_with("Relata is importing rows"), "{work}");
    assert!(!question.can_quit());
    desk.click("cancel");
    assert_eq!(desk.unfinished_work(), None);
    let count = desk.stored("staging", "SELECT COUNT(*) FROM products WHERE price = 1");
    assert_eq!(count, Value::Integer(1_500));
    assert!(question.can_quit());
}

#[gpui_kit::test]
fn the_app_asks_during_an_open_transaction(cx: &mut TestAppContext) {
    let mut desk = Desk::new(cx);
    let question = desk.question();
    desk.open_sql("staging", "BEGIN");
    desk.press("cmd-enter");
    assert!(!question.can_quit());
    assert!(desk.has_dialog());
    desk.click("perform");
    assert!(!desk.has_window());
}

#[gpui_kit::test]
fn a_question_during_an_update_is_a_refusal(cx: &mut TestAppContext) {
    let mut desk = Desk::new(cx);
    let question = desk.question();
    desk.cx.update(|_| assert!(!question.can_quit()));
    assert!(question.can_quit());
}
