//! Files that other apps send.

use std::path::PathBuf;

use objc2_foundation::{NSString, NSURL};

/// Returns the path of a URL that starts with `file:`.
pub fn file_from_url(url: &str) -> Option<PathBuf> {
    let url = NSURL::URLWithString(&NSString::from_str(url))?;
    let path = url.isFileURL().then(|| url.path())??;
    Some(PathBuf::from(path.to_string()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_file_url_becomes_a_path() {
        assert_eq!(
            file_from_url("file:///Users/me/My%20shop.sqlite"),
            Some(PathBuf::from("/Users/me/My shop.sqlite"))
        );
        assert_eq!(file_from_url("https://example.com/shop"), None);
    }
}
