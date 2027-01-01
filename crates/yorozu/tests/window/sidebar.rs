//! The tree with the connections and their names.

mod names;

use gpui_kit::{Role, base::test_support::ElementSnapshot};
use yorozu::model::State;

use super::*;

/// The positions of the connections before the first one opens.
const STAGING: usize = 0;
const PRODUCTION: usize = 1;
/// The number of the connections to a SQLite file. They are the first ones.
const SQLITE_COUNT: usize = 2;
/// The position of the first table of an open connection.
const FIRST_TABLE: usize = 1;
/// More rows than the sidebar of a test has.
const ROWS: usize = 60;

/// Returns the name of a row without the other texts that VoiceOver reads.
fn row_name(row: &ElementSnapshot) -> Option<String> {
    let label = row.label()?;
    // An explanation is a sentence, and has no state.
    if label.ends_with(['.', '…']) {
        return Some(label.to_owned());
    }
    let (name, details) = label.split_once(", ").unwrap_or((label, ""));
    let state = details.split(", ").find(|text| text.ends_with("connected"));
    Some(state.map_or_else(|| name.to_owned(), |state| format!("{name}, {state}")))
}

impl Desk<'_> {
    /// Returns the visible rows of the tree.
    fn row_elements(&mut self) -> Vec<ElementSnapshot> {
        self.act(|window, _| {
            let tree = window.within("connections");
            // The items of a menu are below their row, and also have numbers.
            let mut row = |position: usize| {
                let mut elements = tree.find_all(position).into_iter();
                let list = ElementId::from("entries");
                elements.find(|element| element.path().iter().rev().nth(1) == Some(&list))
            };
            (0..ROWS).map_while(&mut row).collect()
        })
    }

    /// Returns the names of the visible rows. The name of a connection also has its state.
    pub(super) fn sidebar_rows(&mut self) -> Vec<String> {
        self.row_elements().iter().filter_map(row_name).collect()
    }

    pub(super) fn click_row(&mut self, row: usize) {
        self.act(|window, cx| window.within("connections").click(row, cx));
    }

    /// Returns the name of the selected row.
    fn selected_row(&mut self) -> Option<String> {
        let rows = self.row_elements();
        rows.iter()
            .find(|row| row.selected() == Some(true))
            .and_then(row_name)
    }

    /// Returns whether the content of a row is visible. `None` for a row without content.
    fn expanded(&mut self, row: usize) -> Option<bool> {
        self.row_elements()[row].expanded()
    }

    /// Moves the keyboard to the tree, and selects the first name.
    fn focus_tree(&mut self) {
        self.press("alt-cmd-f");
        self.press("enter");
    }

    /// Returns the number of the tabs.
    pub(super) fn tabs(&mut self) -> usize {
        self.act(|window, _| {
            (0..ROWS)
                .filter(|tab| window.try_find(("close-tab", *tab)).is_some())
                .count()
        })
    }

    fn state(&mut self, id: &str) -> &'static str {
        self.cx.update(|cx| {
            let connections = self.shell.read(cx).connections().read(cx);
            match connections.entry(id).unwrap().state {
                State::Closed => "closed",
                State::Connecting(_) => "connecting",
                State::Open(_) | State::Store(_) => "open",
            }
        })
    }

    fn connect(&mut self, id: &'static str) {
        self.shell(|shell, window, cx| shell.connect(&id.into(), window, cx));
    }
}

#[gpui_kit::test]
fn the_rows_have_the_roles_of_a_tree(cx: &mut TestAppContext) {
    let mut desk = Desk::new(cx);
    desk.act(|window, _| {
        let row = window.within("connections").find(STAGING);
        assert_eq!(row.role(), Some(Role::TreeItem));
        // The names are not known before the connection opens.
        assert_eq!(row.expanded(), None);
        assert_eq!(row.selected(), Some(false));
    });
    desk.click_row(STAGING);
    assert_eq!(desk.expanded(STAGING), Some(true));
    assert_eq!(desk.expanded(FIRST_TABLE), None);
    let label = desk.sidebar_rows().remove(STAGING);
    assert_eq!(desk.selected_row(), Some(label));
}

#[gpui_kit::test]
fn a_click_connects_and_then_hides_the_names(cx: &mut TestAppContext) {
    let mut desk = Desk::new(cx);
    let count = desk.sidebar_rows().len();
    desk.click_row(STAGING);
    assert_eq!(desk.state("staging"), "open");
    let rows = desk.sidebar_rows();
    assert!(rows[FIRST_TABLE].starts_with("Table "), "{rows:?}");
    desk.click_row(STAGING);
    assert_eq!(desk.expanded(STAGING), Some(false));
    assert_eq!(desk.sidebar_rows().len(), count);
    assert_eq!(desk.state("staging"), "open");
    desk.click_row(STAGING);
    assert_eq!(desk.sidebar_rows(), rows);
}

#[gpui_kit::test]
fn a_double_click_opens_only_once(cx: &mut TestAppContext) {
    let mut desk = Desk::new(cx);
    desk.act(|window, cx| {
        let mut tree = window.within("connections");
        tree.double_click(STAGING, cx);
    });
    assert_eq!(desk.state("staging"), "open");
    assert_eq!(desk.expanded(STAGING), Some(true));
    desk.act(|window, cx| {
        let mut tree = window.within("connections");
        tree.double_click(FIRST_TABLE, cx);
    });
    assert_eq!(desk.tabs(), 1);
    assert_eq!(
        desk.sidebar_rows()[FIRST_TABLE],
        format!("Table {}", desk.rows().0)
    );
}

