//! The tab with the documents of a collection, or with the parts of a graph.

mod cassandra;
mod changes;
mod columns;
mod dynamodb;
mod editing;
mod files;
mod graph;
mod menu;
mod narrow;
mod notices;
mod refusals;
mod search;
mod unclear;

use gpui_kit::{Focusable as _, component::WindowExt as _};
use yorozu::ui::documents::{DocumentsTab, View, grid::Grid};
use yorozu_core::{Data, Error, Place, PlaceKind};

use super::{
    demo::stores::{CATALOG, DocumentServer, RECOMMENDATIONS, Request},
    *,
};

/// The number of documents of a page.
const PAGE: usize = 500;
/// The time after which a message without a command ends.
const NOTICE_TIME: Duration = Duration::from_secs(10);

fn collection(name: &str) -> Place {
    Place::new(PlaceKind::Collection, ["shop", name])
}

/// Something that the user does in the window.
type UserStep<'a> = &'a dyn Fn(&mut Window, &mut App);

impl Desk<'_> {
    fn documents(&mut self) -> Entity<DocumentsTab> {
        self.cx
            .update(|cx| self.shell.read(cx).documents().cloned())
            .expect("the tab shows documents")
    }

    /// Reads a part of the tab.
    fn of_documents<R>(&mut self, read: impl FnOnce(&DocumentsTab, &App) -> R) -> R {
        let tab = self.documents();
        self.cx.update(|cx| read(tab.read(cx), cx))
    }

    /// Reads a part of the table.
    fn of_grid<R>(&mut self, read: impl FnOnce(&Grid, &App) -> R) -> R {
        self.of_documents(|tab, cx| read(tab.grid().read(cx), cx))
    }

    fn document_titles(&mut self) -> Vec<String> {
        self.of_grid(Grid::titles)
    }

    fn document_count(&mut self) -> usize {
        self.of_grid(|grid, cx| grid.rows(cx).len())
    }

    /// Returns the value of a field, with the changes of the user.
    fn document_value(&mut self, row: usize, name: &str) -> Option<Data> {
        self.of_grid(|grid, cx| {
            let fields = grid.rows(cx)[row].value.fields().unwrap();
            yorozu_core::field(fields, name).cloned()
        })
    }

    /// Selects a cell by the title of its column, like a click.
    fn select_document(&mut self, row: usize, title: &str) {
        let titles = self.document_titles();
        let column = titles.iter().position(|name| name == title).unwrap();
        let grid = self.of_documents(|tab, _| tab.grid().clone());
        self.act(|window, cx| {
            grid.focus_handle(cx).focus(window, cx);
            grid.update(cx, |grid, cx| grid.select(row, column, cx));
        });
    }

    /// Replaces the text of a cell like a user.
    fn edit_document(&mut self, row: usize, title: &str, text: &str) {
        self.select_document(row, title);
        self.press("enter");
        self.press("cmd-a");
        self.write(text);
        self.press("enter");
    }

    /// Replaces the text of a field in the bar, and applies it.
    fn apply_text(&mut self, id: &'static str, text: &str) {
        self.click(id);
        self.press("cmd-a");
        self.press("backspace");
        self.write(text);
        self.press("enter");
    }

    fn query_problem(&mut self) -> Option<String> {
        self.of_documents(|tab, _| tab.query_problem().map(str::to_owned))
    }

    /// Returns the description of the changes in the band.
    fn pending_documents(&mut self) -> Option<String> {
        self.act(|window, _| {
            let band = window.try_find("pending-changes")?;
            band.label().map(ToString::to_string)
        })
    }

    fn has_element(&mut self, id: &'static str) -> bool {
        self.act(|window, _| window.try_find(id).is_some())
    }

    fn document_work(&mut self) -> Option<String> {
        self.of_documents(|tab, _| tab.unfinished_work())
    }

    /// Starts to read the documents again, and performs steps before the answer.
    fn during_the_reading(&mut self, steps: &[UserStep<'_>]) {
        self.begin(|window, cx| window.press("cmd-r", cx));
        for step in steps {
            self.begin(|window, cx| step(window, cx));
        }
        self.finish();
    }

    /// Replaces the text of the selected cell without an end before the answer.
    fn type_during_the_reading(&mut self, text: &str) {
        self.during_the_reading(&[
            &|window, cx| window.press("enter", cx),
            &|window, cx| window.press("cmd-a", cx),
            &|window, cx| window.input(text, cx),
        ]);
    }

    fn notice_count(&mut self) -> usize {
        self.act(|window, cx| window.notifications(cx).len())
    }

    fn change_label(&mut self) -> String {
        self.change_labels().remove(0)
    }

    /// Returns the description of each change on the sheet.
    fn change_labels(&mut self) -> Vec<String> {
        self.act(|window, _| {
            let rows = (0_usize..).map_while(|index| window.try_find(("change", index)));
            rows.map(|row| row.label().map(ToString::to_string).unwrap())
                .collect()
        })
    }

    /// Returns the commands of the sheet.
    fn written_commands(&mut self) -> String {
        self.click("copy-commands");
        self.copied()
    }

    fn reading_problem(&mut self) -> Option<String> {
        self.of_documents(|tab, _| tab.reading_problem().map(str::to_owned))
    }

    fn total(&mut self) -> Option<u64> {
        self.of_documents(|tab, _| tab.total())
    }

    fn show_view(&mut self, view: View) {
        let tab = self.documents();
        self.act(|window, cx| tab.update(cx, |tab, cx| tab.show(view, window, cx)));
    }

    /// Returns the definition of the place. The page does not show the button before a movement,
    /// but the keyboard reaches it.
    fn definition(&mut self) -> String {
        self.focus_on("copy-definition");
        self.press("enter");
        self.copied()
    }

    /// Returns whether VoiceOver reads a text in the window.
    fn says(&mut self, text: &str) -> bool {
        let text = serde_json::json!(text).to_string();
        let tree = self.accessibility_tree().to_string();
        tree.contains(text.trim_matches('"'))
    }

    /// Waits until the earlier messages end. A new message replaces the previous one, so their
    /// number stays the same without the pause.
    fn end_notices(&mut self) {
        self.cx.executor().advance_clock(NOTICE_TIME);
        self.cx.run_until_parked();
        assert_eq!(self.notice_count(), 0);
    }
}

