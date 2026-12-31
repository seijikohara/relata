//! The fields and the choices in the dialogs.

use super::*;

impl Desk<'_> {
    /// Returns the example in the field with the keyboard focus, or the name of the control.
    fn focused_name(&mut self) -> String {
        let tree = self.accessibility_tree();
        let focus = tree["gpui_focus"]
            .as_str()
            .expect("an element has the focus");
        let aria = &tree["nodes"][focus]["aria"];
        let example = aria["placeholder"].as_str().filter(|text| !text.is_empty());
        let name = example.or(aria["label"].as_str());
        name.unwrap_or_default().to_owned()
    }

    /// Returns the names of the next controls in the order of the key Tab.
    pub(super) fn walk(&mut self, count: usize) -> Vec<String> {
        (0..count)
            .map(|_| {
                let name = self.focused_name();
                self.press("tab");
                name
            })
            .collect()
    }
}

#[gpui_kit::test]
fn the_key_tab_visits_the_settings_of_a_connection_from_the_top(cx: &mut TestAppContext) {
    let mut desk = Desk::new(cx);
    desk.press("cmd-n");
    assert_eq!(
        desk.walk(21),
        [
            "postgres://user@host:5432/database",
            "PostgreSQL",
            "MongoDB",
            "Name in the sidebar",
            "Blue",
            "Teal",
            "Green",
            "Gold",
            "Rose",
            "Slate",
            "127.0.0.1",
            "Default",
            "User",
            "The server selects one",
            "Keep in the Keychain",
            "Password",
            "Check the certificate",
            "The certificates of macOS",
            "A host of ~/.ssh/config, or user@host",
            "-p 2222",
            "SET TIME ZONE 'UTC'",
        ]
    );
}

#[gpui_kit::test]
fn a_permission_starts_in_the_field_for_the_name(cx: &mut TestAppContext) {
    let mut desk = Desk::new(cx);
    desk.open("production", "products");
    desk.click("protection");
    let names = desk.walk(4);
    // The button stays disabled without the correct name.
    assert_eq!(names[1..], ["Cancel", "Close", &names[0]]);
    desk.press("shift-tab");
    desk.write("Shop production");
    let names = desk.walk(4);
    assert_eq!(names[1..], ["Cancel", "Allow changes for 15 min", "Close"]);
}

#[gpui_kit::test]
fn return_on_a_format_keeps_the_sheet_open(cx: &mut TestAppContext) {
    let mut desk = Desk::new(cx);
    desk.open("staging", "products");
    desk.press("shift-cmd-e");
    let names = desk.walk(4);
    assert_eq!(names, ["Choose a file…", "Close", "CSV", "Cancel"]);
    desk.press("shift-tab");
    desk.press("shift-tab");
    desk.press("enter");
    assert!(desk.has("export-file"));
}
