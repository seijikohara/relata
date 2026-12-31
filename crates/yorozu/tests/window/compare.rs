//! The comparison of two tables and of two results.

use yorozu::ui::compare::CompareTab;

use super::*;

impl Desk<'_> {
    fn comparison(&mut self) -> Entity<CompareTab> {
        self.cx
            .update(|cx| self.shell.read(cx).comparison().cloned())
            .expect("the tab shows a comparison")
    }

    fn summary(&mut self) -> String {
        let tab = self.comparison();
        let summary = self.cx.update(|cx| tab.read(cx).summary());
        summary.expect("the comparison has a result").to_string()
    }

    fn different_rows(&mut self) -> usize {
        let tab = self.comparison();
        self.cx
            .update(|cx| tab.read(cx).grid().read(cx).rows(cx).len())
    }
}

const DIFFERENCES: &str = "6 rows differ: 2 only in Shop staging, 1 only in Shop production, 3 \
                           changed. 8 rows are equal.";

#[gpui_kit::test]
fn a_table_differs_from_the_same_table_of_another_connection(cx: &mut TestAppContext) {
    let mut desk = Desk::new(cx);
    desk.open("production", "customers");
    desk.open("staging", "products");
    desk.press("shift-cmd-d");
    desk.press("cmd-enter");
    assert_eq!(desk.summary(), DIFFERENCES);
    assert_eq!(desk.different_rows(), 6);
}

#[gpui_kit::test]
fn two_results_use_their_first_column_as_the_key(cx: &mut TestAppContext) {
    let mut desk = Desk::new(cx);
    desk.open("production", "customers");
    desk.open_sql("staging", "SELECT id, name, price, stock FROM products;");
    desk.press("shift-cmd-d");
    desk.press("cmd-enter");
    assert_eq!(desk.summary(), DIFFERENCES);
}

#[gpui_kit::test]
fn a_comparison_never_changes_data(cx: &mut TestAppContext) {
    let mut desk = Desk::new(cx);
    desk.open("production", "customers");
    desk.open_sql("staging", "DELETE FROM search_terms");
    desk.press("shift-cmd-d");
    desk.press("cmd-enter");
    let summary = desk.summary();
    assert!(summary.contains("only statements that read"), "{summary}");
    desk.open("staging", "search_terms");
    assert_eq!(desk.rows().1.len(), 2);
}

#[gpui_kit::test]
fn a_missing_side_has_an_explanation(cx: &mut TestAppContext) {
    let mut desk = Desk::new(cx);
    desk.open("staging", "products");
    desk.press("shift-cmd-d");
    desk.press("cmd-enter");
    assert_eq!(desk.summary(), "Select a table on both sides.");
}
