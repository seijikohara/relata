//! The user defaults of the app.

use objc2::AnyThread as _;
use objc2_foundation::{NSString, NSUserDefaults};

/// Reads a text from the user defaults.
pub fn read_text(key: &str) -> Option<String> {
    NSUserDefaults::standardUserDefaults()
        .stringForKey(&NSString::from_str(key))
        .map(|text| text.to_string())
}

/// Writes a text to the user defaults.
pub fn write_text(key: &str, text: &str) {
    let text = NSString::from_str(text);
    // SAFETY: The user defaults accept strings.
    unsafe {
        NSUserDefaults::standardUserDefaults()
            .setObject_forKey(Some(&text), &NSString::from_str(key));
    }
}

/// Copies the texts of another app that this app does not have. `domain` is the
/// identifier of the other app.
pub fn copy_missing_texts(domain: &str, keys: &[&str]) {
    let domain = NSString::from_str(domain);
    let Some(other) = NSUserDefaults::initWithSuiteName(NSUserDefaults::alloc(), Some(&domain))
    else {
        return;
    };
    for key in keys {
        let text = other.stringForKey(&NSString::from_str(key));
        if let Some(text) = text.filter(|_| read_text(key).is_none()) {
            write_text(key, &text.to_string());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_what_was_written() {
        // The tests have their own user defaults, because they have no bundle.
        const KEY: &str = "YorozuTest";
        write_text(KEY, "値 1");
        assert_eq!(read_text(KEY).as_deref(), Some("値 1"));
        NSUserDefaults::standardUserDefaults().removeObjectForKey(&NSString::from_str(KEY));
        assert_eq!(read_text(KEY), None);
    }

    #[test]
    fn copies_only_missing_texts() {
        const DOMAIN: &str = "io.github.seijikohara.yorozu-test-earlier";
        const KEYS: [&str; 2] = ["YorozuTestOwn", "YorozuTestMissing"];
        let domain = NSString::from_str(DOMAIN);
        let other =
            NSUserDefaults::initWithSuiteName(NSUserDefaults::alloc(), Some(&domain)).unwrap();
        for key in KEYS {
            let text = NSString::from_str("earlier");
            // SAFETY: The user defaults accept strings.
            unsafe { other.setObject_forKey(Some(&text), &NSString::from_str(key)) };
        }
        write_text(KEYS[0], "own");
        copy_missing_texts(DOMAIN, &KEYS);
        let texts = KEYS.map(read_text);
        for key in KEYS {
            NSUserDefaults::standardUserDefaults().removeObjectForKey(&NSString::from_str(key));
        }
        other.removePersistentDomainForName(&domain);
        assert_eq!(texts[0].as_deref(), Some("own"));
        assert_eq!(texts[1].as_deref(), Some("earlier"));
    }
}
