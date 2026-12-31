//! The menu of a cell.

use super::*;

/// The position of the column "city" in the table of the customers.
const CITY: usize = 3;
/// The positions of two commands. The commands that are not available do not count.
const FILTER: usize = 3;
const COPY: usize = 4;
/// The largest distance between a cell and its menu.
const NEAR: f32 = 12.;

impl Desk<'_> {
    /// Selects a command in the open menu.
    fn choose_command(&mut self, position: usize) {
        let is_open = self.act(|window, _| window.try_find("popup-menu").is_some());
        assert!(is_open, "the window shows no menu");
        for _ in 0..position {
            self.press("down");
        }
        self.press("enter");
    }

    /// Opens the menu with the keyboard, and checks that it starts at a cell of the table.
    pub(crate) fn open_menu_at(&mut self, row: usize, column: usize) {
        self.press("shift-f10");
        // The table writes both positions into one number.
        let cell = ("table-cell", ((row as u64) << 32) | column as u64);
        let (cell, menu) = self.act(|window, _| {
            let menu = window.find("popup-menu").bounds();
            (window.find(cell).bounds(), menu)
        });
        let distance = menu.origin - cell.bottom_left();
        let limit = gpui_kit::px(NEAR);
        assert!(
            distance.x.abs() < limit && distance.y.abs() < limit,
            "the menu is at {:?}, and the cell is at {cell:?}",
            menu.origin
        );
    }

    pub(super) fn clipboard(&mut self) -> Option<String> {
        self.cx.read_from_clipboard()?.text()
    }
}

#[gpui_kit::test]
fn a_right_click_opens_the_menu_of_the_cell(cx: &mut TestAppContext) {
    let mut desk = Desk::new(cx);
    desk.open("staging", "customers");
    let city = desk.cell(6, CITY);
    // The table writes both positions into one number.
    let cell = ("table-cell", (6 << 32) | CITY as u64);
    desk.act(|window, cx| window.right_click(cell, cx));
    desk.choose_command(COPY);
    assert_eq!(desk.clipboard(), Some(city.to_string()));

    let count = desk.rows().1.len();
    desk.act(|window, cx| window.right_click(cell, cx));
    desk.choose_command(FILTER);
    let filtered = desk.rows().1.len();
    assert!((1..count).contains(&filtered), "{filtered} of {count} rows");
    for row in 0..filtered {
        assert_eq!(desk.cell(row, CITY), city);
    }
}

#[gpui_kit::test]
fn the_keyboard_opens_the_menu_of_the_selected_cell(cx: &mut TestAppContext) {
    let mut desk = Desk::new(cx);
    desk.open("staging", "customers");
    desk.select(2, CITY);
    // The next key belongs to the table.
    desk.press("right");
    desk.press("left");
    desk.open_menu_at(2, CITY);
    desk.choose_command(COPY);
    let city = desk.cell(2, CITY);
    assert_eq!(desk.clipboard(), Some(city.to_string()));

    // The menu follows the selection, and the table keeps the focus.
    desk.press("down");
    desk.open_menu_at(3, CITY);
    desk.press("escape");
    desk.press("right");
    desk.open_menu_at(3, CITY + 1);
}
