//! The keys while a menu is open. They belong to the menu, and not to the selected row.

use super::*;

/// The keys of the commands for the rows, and the keys for a movement without a menu.
const KEYS: &str = "cmd-c cmd-backspace alt-cmd-backspace backspace cmd-d shift-cmd-n cmd-a c d \
                    pagedown shift-down shift-end cmd-z shift-cmd-z cmd-down";

impl Desk<'_> {
    /// Opens the menu of an element, and presses the keys of its list.
    pub(super) fn press_in_menu(&mut self, id: impl Into<ElementId>) {
        self.act(|window, cx| window.right_click(id, cx));
        for key in KEYS.split_whitespace() {
            assert!(self.has("popup-menu"), "the menu closed before {key}");
            self.press(key);
        }
        assert_eq!(self.clipboard(), None);
        self.press("escape");
        assert!(!self.has("popup-menu"));
    }
}

#[gpui_kit::test]
fn the_keys_of_a_menu_change_no_selected_row(cx: &mut TestAppContext) {
    let mut desk = Desk::new(cx);
    desk.open("staging", "customers");
    desk.edit(2, 3, "Osaka");
    let statements = desk.statements();
    desk.select(2, 3);
    let table = desk.table();
    let selected = move |desk: &mut Desk<'_>| {
        desk.cx.update(|cx| {
            let grid = table.read(cx).grid().read(cx);
            grid.selection(cx)
        })
    };
    // The table writes both positions into one number.
    desk.press_in_menu(("table-cell", (6 << 32) | 1_u64));
    assert_eq!(desk.statements(), statements);
    // The right button selected the cell, and no key moved the selection.
    assert_eq!(selected(&mut desk), Some((vec![6], 1..2)));
    assert_eq!(desk.field(), None);
}

#[gpui_kit::test]
fn the_keys_of_a_menu_change_no_connection(cx: &mut TestAppContext) {
    let mut desk = Desk::new(cx);
    desk.shell(|shell, window, cx| shell.connect(&"staging".into(), window, cx));
    let before = desk.sidebar_rows();
    desk.act(|window, cx| window.within("connections").right_click(0_usize, cx));
    for key in KEYS.split_whitespace().chain(["left"]) {
        desk.press(key);
    }
    desk.press("escape");
    assert_eq!(desk.sidebar_rows(), before);
    assert_eq!(desk.tabs(), 0);
}
