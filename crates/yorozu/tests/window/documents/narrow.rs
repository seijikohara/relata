//! The documents in the smallest window with the largest text.

use gpui_kit::{ScrollDelta, point, px};

use super::*;
use crate::demo::stores::{ARCHIVE, TIMELINE};

const NOTHING: [&str; 0] = [];

impl Desk<'_> {
    /// Returns whether a number of rows is completely above the footer.
    fn shows_rows(&mut self, count: u64) -> bool {
        // The table writes the positions of a cell into one number.
        let last = self.bounds(("table-cell", (count - 1) << 32));
        last.bottom() <= self.bounds("count").top()
    }

    /// Returns whether the end of a text is outside of its frame.
    fn is_cut(&mut self, frame: &'static str, text: &'static str) -> bool {
        self.bounds(text).bottom() > self.bounds(frame).bottom()
    }
}

#[gpui_kit::test]
fn a_long_problem_leaves_space_for_the_table(cx: &mut TestAppContext) {
    let mut desk = Desk::new(cx);
    desk.narrow();
    desk.open_timeline();
    let orders = Place::new(PlaceKind::Table, ["shop", "orders_by_customer"]);
    desk.open_place(TIMELINE, &orders);
    desk.apply_text("condition", "status = 'open'");
    assert_eq!(desk.cut(), NOTHING);
    assert!(desk.shows_rows(3));
    // The user can read the end of the text.
    let (frame, text) = ("reading-problem", "reading-problem-text");
    assert!(desk.is_cut(frame, text));
    let end = ScrollDelta::Pixels(point(px(0.), -desk.bounds(text).size.height));
    desk.act(|window, cx| window.scroll(frame, end, cx));
    assert!(!desk.is_cut(frame, text));
}

#[gpui_kit::test]
fn a_problem_and_a_note_leave_space_for_the_table(cx: &mut TestAppContext) {
    let mut desk = Desk::new(cx);
    desk.narrow();
    desk.open_timeline();
    let view = Place::new(PlaceKind::View, ["shop", "orders_by_status"]);
    desk.open_place(TIMELINE, &view);
    desk.apply_text("condition", "customer = 'a-42'");
    assert!(desk.says("The server calculates the rows"));
    assert_eq!(desk.cut(), NOTHING);
    assert!(desk.shows_rows(2));
}

#[gpui_kit::test]
fn a_long_problem_of_the_condition_leaves_space_for_the_table(cx: &mut TestAppContext) {
    let mut desk = Desk::new(cx);
    desk.narrow();
    desk.open_archive();
    let orders = Place::new(PlaceKind::Table, ["orders"]);
    desk.open_place(ARCHIVE, &orders);
    desk.apply_text("condition", "\"status\" == 'open' AND \"total\" > 100");
    assert!(desk.query_problem().is_some());
    assert_eq!(desk.cut(), NOTHING);
    assert!(desk.shows_rows(3));
    let (frame, text) = ("condition-problem", "condition-problem-text");
    assert!(desk.is_cut(frame, text));
}

#[gpui_kit::test]
fn a_usual_window_shows_the_whole_problem(cx: &mut TestAppContext) {
    let mut desk = Desk::new(cx);
    desk.open_timeline();
    let orders = Place::new(PlaceKind::Table, ["shop", "orders_by_customer"]);
    desk.open_place(TIMELINE, &orders);
    desk.apply_text("condition", "status = 'open'");
    assert!(!desk.is_cut("reading-problem", "reading-problem-text"));
}