#[gpui_kit::test]
fn the_keys_open_and_close_the_rows(cx: &mut TestAppContext) {
    let mut desk = Desk::new(cx);
    desk.focus_tree();
    desk.press("home");
    // Nothing is below a connection that is not open.
    desk.press("right");
    assert_eq!(desk.state("staging"), "closed");
    desk.press("enter");
    assert_eq!(desk.state("staging"), "open");
    let rows = desk.sidebar_rows();
    desk.press("enter");
    assert_eq!(desk.expanded(STAGING), Some(false));
    desk.press("right");
    assert_eq!(desk.sidebar_rows(), rows);

    desk.press("down down");
    assert_eq!(desk.selected_row(), Some(rows[2].clone()));
    desk.press("left");
    assert_eq!(desk.selected_row(), Some(rows[0].clone()));
    desk.press("left");
    assert_eq!(desk.expanded(STAGING), Some(false));
    desk.press("right down enter");
    assert_eq!(format!("Table {}", desk.rows().0), rows[1]);
}

#[gpui_kit::test]
fn the_selection_stays_after_other_rows_appear(cx: &mut TestAppContext) {
    let mut desk = Desk::new(cx);
    desk.connect("production");
    desk.focus_tree();
    desk.press("down");
    let selected = desk.selected_row();
    let first = PRODUCTION + 2;
    assert_eq!(selected.as_ref(), desk.sidebar_rows().get(first));
    // The tables of the first connection move the row.
    desk.connect("staging");
    assert_eq!(desk.selected_row(), selected);
    let position = desk
        .sidebar_rows()
        .iter()
        .rposition(|row| Some(row) == selected.as_ref());
    assert!(position.unwrap() > first);
    // The next key starts at the same row.
    desk.press("up");
    let rows = desk.sidebar_rows();
    assert_eq!(
        desk.selected_row().as_ref(),
        rows.get(position.unwrap() - 1)
    );
}

#[gpui_kit::test]
fn the_filter_shows_all_matches_and_keeps_the_selection(cx: &mut TestAppContext) {
    let mut desk = Desk::new(cx);
    desk.connect("staging");
    desk.focus_tree();
    let rows = desk.sidebar_rows();
    let selected = desk.selected_row();
    desk.press("alt-cmd-f");
    desk.write("ORDER");
    let filtered = desk.sidebar_rows();
    assert!(filtered.len() < rows.len(), "{filtered:?}");
    assert!(
        filtered[1..]
            .iter()
            .all(|row| row.to_lowercase().contains("order")),
        "{filtered:?}"
    );
    assert_eq!(desk.selected_row(), None);
    // The matches stay visible.
    desk.click_row(STAGING);
    assert_eq!(desk.sidebar_rows(), filtered);
    desk.press("alt-cmd-f");
    desk.press("enter");
    assert_eq!(desk.selected_row().as_ref(), filtered.get(1));
    desk.press("alt-cmd-f");
    desk.press("cmd-a");
    desk.press("backspace");
    assert_eq!(desk.sidebar_rows(), rows);
    assert_eq!(desk.selected_row().as_ref(), filtered.get(1));
    assert_ne!(desk.selected_row(), selected);

    desk.press("alt-cmd-f");
    desk.write("no such name");
    assert_eq!(desk.sidebar_rows(), [""; 0]);
}

#[gpui_kit::test]
fn the_menu_belongs_to_the_row_below_the_pointer(cx: &mut TestAppContext) {
    let mut desk = Desk::new(cx);
    desk.connect("staging");
    desk.focus_tree();
    let rows = desk.sidebar_rows();
    desk.act(|window, cx| {
        let mut tree = window.within("connections");
        tree.right_click(FIRST_TABLE + 2, cx);
    });
    // The keys move in the menu, and the selected row stays.
    desk.press("down");
    assert_eq!(desk.selected_row().as_ref(), rows.get(FIRST_TABLE));
    desk.press("enter");
    assert_eq!(format!("Table {}", desk.rows().0), rows[FIRST_TABLE + 2]);
    assert_eq!(desk.tabs(), 1);
}

#[gpui_kit::test]
fn the_menu_of_a_connection_connects_and_disconnects(cx: &mut TestAppContext) {
    let mut desk = Desk::new(cx);
    for expected in ["open", "closed"] {
        desk.act(|window, cx| window.within("connections").right_click(STAGING, cx));
        desk.press("down");
        desk.press("enter");
        assert_eq!(desk.state("staging"), expected);
    }
}

#[gpui_kit::test]
fn the_names_of_the_connections_start_at_the_same_place(cx: &mut TestAppContext) {
    let mut desk = Desk::new(cx);
    for is_narrow in [false, true] {
        if is_narrow {
            desk.narrow();
        }
        let names = desk.act(|window, _| window.within("connections").find_all("connection-name"));
        // All characters of a test are wide, so the mark "Lite" of SQLite needs more space
        // than on a screen.
        let starts = names[SQLITE_COUNT..].iter();
        let starts: Vec<_> = starts.map(|name| name.bounds().left()).collect();
        assert!(starts.len() > 2, "{starts:?}");
        assert!(
            starts.windows(2).all(|pair| pair[0] == pair[1]),
            "{starts:?}"
        );
    }
}