#[gpui_kit::test]
fn a_collection_opens_with_its_first_documents(cx: &mut TestAppContext) {
    let mut desk = Desk::new(cx);
    desk.open_catalog();
    desk.open_place(CATALOG, &collection("orders"));
    assert_eq!(desk.document_count(), PAGE);
    let titles = desk.document_titles();
    assert_eq!(titles[0], "_id");
    assert!(titles.contains(&"note".to_owned()), "{titles:?}");
    assert!(!desk.has_element("query-problem"));

    // The keyboard reaches the last row, and the next page follows.
    desk.select_document(PAGE - 1, "number");
    assert_eq!(desk.document_count(), 2 * PAGE);
    desk.click("count");
    let total = desk.of_documents(|tab, _| tab.total());
    assert_eq!(total, Some(2_400));
}

#[gpui_kit::test]
fn a_condition_and_an_order_select_the_documents(cx: &mut TestAppContext) {
    let mut desk = Desk::new(cx);
    desk.open_catalog();
    desk.open_place(CATALOG, &collection("products"));
    let all = desk.document_count();
    desk.click("condition");
    desk.write("{color: ");
    // The tab checks the text without the server, and before Return.
    assert!(desk.query_problem().is_some());
    desk.press("enter");
    assert_eq!(desk.document_count(), all);
    let color = desk.document_value(0, "color").unwrap();
    desk.apply_text("condition", &format!("{{color: {}}}", color.to_text()));
    assert_eq!(desk.query_problem(), None);
    let found = desk.document_count();
    assert!(found > 0 && found < all, "{found}");
    for row in 0..found {
        assert_eq!(desk.document_value(row, "color"), Some(color.clone()));
    }

    desk.apply_text("condition", "");
    desk.apply_text("order", "stock down");
    assert!(desk.query_problem().unwrap().contains("asc or desc"));
    desk.apply_text("order", "stock desc, name");
    let stock = |desk: &mut Desk<'_>, row| {
        let value = desk.document_value(row, "stock");
        value.unwrap().as_integer().unwrap()
    };
    let first = stock(&mut desk, 0);
    assert!(first >= stock(&mut desk, 1) && first > stock(&mut desk, all - 1));

    // A header replaces the text of the order.
    let titles = desk.document_titles();
    let price = titles.iter().position(|title| title == "price").unwrap();
    desk.click_sort(price);
    let order = desk.of_documents(|tab, _| tab.query().1.to_vec());
    assert_eq!(order.len(), 1);
    assert_eq!(order[0].0, "price");
}

