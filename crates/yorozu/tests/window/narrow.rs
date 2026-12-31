//! The smallest window with the largest text.

use gpui_kit::{Bounds, Pixels, Role, ScrollDelta, base::test_support, point, px};
use yorozu::{MIN_WINDOW_SIZE, settings::TEXT_SIZES};
use yorozu_core::{Place, PlaceKind};

use super::{
    demo::stores::{CATALOG, RECOMMENDATIONS},
    *,
};

/// The rounding of positions.
const TOLERANCE: f32 = 0.5;
/// Enough space for some words of a condition.
const READABLE_WIDTH: Pixels = px(200.);
/// More than the height of a page without content.
const FAR: Pixels = px(400.);

impl Desk<'_> {
    /// Shows the smallest window with the largest text.
    pub(super) fn narrow(&mut self) {
        VisualTestContext::from_window(self.window, self.cx).simulate_resize(MIN_WINDOW_SIZE);
        self.act(|_, cx| {
            Settings::update(cx, |values| {
                values.text_size = TEXT_SIZES[TEXT_SIZES.len() - 1];
            });
        });
        self.act(|_, _| {});
    }

    /// Returns the operable parts that are not completely in the window. The user can scroll
    /// the tabs, the tables, and the sidebar.
    pub(super) fn cut(&mut self) -> Vec<String> {
        self.act(|window, _| {
            let size = window.viewport_size();
            let parts = test_support::snapshots(window);
            let cut = parts.iter().filter(|part| {
                let is_operable = matches!(
                    part.role(),
                    Some(Role::Button | Role::Tab | Role::TextInput | Role::ComboBox)
                );
                let scrolls = part.path().iter().any(|id| match id {
                    ElementId::Name(name) => name.as_ref() == "tabs",
                    ElementId::NamedInteger(name, _) => {
                        matches!(name.as_ref(), "icon-sort" | "close-tab")
                    }
                    _ => false,
                });
                let bounds = part.bounds();
                let is_inside = bounds.left().as_f32() >= -TOLERANCE
                    && bounds.right().as_f32() <= size.width.as_f32() + TOLERANCE
                    && bounds.bottom().as_f32() <= size.height.as_f32() + TOLERANCE;
                is_operable && !scrolls && !is_inside
            });
            let names = cut.map(|part| part.label().map(ToString::to_string).unwrap_or_default());
            names.collect()
        })
    }

    pub(super) fn bounds(&mut self, id: impl Into<ElementId>) -> Bounds<Pixels> {
        let id = id.into();
        self.act(|window, _| window.find(id).bounds())
    }

    /// Returns the place of an option of a choice.
    fn option_bounds(&mut self, choice: impl Into<ElementId>, index: usize) -> Bounds<Pixels> {
        let choice = choice.into();
        self.act(|window, _| window.within(choice).find(index).bounds())
    }
}

fn orders() -> Place {
    Place::new(PlaceKind::Collection, ["shop", "orders"])
}

#[gpui_kit::test]
fn the_commands_of_a_table_leave_space_for_its_name(cx: &mut TestAppContext) {
    let mut desk = Desk::new(cx);
    desk.open("staging", "customers");
    let whole = desk.bounds("place-name").size.width;
    desk.narrow();
    assert_eq!(desk.cut(), [""; 0]);
    // The text is larger, so a complete name needs more space.
    let name = desk.bounds("place-name");
    assert!(name.size.width > whole, "{name:?} {whole:?}");
    assert!(!name.intersects(&desk.option_bounds("view", 0)));
}

#[gpui_kit::test]
fn the_parts_of_a_collection_have_space(cx: &mut TestAppContext) {
    let mut desk = Desk::new(cx);
    desk.open_catalog();
    desk.open_place(CATALOG, &orders());
    let whole = desk.bounds("place-name").size.width;
    desk.narrow();
    assert_eq!(desk.cut(), [""; 0]);
    let name = desk.bounds("place-name");
    assert!(name.size.width > whole, "{name:?} {whole:?}");
    let condition = desk.bounds("condition");
    assert!(condition.size.width > READABLE_WIDTH, "{condition:?}");
    // The panel starts next to the condition, and must not cover the command.
    let command = desk.bounds("count");
    assert!(command.right() <= condition.right(), "{command:?}");
}

#[gpui_kit::test]
fn the_commands_of_an_editor_stay_in_the_window(cx: &mut TestAppContext) {
    let mut desk = Desk::new(cx);
    desk.narrow();
    desk.open_recommendations();
    desk.open_console(RECOMMENDATIONS, "RETURN 1");
    assert_eq!(desk.cut(), [""; 0]);
    desk.open_sql("staging", "BEGIN;");
    desk.press("cmd-enter");
    assert_eq!(desk.label("roll-back").as_deref(), Some("Roll back"));
    assert_eq!(desk.cut(), [""; 0]);
}

#[gpui_kit::test]
fn the_sides_of_a_comparison_do_not_overlap(cx: &mut TestAppContext) {
    let mut desk = Desk::new(cx);
    desk.narrow();
    desk.open("production", "customers");
    desk.open("staging", "products");
    desk.press("shift-cmd-d");
    assert_eq!(desk.cut(), [""; 0]);
    let left = desk.option_bounds(("source", 0_usize), 1);
    let right = desk.bounds(("compare-connection", 1_usize));
    assert!(!left.intersects(&right), "{left:?} {right:?}");
}

#[gpui_kit::test]
fn a_low_area_scrolls_to_the_whole_explanation(cx: &mut TestAppContext) {
    let mut desk = Desk::new(cx);
    desk.narrow();
    desk.open_sql("staging", "SELECT 1");
    let title = "The results appear here";
    desk.act(|window, cx| {
        window.scroll(title, ScrollDelta::Pixels(point(px(0.), -FAR)), cx);
    });
    let end = desk.bounds("explanation");
    assert!(end.bottom() <= MIN_WINDOW_SIZE.height, "{end:?}");
}

#[gpui_kit::test]
fn the_legend_does_not_cover_the_summary_of_a_picture(cx: &mut TestAppContext) {
    let mut desk = Desk::new(cx);
    desk.narrow();
    desk.open_recommendations();
    desk.open_console(
        RECOMMENDATIONS,
        "MATCH p = (c:Customer {name: \"Mina Sato\"})-[:BOUGHT]->(:Product)-[:IN_CATEGORY]->\
         (:Category) RETURN p",
    );
    desk.press("cmd-enter");
    desk.act(|_, _| {});
    let summary = desk.bounds("graph-summary");
    let legend = desk.bounds("legend");
    assert!(!summary.intersects(&legend), "{summary:?} {legend:?}");
}
