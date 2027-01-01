//! The frame of the window, the sidebar, the dialogs, and the review of the changes.

use super::*;

#[gpui_kit::test]
fn voiceover_reads_the_page_without_content(cx: &mut TestAppContext) {
    let mut desk = Desk::new(cx);
    desk.expect_spoken(&["Select a name on the left"]);
}
