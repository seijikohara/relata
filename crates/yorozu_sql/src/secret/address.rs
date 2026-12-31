//! Hides the passwords in addresses.

use std::ops::Range;

use super::{MASK, replace};

/// The signs between the colon after a scheme and the user. JSON permits the second form.
const SCHEME_ENDS: [&str; 2] = ["//", r"\/\/"];

/// Replaces the password in each address, such as `mongodb://app:secret@localhost`, with
/// `<hidden>`. All other text stays the same.
///
/// The text can be a command in any language, or a message of a server.
///
/// ```
/// use yorozu_sql::mask_addresses;
///
/// let masked = mask_addresses("GET https://app:secret@localhost/orders");
/// assert_eq!(masked, "GET https://app:<hidden>@localhost/orders");
/// ```
#[must_use]
pub fn mask_addresses(text: &str) -> String {
    replace(text, &passwords(text, Quotes::Escaped), MASK)
}

/// How a text in quotation marks contains the same quotation mark.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Quotes {
    /// After a backslash.
    Escaped,
    /// After a backslash, or twice as in SQL.
    Doubled,
}

/// Returns the positions of the passwords in the addresses, in their order.
pub(super) fn passwords(text: &str, quotes: Quotes) -> Vec<Range<usize>> {
    let mut found = Vec::new();
    let mut position = 0;
    while let Some(colon) = text[position..].find(':') {
        position += colon + 1;
        let after = &text[position..];
        let Some(signs) = SCHEME_ENDS.iter().find(|signs| after.starts_with(**signs)) else {
            continue;
        };
        let start = position + signs.len();
        position = start + address_end(&text[start..], quotes);
        // A password can contain the sign @ although the standard forbids it.
        let address = &text[start..position];
        let user = address.rfind('@').map(|end| &address[..end]);
        if let Some(user) = user
            && let Some(colon) = user.find(':')
        {
            found.push(start + colon + 1..start + user.len());
        }
    }
    found
}

/// Returns the end of the address at the start of a text. A quotation mark after a backslash
/// belongs to the address.
fn address_end(text: &str, quotes: Quotes) -> usize {
    let mut characters = text.char_indices().peekable();
    let mut is_escaped = false;
    while let Some((position, character)) = characters.next() {
        let was_escaped = std::mem::take(&mut is_escaped);
        is_escaped = character == '\\' && !was_escaped;
        if character.is_whitespace() {
            return position;
        }
        if !matches!(character, '"' | '\'' | '`') || was_escaped {
            continue;
        }
        let is_doubled = quotes == Quotes::Doubled
            && characters.next_if(|(_, next)| *next == character).is_some();
        if !is_doubled {
            return position;
        }
    }
    text.len()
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
    fn only_sql_doubles_a_quotation_mark() {
        let text = "'a://b:x''y@c'";
        assert_eq!(passwords(text, Quotes::Escaped), []);
        let password = Range { start: 7, end: 11 };
        assert_eq!(passwords(text, Quotes::Doubled), [password]);
        assert_eq!(passwords("'a://b:x', 'd@e'", Quotes::Doubled), []);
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
