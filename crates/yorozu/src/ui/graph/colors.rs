//! The colors of the labels.
//!
//! The colors differ for people with a color vision deficiency if they are next to each
//! other in the list. A color repeats after eight labels, so the legend and the name in
//! the node always tell the label too.

use gpui_kit::{App, Hsla, component::ActiveTheme as _, rgb};

const COUNT: usize = 8;
/// Blue, orange, teal, gold, pink, green, violet, and red.
const LIGHT: [u32; COUNT] = [
    0x257DE0, 0xC9560F, 0x008F7C, 0xA87A00, 0xD2578C, 0x008A17, 0x6A4CE2, 0xCF3536,
];
const DARK: [u32; COUNT] = [
    0x338CED, 0xE76624, 0x00A888, 0xD28E05, 0xE24D8B, 0x0AAC23, 0x9887EF, 0xEB6263,
];
/// How much of the color fills a node. The text in the node stays readable.
const FILL: f32 = 0.14;

/// Returns the color of a label, or a gray color for a node without a label.
pub fn label_color(number: Option<usize>, cx: &App) -> Hsla {
    let colors = if cx.theme().is_dark() { DARK } else { LIGHT };
    match number {
        Some(number) => rgb(colors[number % COUNT]).into(),
        None => cx.theme().muted_foreground,
    }
}

/// Returns the color inside a node.
pub fn fill(color: Hsla, cx: &App) -> Hsla {
    cx.theme().background.blend(color.opacity(FILL))
}

#[cfg(test)]
mod tests {
    use gpui_kit::{Rgba, TestAppContext, WindowAppearance};

    use super::*;
    use crate::theme;

    /// The contrast that WCAG 2.2 requires for text.
    const TEXT: f32 = 4.5;
    /// The contrast that WCAG 2.2 requires for graphical objects.
    const GRAPHICS: f32 = 3.;

    fn luminance(color: Hsla) -> f32 {
        let Rgba { r, g, b, .. } = color.into();
        let linear = |value: f32| match value {
            value if value <= 0.039_28 => value / 12.92,
            value => ((value + 0.055) / 1.055).powf(2.4),
        };
        0.212_6 * linear(r) + 0.715_2 * linear(g) + 0.072_2 * linear(b)
    }

    fn contrast(first: Hsla, second: Hsla) -> f32 {
        let (first, second) = (luminance(first), luminance(second));
        (first.max(second) + 0.05) / (first.min(second) + 0.05)
    }

    #[gpui_kit::test]
    fn every_label_is_visible(cx: &mut TestAppContext) {
        cx.update(|cx| {
            gpui_kit::init(cx);
            theme::init(cx);
            for appearance in [WindowAppearance::Light, WindowAppearance::Dark] {
                theme::apply(appearance, cx);
                let numbers = (0..COUNT).map(Some).chain([None]);
                for number in numbers {
                    let color = label_color(number, cx);
                    let edge = contrast(color, cx.theme().background);
                    assert!(edge >= GRAPHICS, "{appearance:?}: {number:?} has {edge:.2}");
                    let text = contrast(cx.theme().foreground, fill(color, cx));
                    assert!(text >= TEXT, "{appearance:?}: {number:?} has {text:.2}");
                }
                assert_eq!(label_color(Some(COUNT), cx), label_color(Some(0), cx));
            }
        });
    }
}
