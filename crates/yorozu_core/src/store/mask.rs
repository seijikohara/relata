//! Hides the passwords in the addresses that a command contains.

/// The same placeholder as in the SQL console. A text without quotation marks prevents
/// that a command from the history sets the placeholder as the password.
pub(super) const MASK: &str = "<hidden>";

/// The signs between the colon after a scheme and the user. JSON permits the second form.
const SCHEME_ENDS: [&str; 2] = ["//", r"\/\/"];

/// Hides the password in each address, such as `mongodb://app:secret@localhost`.
pub(super) fn mask_addresses(text: &str) -> String {
    let mut masked = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(colon) = rest.find(':') {
        let (before, after) = rest.split_at(colon + 1);
        masked.push_str(before);
        rest = after;
        let Some(signs) = SCHEME_ENDS.iter().find(|signs| after.starts_with(**signs)) else {
            continue;
        };
        masked.push_str(signs);
        let after = &after[signs.len()..];
        let (address, next) = after.split_at(address_end(after));
        rest = next;
        // A password can contain the sign @ although the standard forbids it.
        let user = address.rfind('@').map(|end| &address[..end]);
        match user.and_then(|user| Some((user, user.find(':')?))) {
            Some((user, colon)) => {
                masked.push_str(&address[..=colon]);
                masked.push_str(MASK);
                masked.push_str(&address[user.len()..]);
            }
            None => masked.push_str(address),
        }
    }
    masked.push_str(rest);
    masked
}

/// Returns the end of the address at the start of a text. A quotation mark after a backslash
/// belongs to the address.
fn address_end(text: &str) -> usize {
    let mut is_escaped = false;
    let end = text.find(|character: char| {
        let was_escaped = std::mem::take(&mut is_escaped);
        is_escaped = character == '\\' && !was_escaped;
        let is_quote = matches!(character, '"' | '\'' | '`');
        character.is_whitespace() || (is_quote && !was_escaped)
    });
    end.unwrap_or(text.len())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_address_keeps_no_password() {
        for (text, expected) in [
            ("a://b:x@c", "a://b:<hidden>@c"),
            ("a://:x@c d://e:y@f", "a://:<hidden>@c d://e:<hidden>@f"),
            ("a://b:x@y/z@c.d:1/e", "a://b:<hidden>@c.d:1/e"),
            ("'a://b:x:y@c', 'd@e'", "'a://b:<hidden>@c', 'd@e'"),
            (r#""a:\/\/b:x\"y@c""#, r#""a:\/\/b:<hidden>@c""#),
            (r#""a://b:x\\", "c@d""#, r#""a://b:x\\", "c@d""#),
        ] {
            assert_eq!(mask_addresses(text), expected);
        }
    }

    #[test]
    fn other_texts_stay() {
        for text in [
            "",
            ":",
            "a://",
            "a://b@c",
            "a://b:80/c",
            "a:b@c",
            "user@example.com",
            "a://b:80 c@d",
        ] {
            assert_eq!(mask_addresses(text), text);
        }
    }
}
