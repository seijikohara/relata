//! The colors and the text sizes.
//!
//! The file `theme.json` contains the colors of the components. This module adds
//! the colors that only a database client needs.

use gpui_kit::{
    App, Global, Hsla, Pixels, Rems, WindowAppearance,
    component::{ActiveTheme as _, Theme, ThemeConfig, ThemeMode, ThemeSet},
    px, rems, rgb,
};
use std::rc::Rc;

/// The text size of titles.
pub const TITLE: Rems = rems(1.0625);
/// The text size of lists and controls.
pub const BODY: Rems = rems(0.8125);
/// The text size of secondary information.
pub const CAPTION: Rems = rems(0.71875);

/// The height of the title bar. Its controls need more space than a title.
pub const TITLE_BAR_HEIGHT: Pixels = px(48.);

const THEMES: &str = include_str!("../assets/theme.json");
/// The number of colors that a user can give to a connection.
pub const CONNECTION_COLOR_COUNT: usize = 6;

/// The colors of connections: blue, teal, green, gold, rose, and slate.
const LIGHT_CONNECTIONS: [u32; CONNECTION_COLOR_COUNT] =
    [0x2F6FC4, 0x0E8784, 0x3A8A3F, 0xA97E0A, 0xC24A7A, 0x6B7385];
const DARK_CONNECTIONS: [u32; CONNECTION_COLOR_COUNT] =
    [0x7FB0F2, 0x4FC4BE, 0x7DCB82, 0xDDB84A, 0xEE8DB3, 0xA3ADC2];
/// The names of the colors for VoiceOver and for the tooltips.
pub const CONNECTION_COLOR_NAMES: [&str; CONNECTION_COLOR_COUNT] =
    ["Blue", "Teal", "Green", "Gold", "Rose", "Slate"];

/// Marks the changes that the database does not have yet. Nothing else uses this
/// color.
const LIGHT_PENDING: u32 = 0xA8420F;
const DARK_PENDING: u32 = 0xF5A06B;

/// The themes of the light and the dark appearance.
struct Themes {
    light: Rc<ThemeConfig>,
    dark: Rc<ThemeConfig>,
}

impl Global for Themes {}

/// Installs the colors, and follows the appearance of macOS.
///
/// Call the function once, after `gpui_kit::init`.
pub fn init(cx: &mut App) {
    let (light, dark) = load();
    cx.set_global(Themes {
        light: Rc::new(light),
        dark: Rc::new(dark),
    });
    apply(cx.window_appearance(), cx);
}

/// Changes the colors to an appearance.
pub fn apply(appearance: WindowAppearance, cx: &mut App) {
    let themes = cx.global::<Themes>();
    let (light, dark) = (themes.light.clone(), themes.dark.clone());
    Theme::update(cx, |theme| {
        theme.light_theme = light;
        theme.dark_theme = dark;
    });
    Theme::change(appearance, None, cx);
}

fn load() -> (ThemeConfig, ThemeConfig) {
    let set: ThemeSet = serde_json::from_str(THEMES).expect("the embedded themes are valid");
    let find = |mode| {
        set.themes
            .iter()
            .find(|theme| theme.mode == mode)
            .expect("the file contains both themes")
            .clone()
    };
    (find(ThemeMode::Light), find(ThemeMode::Dark))
}

/// Returns the color that the user gave to a connection.
pub fn connection_color(number: u8, cx: &App) -> Hsla {
    let colors = if cx.theme().is_dark() {
        DARK_CONNECTIONS
    } else {
        LIGHT_CONNECTIONS
    };
    rgb(colors[usize::from(number) % CONNECTION_COLOR_COUNT]).into()
}

/// Returns the color of changes that the database does not have yet.
pub fn pending_color(cx: &App) -> Hsla {
    rgb(if cx.theme().is_dark() {
        DARK_PENDING
    } else {
        LIGHT_PENDING
    })
    .into()
}

/// Returns the color of a protected connection.
pub fn protected_color(cx: &App) -> Hsla {
    cx.theme().yellow
}

#[cfg(test)]
mod tests {
    use gpui_kit::{Rgba, TestAppContext};

    use super::*;

    /// The contrast that WCAG 2.2 requires for text.
    const TEXT: f32 = 4.5;
    /// The contrast that WCAG 2.2 requires for graphical objects.
    const GRAPHICS: f32 = 3.;

    fn luminance(color: Hsla) -> f32 {
        let Rgba { r, g, b, .. } = color.into();
        let linear = |value: f32| {
            if value <= 0.039_28 {
                value / 12.92
            } else {
                ((value + 0.055) / 1.055).powf(2.4)
            }
        };
        0.212_6 * linear(r) + 0.715_2 * linear(g) + 0.072_2 * linear(b)
    }

    fn contrast(first: Hsla, second: Hsla) -> f32 {
        let (first, second) = (luminance(first), luminance(second));
        (first.max(second) + 0.05) / (first.min(second) + 0.05)
    }

    /// Returns the color that a person sees for a translucent color on a surface.
    fn composite(color: Hsla, surface: Hsla) -> Hsla {
        surface.blend(color)
    }

    #[gpui_kit::test]
    fn every_color_is_readable(cx: &mut TestAppContext) {
        cx.update(|cx| {
            gpui_kit::init(cx);
            init(cx);
            for appearance in [WindowAppearance::Light, WindowAppearance::Dark] {
                apply(appearance, cx);
                let theme = cx.theme();
                let surfaces = [
                    theme.background,
                    theme.sidebar,
                    theme.status_bar,
                    theme.list_hover,
                    composite(theme.list_active, theme.background),
                ];
                let texts = [
                    theme.foreground,
                    theme.muted_foreground,
                    theme.link,
                    theme.red,
                    theme.green,
                    theme.yellow,
                    theme.magenta,
                    pending_color(cx),
                ];
                for surface in surfaces {
                    for text in texts {
                        let contrast = contrast(text, surface);
                        assert!(
                            contrast >= TEXT,
                            "{appearance:?}: {text} on {surface} has {contrast:.2}"
                        );
                    }
                }
                // The tags and the alerts have a light background of their own color.
                let tinted = [
                    theme.danger,
                    theme.warning,
                    theme.red,
                    theme.green,
                    theme.yellow,
                    theme.blue,
                    theme.muted_foreground,
                    pending_color(cx),
                ];
                for color in tinted {
                    let background = composite(color.opacity(0.08), theme.background);
                    let contrast = contrast(color, background);
                    assert!(
                        contrast >= TEXT,
                        "{appearance:?}: a tag in {color} has {contrast:.2}"
                    );
                }
                assert!(contrast(theme.primary_foreground, theme.primary) >= TEXT);
                assert!(contrast(theme.danger_foreground, theme.danger) >= TEXT);
                for color in 0..CONNECTION_COLOR_COUNT as u8 {
                    let color = connection_color(color, cx);
                    assert!(contrast(color, theme.background) >= GRAPHICS);
                    assert!(contrast(color, theme.sidebar) >= GRAPHICS);
                }
            }
        });
    }
}
