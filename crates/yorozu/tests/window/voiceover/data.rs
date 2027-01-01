//! The pages with data, the editors, and the results.

use super::*;

#[gpui_kit::test]
fn voiceover_reads_the_place_of_a_table(cx: &mut TestAppContext) {
    let mut desk = Desk::new(cx);
    desk.open("staging", "customers");
    desk.expect_spoken(&["customers"]);
}
