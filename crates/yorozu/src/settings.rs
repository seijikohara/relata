//! The settings of the app.
//!
//! macOS keeps the settings in the user defaults. The app reads them at the
//! start, and writes them after every change.

use gpui_kit::{App, Global, Pixels, component::Theme, px};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use yorozu_core::DEFAULT_LIMIT;

/// The key in the user defaults.
pub const KEY: &str = "settings";
/// The numbers of rows that the user can select for a page of a table.
pub const PAGE_SIZES: [usize; 3] = [200, 500, 1_000];
/// The numbers of rows that the user can select for a result.
pub const RESULT_LIMITS: [usize; 4] = [200, 1_000, 5_000, 10_000];
/// The text sizes in pixels, from the smallest to the largest.
pub const TEXT_SIZES: [u8; 9] = [12, 13, 14, 15, 16, 17, 18, 20, 22];
const DEFAULT_TEXT_SIZE: u8 = 16;
const DEFAULT_PAGE_SIZE: usize = 500;

/// The values that a user can change.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Values {
    /// The number of rows that the app reads at once from a table.
    pub page_size: usize,
    /// The number of rows after which a result pauses.
    pub result_limit: usize,
    /// Whether the command Format writes keywords in upper case.
    pub uppercase_keywords: bool,
    /// The size of the text in pixels.
    pub text_size: u8,
    /// Whether the window hides the connections.
    pub hides_sidebar: bool,
    /// Whether a table shows the values of the selected row.
    pub shows_inspector: bool,
}

/// The current settings.
#[derive(Debug)]
pub struct Settings {
    values: Values,
    is_saved: bool,
}

impl Global for Settings {}

impl Default for Values {
    fn default() -> Self {
        Self {
            page_size: DEFAULT_PAGE_SIZE,
            result_limit: DEFAULT_LIMIT,
            uppercase_keywords: true,
            text_size: DEFAULT_TEXT_SIZE,
            hides_sidebar: false,
            shows_inspector: true,
        }
    }
}

impl Values {
    /// Reads every value on its own. A value that another version of the app
    /// wrote must not reset all other values.
    fn read(text: &str) -> Self {
        let saved: Map<String, Value> = serde_json::from_str(text)
            .inspect_err(|error| log::warn!("the settings are not valid: {error}"))
            .unwrap_or_default();
        let mut values = Self::default();
        for (name, value) in saved {
            let Ok(Value::Object(mut fields)) = serde_json::to_value(&values) else {
                break;
            };
            fields.insert(name.clone(), value);
            match serde_json::from_value(Value::Object(fields)) {
                Ok(changed) => values = changed,
                Err(error) => log::warn!("the setting {name} is not valid: {error}"),
            }
        }
        values
    }

    /// Returns the size of a page. A damaged value must not read a whole table.
    pub fn page_size(&self) -> usize {
        self.page_size.clamp(1, PAGE_SIZES[PAGE_SIZES.len() - 1])
    }

    /// Returns the limit of a result.
    pub fn result_limit(&self) -> usize {
        self.result_limit
            .clamp(1, RESULT_LIMITS[RESULT_LIMITS.len() - 1])
    }

    /// Selects the next larger or smaller text.
    pub fn change_text_size(&mut self, is_larger: bool) {
        let larger = TEXT_SIZES.iter().find(|size| **size > self.text_size);
        let smaller = TEXT_SIZES.iter().rfind(|size| **size < self.text_size);
        if let Some(size) = if is_larger { larger } else { smaller } {
            self.text_size = *size;
        }
    }

    /// Selects the text size of a new installation.
    pub fn reset_text_size(&mut self) {
        self.text_size = DEFAULT_TEXT_SIZE;
    }

    fn text_size(&self) -> Pixels {
        // A damaged file must not make the window unusable.
        let limits = (TEXT_SIZES[0], TEXT_SIZES[TEXT_SIZES.len() - 1]);
        px(f32::from(self.text_size.clamp(limits.0, limits.1)))
    }
}

impl Settings {
    /// Reads the settings, and makes them available.
    pub fn load(cx: &mut App) {
        let values = yorozu_macos::read_text(KEY).map(|text| Values::read(&text));
        Self::install(values.unwrap_or_default(), true, cx);
    }

    /// Makes settings available that the app never saves.
    pub fn temporary(values: Values, cx: &mut App) {
        Self::install(values, false, cx);
    }

    fn install(values: Values, is_saved: bool, cx: &mut App) {
        apply_text_size(&values, cx);
        cx.set_global(Self { values, is_saved });
    }

    /// Returns the current values.
    pub fn get(cx: &App) -> &Values {
        &cx.global::<Self>().values
    }

    /// Changes the values, and saves them.
    pub fn update(cx: &mut App, change: impl FnOnce(&mut Values)) {
        let mut values = Self::get(cx).clone();
        change(&mut values);
        if values == *Self::get(cx) {
            return;
        }
        let is_saved = cx.global::<Self>().is_saved;
        if is_saved {
            match serde_json::to_string(&values) {
                Ok(text) => yorozu_macos::write_text(KEY, &text),
                Err(error) => log::error!("the settings are not saved: {error}"),
            }
        }
        apply_text_size(&values, cx);
        // The assignment informs the observers of the global.
        cx.set_global(Self { values, is_saved });
    }
}

fn apply_text_size(values: &Values, cx: &mut App) {
    let size = values.text_size();
    if cx.has_global::<Theme>() && Theme::global(cx).font_size != size {
        Theme::update(cx, |theme| theme.font_size = size);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_number_has_limits() {
        let mut values = Values::default();
        for _ in 0..20 {
            values.change_text_size(true);
        }
        assert_eq!(values.text_size, 22);
        for _ in 0..20 {
            values.change_text_size(false);
        }
        assert_eq!(values.text_size, 12);
        values.reset_text_size();
        assert_eq!(values.text_size, DEFAULT_TEXT_SIZE);
        values = Values {
            page_size: 0,
            result_limit: usize::MAX,
            text_size: 200,
            ..values
        };
        assert_eq!(values.text_size(), px(22.));
        assert_eq!(values.page_size(), 1);
        assert_eq!(values.result_limit(), 10_000);
    }

    #[test]
    fn missing_and_unknown_values_are_no_problem() {
        let expected = Values {
            hides_sidebar: true,
            ..Values::default()
        };
        let read = Values::read(r#"{"page_size":"all","hides_sidebar":true,"unknown":1}"#);
        assert_eq!(read, expected);
        assert_eq!(Values::read("{"), Values::default());
        let text = serde_json::to_string(&expected).unwrap();
        assert_eq!(Values::read(&text), expected);
    }
}
