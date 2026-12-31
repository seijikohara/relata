//! Tests of the settings.

use gpui_kit::px;

use super::*;

/// The positions of the pages.
const SQL: usize = 1;
const APPEARANCE: usize = 2;

impl Desk<'_> {
    fn values(&mut self) -> Values {
        self.cx.update(|cx| Settings::get(cx).clone())
    }

    fn change_values(&mut self, change: impl FnOnce(&mut Values)) {
        self.cx.update(|cx| Settings::update(cx, change));
    }

    /// Selects a page of the settings.
    pub fn select_page(&mut self, position: usize) {
        self.act(|window, cx| {
            let sidebar = ElementId::from("settings-sidebar");
            let mut items = window.find_all("sidebar-item");
            items.retain(|item| item.path().contains(&sidebar));
            // The parent of the item gets the clicks.
            let [.., row, _] = items[position].path() else {
                panic!("the item is in no row");
            };
            window.click(row.clone(), cx);
        });
    }

    /// Returns the texts and the names of the elements with a role, as VoiceOver reads them.
    pub(super) fn names(&mut self, role: &str) -> Vec<String> {
        let tree = self.accessibility_tree();
        let nodes = tree["nodes"].as_object().unwrap().values();
        let nodes = nodes.map(|node| &node["aria"]);
        let nodes = nodes.filter(|aria| aria["role"] == role);
        let names = nodes.filter_map(|aria| aria["label"].as_str().or(aria["value"].as_str()));
        names.map(ToOwned::to_owned).collect()
    }

    pub(super) fn shows_text(&mut self, text: &str) -> bool {
        self.act(|window, _| {
            let texts = gpui_kit::base::test_support::texts(window);
            texts.iter().any(|shown| shown.text() == text)
        })
    }

    /// Returns the height of a line in the editor with the keyboard focus.
    fn line_height(&mut self) -> f32 {
        // The first step draws the text with the current settings.
        self.act(|window, _| window.refresh());
        self.act(|window, cx| {
            let Some(AnyInputState::Editor(state)) = window.focused_input(cx) else {
                panic!("no editor has the keyboard focus");
            };
            let caret = state.read(cx).prepaint_caret_geometry().unwrap();
            caret.line_height().as_f32()
        })
    }

    /// Returns the role of the element with the keyboard focus.
    fn focused_role(&mut self) -> Option<String> {
        let tree = self.accessibility_tree();
        let focus = tree["gpui_focus"].as_str()?;
        Some(tree["nodes"][focus]["aria"]["role"].as_str()?.to_owned())
    }
}

#[gpui_kit::test]
fn every_change_applies_at_once(cx: &mut TestAppContext) {
    let mut desk = Desk::new(cx);
    desk.press("cmd-,");
    desk.select_value("page-size", 0);
    desk.select_page(SQL);
    desk.select_value("result-limit", 3);
    desk.act(|window, cx| window.within("Uppercase keywords").click("check", cx));
    let expected = Values {
        page_size: 200,
        result_limit: 10_000,
        uppercase_keywords: false,
        ..Values::default()
    };
    assert_eq!(desk.values(), expected);
    desk.press("escape");
    assert!(!desk.has_dialog());
}

#[gpui_kit::test]
fn the_keys_reach_the_controls_of_the_settings(cx: &mut TestAppContext) {
    let mut desk = Desk::new(cx);
    desk.press("cmd-,");
    // The field for the search has the first focus. The pages and the controls follow.
    let mut roles = vec![desk.focused_role()];
    for _ in 0..2 {
        desk.press("tab");
        roles.push(desk.focused_role());
    }
    let expected = ["TextInput", "Tree", "RadioButton"];
    assert_eq!(roles, expected.map(|role| Some(role.to_owned())));
    desk.press("right");
    assert_eq!(desk.values().page_size, 1_000);
}

#[gpui_kit::test]
fn the_search_finds_a_setting(cx: &mut TestAppContext) {
    let mut desk = Desk::new(cx);
    desk.press("cmd-,");
    desk.write("uppercase");
    assert!(desk.shows_text("Uppercase keywords"));
    assert!(!desk.shows_text("Rows per page of a table"));
    // The key Return keeps the settings open. The first Escape removes the text.
    desk.press("enter");
    assert!(desk.shows_text("Uppercase keywords"));
    desk.press("escape");
    // The tree with the connections is behind the settings.
    let names = desk.names("TreeItem");
    assert!(names.ends_with(&["Tables", "SQL", "Appearance"].map(ToOwned::to_owned)));
    desk.press("escape");
    assert!(!desk.has_dialog());
}

#[gpui_kit::test]
fn a_held_shortcut_writes_no_text(cx: &mut TestAppContext) {
    let mut desk = Desk::new(cx);
    desk.press("cmd-,");
    // The user releases the Command key first, so the comma repeats.
    desk.repeat(",");
    assert!(desk.shows_text("Rows per page of a table"));
    desk.write("text");
    assert!(desk.shows_text("Text size"));
}

#[gpui_kit::test]
fn a_saved_number_outside_the_choices_can_change(cx: &mut TestAppContext) {
    let mut desk = Desk::new(cx);
    desk.change_values(|values| values.page_size = 300);
    desk.press("cmd-,");
    let tree = desk.accessibility_tree().to_string();
    assert!(tree.contains("The saved number is 300."), "{tree}");
    // The number of a new installation is not selected, so a click selects it.
    desk.select_value("page-size", 1);
    assert_eq!(desk.values().page_size, 500);
}

#[gpui_kit::test]
fn the_text_size_has_keys_and_buttons(cx: &mut TestAppContext) {
    let mut desk = Desk::new(cx);
    let rem = |desk: &mut Desk<'_>| desk.act(|window, _| window.rem_size());
    let original = desk.values().text_size;
    desk.press("cmd-,");
    desk.select_page(APPEARANCE);
    desk.click("larger-text");
    desk.click("larger-text");
    assert_eq!(desk.label("text-size").as_deref(), Some("18 points"));
    assert_eq!(rem(&mut desk), px(18.));
    desk.click("reset-text");
    assert_eq!(desk.values().text_size, original);
    desk.click("smaller-text");
    assert_eq!(desk.values().text_size, 15);
    // The keys also work in front of the window, and the setting shows the new size.
    desk.press("cmd-=");
    desk.press("cmd-=");
    assert_eq!(desk.values().text_size, 17);
    assert_eq!(desk.label("text-size").as_deref(), Some("17 points"));
    desk.press("cmd-0");
    assert_eq!(desk.values().text_size, original);
    assert_eq!(desk.label("text-size").as_deref(), Some("16 points"));
}

#[gpui_kit::test]
fn the_text_size_applies_to_the_editors(cx: &mut TestAppContext) {
    let mut desk = Desk::new(cx);
    desk.open_sql("staging", "SELECT 1");
    let usual = desk.line_height();
    desk.change_values(|values| values.text_size = 22);
    let large = desk.line_height();
    assert!(large > usual * 1.3, "{usual} {large}");
}
