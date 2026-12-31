//! The keys in the smallest window with the largest text.

use gpui_kit::{Pixels, ScrollDelta, point, px};

use super::*;

const NOTHING: [&str; 0] = [];
/// The height of a line of a value with its distances.
const LINE: Pixels = px(32.);

#[gpui_kit::test]
fn the_name_and_the_commands_of_a_key_have_space(cx: &mut TestAppContext) {
    let mut desk = Browser::new(cx);
    desk.open_keys();
    desk.open_key("page:home");
    let whole = desk.bounds("key-name").size.width;
    desk.narrow();
    assert_eq!(desk.cut(), NOTHING);
    let name = desk.bounds("key-name");
    assert!(name.size.width > whole, "{name:?} {whole:?}");

    desk.edit_text("Winter");
    assert_eq!(desk.cut(), NOTHING);
}

#[gpui_kit::test]
fn the_elements_of_a_key_have_space(cx: &mut TestAppContext) {
    let mut desk = Browser::new(cx);
    desk.narrow();
    desk.open_keys();
    desk.open_key("events");
    desk.click("filter-elements");
    desk.write("a");
    // The note about the filter does not take the space of the field.
    assert!(desk.has("filter-note"));
    assert_eq!(desk.cut(), NOTHING);
    let field = desk.bounds("filter-elements");
    assert!(field.size.width > px(200.), "{field:?}");
}

#[gpui_kit::test]
fn the_value_of_an_element_is_below_the_elements(cx: &mut TestAppContext) {
    let mut desk = Browser::new(cx);
    desk.narrow();
    desk.open_keys();
    desk.open_key("ranking:products");
    desk.select_element(3, 0);
    desk.act(|window, cx| {
        window.scroll(
            "key-facts",
            ScrollDelta::Pixels(point(px(0.), -px(600.))),
            cx,
        );
    });
    // The first line of the value has space between the commands and the footer.
    let (button, footer) = (desk.bounds("save-value"), desk.bounds("value-footer"));
    assert!(
        button.bottom() + LINE < footer.top(),
        "{button:?} {footer:?}"
    );
    assert_eq!(desk.cut(), NOTHING);
}

#[gpui_kit::test]
fn the_buttons_of_a_review_stay_in_the_window(cx: &mut TestAppContext) {
    let mut desk = Browser::new(cx);
    desk.open_keys();
    desk.open_key("page:home");
    desk.edit_text("Winter");
    desk.narrow();
    desk.click("review");
    assert!(desk.has("apply-changes"));
    assert_eq!(desk.cut(), NOTHING);
}