#[gpui_kit::test]
fn a_failure_keeps_the_documents(cx: &mut TestAppContext) {
    let mut desk = Desk::new(cx);
    let server = desk.open_catalog();
    let lost = Error::ConnectionLost("The server closed the connection.".to_owned());
    server.fail_next(Request::Read, lost.clone());
    desk.open_place(CATALOG, &collection("orders"));
    let problem = desk.of_documents(|tab, _| tab.reading_problem().map(str::to_owned));
    assert_eq!(problem, Some(lost.to_string()));
    desk.click("retry");
    assert_eq!(desk.document_count(), PAGE);

    // The next page fails, and the user asks for it again.
    server.fail_next(Request::Read, lost.clone());
    desk.select_document(PAGE - 1, "number");
    assert_eq!(desk.document_count(), PAGE);
    desk.click("load-more");
    assert_eq!(desk.document_count(), 2 * PAGE);

    // The number is not important enough to hide the documents.
    server.fail_next(Request::Count, lost);
    desk.click("count");
    assert_eq!(desk.of_documents(|tab, _| tab.total()), None);
    desk.click("count");
    assert_eq!(desk.of_documents(|tab, _| tab.total()), Some(2_400));
}

#[gpui_kit::test]
fn an_old_answer_does_not_replace_a_new_one(cx: &mut TestAppContext) {
    let mut desk = Desk::new(cx);
    let server = desk.open_catalog();
    desk.open_place(CATALOG, &collection("products"));
    let tab = desk.documents();
    let condition = |color: &str| format!("{{color: \"{color}\"}}");
    let colors: Vec<Data> = server
        .documents_of(&collection("products"))
        .iter()
        .filter_map(|product| product.get("color").cloned())
        .collect();
    let first = colors[0].as_text().unwrap().to_owned();
    let other = colors.iter().filter_map(Data::as_text);
    let other = other.clone().find(|color| **color != first).unwrap();
    // The second request starts before the answer of the first one.
    desk.begin(|window, cx| {
        for color in [&first, other] {
            tab.update(cx, |tab, cx| tab.find(window, cx));
            window.press("cmd-a", cx);
            window.input(&condition(color), cx);
            window.press("enter", cx);
        }
    });
    desk.finish();
    assert_eq!(
        desk.of_documents(|tab, _| tab.query().0.to_owned()),
        condition(other)
    );
    for row in 0..desk.document_count() {
        assert_eq!(desk.document_value(row, "color"), Some(Data::text(other)));
    }
}

#[gpui_kit::test]
fn the_user_stops_a_request(cx: &mut TestAppContext) {
    let mut desk = Desk::new(cx);
    desk.open_catalog();
    desk.open_place(CATALOG, &collection("products"));
    let count = desk.document_count();
    let tab = desk.documents();
    desk.begin(|window, cx| {
        tab.update(cx, |tab, cx| tab.refresh(window, cx));
    });
    desk.begin(|window, cx| window.click("stop-reading", cx));
    desk.finish();
    assert!(desk.of_documents(|tab, _| tab.reading_problem().is_some()));
    assert_eq!(desk.document_count(), count);
    desk.click("retry");
    assert!(!desk.of_documents(|tab, _| tab.reading_problem().is_some()));
}

#[gpui_kit::test]
fn a_place_describes_its_structure(cx: &mut TestAppContext) {
    let mut desk = Desk::new(cx);
    let server = desk.open_catalog();
    desk.open_place(CATALOG, &collection("orders"));
    let show = |desk: &mut Desk<'_>, view| {
        let tab = desk.documents();
        desk.act(|window, cx| tab.update(cx, |tab, cx| tab.show(view, window, cx)));
    };
    let lost = Error::ConnectionLost("The server closed the connection.".to_owned());
    server.fail_next(Request::Structure, lost);
    show(&mut desk, View::Structure);
    desk.click("retry-structure");
    desk.click("copy-definition");
    let text = desk.cx.read_from_clipboard().unwrap().text().unwrap();
    assert!(text.contains("orders"), "{text}");
    show(&mut desk, View::Documents);
    assert_eq!(desk.document_count(), PAGE);
}

#[gpui_kit::test]
fn a_document_with_many_fields_has_a_limit(cx: &mut TestAppContext) {
    let mut desk = Desk::new(cx);
    let server = desk.open_catalog();
    let place = collection("products");
    let id = server.documents_of(&place)[0].get("_id").unwrap().clone();
    for number in 0..250 {
        server.change(
            &place,
            &id,
            &format!("field {number}"),
            Data::integer(number),
        );
    }
    desk.open_place(CATALOG, &place);
    let titles = desk.document_titles();
    assert_eq!(titles.len(), 200);
    assert_eq!(titles[0], "_id");
}
