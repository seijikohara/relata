//! Hides the passwords in the text of the console.

use std::{borrow::Cow, ops::Range};

use yorozu_sql::mask_addresses;

use super::{
    super::access::decode,
    scan::{Kind, LONG_QUOTE, Token, text_end, token_after},
};
use crate::store::mask::MASK;

/// The names of the fields with a secret.
const SECRETS: [&str; 5] = ["hash", "password", "password_hash", "secret", "token"];
/// The ends of more names, such as `new_password`, `openAI_key`, and `X-Api-Key`. A normal
/// field such as `primary_key` also matches, because a visible secret is worse.
const SECRET_ENDS: [&str; 11] = [
    "-key",
    "_key",
    "_password",
    "_secret",
    "_token",
    "accesskey",
    "apikey",
    "authorization",
    "passphrase",
    "privatekey",
    "secretkey",
];
/// The names of the objects that contain only secrets, for example in a connector for a
/// model. Their fields can have any name.
const SECRET_GROUPS: [&str; 2] = ["credential", "credentials"];

/// The largest number of comments and long texts inside of each other. The function reads a
/// text once for each level.
const MAX_LEVELS: usize = 8;

/// Replaces each password with a placeholder.
pub(super) fn mask_secrets(text: &str) -> String {
    // A secret parameter can contain the sign @, so its value has to go before the search for
    // the end of a password in an address.
    mask_addresses(&mask_values(text))
}

/// Hides the values of the fields and of the parameters with a secret.
fn mask_values(text: &str) -> String {
    let mut parts = secrets_of_values(text);
    parts.extend(secrets_of_paths(text));
    parts.sort_by_key(|range| range.start);
    let mut masked = String::with_capacity(text.len());
    let mut end = 0;
    for range in parts {
        if range.start >= end {
            masked.push_str(&text[end..range.start]);
            masked.push_str(MASK);
        }
        end = end.max(range.end);
    }
    masked.push_str(&text[end..]);
    masked
}

fn is_secret(name: &str) -> bool {
    let name = name.to_ascii_lowercase();
    // A setting can have the names of its groups before its own name.
    let last = name.rsplit('.').next().unwrap_or_default();
    SECRETS.contains(&last)
        || SECRET_ENDS.iter().any(|end| last.ends_with(end))
        || name.split('.').any(|part| SECRET_GROUPS.contains(&part))
}

fn is_group(name: &str) -> bool {
    let last = name.rsplit('.').next().unwrap_or_default();
    SECRET_GROUPS
        .iter()
        .any(|group| last.eq_ignore_ascii_case(group))
}

/// A part of a text with its own quotation marks.
struct Part {
    range: Range<usize>,
    /// The number of the parts around it.
    level: usize,
    /// Whether an object from [`SECRET_GROUPS`] contains the part.
    is_in_group: bool,
}

/// Finds the values of the fields with a secret, also in comments and in long texts.
fn secrets_of_values(text: &str) -> Vec<Range<usize>> {
    let mut found = Vec::new();
    // A comment and a long text are parts of their own, because their quotation marks do not
    // belong to the text around them.
    let mut open = vec![Part {
        range: 0..text.len(),
        level: 0,
        is_in_group: false,
    }];
    while let Some(Part {
        range: outer,
        level,
        is_in_group,
    }) = open.pop()
    {
        let part = &text[outer.clone()];
        if level > MAX_LEVELS {
            // A part without a colon has no field.
            found.extend(part.contains(':').then_some(outer));
            continue;
        }
        let mut position = 0;
        let mut before: Option<Token> = None;
        let mut is_value = false;
        // The number of the open objects, and the number outside of the current group.
        let mut depth = 0_usize;
        let mut group: Option<usize> = None;
        let mut starts_group = false;
        while let Some(token) = token_after(part, position) {
            position = token.range.end;
            if is_value
                && token.kind != Kind::Comment
                && let Some(end) = value_end(part, &token)
            {
                found.push(outer.start + token.range.start..outer.start + end);
                position = end;
                (before, is_value) = (None, false);
                continue;
            }
            if let Some(content) = content(part, &token) {
                let content = outer.start + content.start..outer.start + content.end;
                open.push(Part {
                    range: content,
                    level: level + 1,
                    is_in_group: is_in_group || group.is_some(),
                });
            }
            if token.kind != Kind::Comment {
                if token.is_sign('{') {
                    group = group.or(starts_group.then_some(depth));
                    depth += 1;
                } else if token.is_sign('}') {
                    depth = depth.saturating_sub(1);
                    group = group.filter(|outside| *outside < depth);
                }
                let name = before.filter(|_| token.is_sign(':'));
                let name = name.map(|name| name_before(part, &name));
                is_value = name
                    .as_ref()
                    .is_some_and(|name| is_in_group || group.is_some() || is_secret(name));
                starts_group = name.is_some_and(|name| is_group(&name));
                before = Some(token);
            }
        }
    }
    found
}

/// Returns the position of the text in a comment or in a long text.
fn content(text: &str, token: &Token) -> Option<Range<usize>> {
    let whole = &text[token.range.clone()];
    let content = match token.kind {
        Kind::Comment => {
            let is_sign = |sign: char| matches!(sign, '/' | '*' | '#') || sign.is_whitespace();
            whole.trim_start_matches(is_sign)
        }
        Kind::LongText => &whole[LONG_QUOTE.len()..],
        Kind::Text | Kind::Sign(_) => return None,
    };
    let start = token.range.end - content.len();
    let content = match token.kind {
        Kind::Comment if whole.starts_with("/*") => content.strip_suffix("*/").unwrap_or(content),
        Kind::Comment => content,
        // The quotation marks at the end would look like the next long text.
        _ => content.trim_end_matches('"'),
    };
    Some(start..start + content.len())
}

/// Returns the name that ends with a token. The user can have forgotten its quotation marks.
fn name_before<'a>(text: &'a str, token: &Token) -> Cow<'a, str> {
    match token.kind {
        Kind::Text => {
            let name = serde_json::from_str(&text[token.range.clone()]);
            name.map_or(Cow::Borrowed(token.content(text)), Cow::Owned)
        }
        Kind::Sign(_) => {
            let before = &text[..token.range.end];
            let is_name = |character: char| character.is_alphanumeric() || character == '_';
            let start = before.trim_end_matches(['\'', '`']);
            let name = start.trim_end_matches(is_name);
            Cow::Borrowed(&start[name.len()..])
        }
        Kind::LongText | Kind::Comment => Cow::Borrowed(""),
    }
}

/// Returns the end of the value that starts with a token. An object has names of its own, for
/// example in a mapping with a field `password`.
fn value_end(text: &str, first: &Token) -> Option<usize> {
    match first.kind {
        Kind::Sign('{' | '}' | ']' | ',') => return None,
        Kind::Sign(quote @ ('\'' | '`')) => {
            let rest = &text[first.range.start..];
            let end = text_end(rest, quote).or_else(|| rest.find('\n'));
            return Some(first.range.start + end.unwrap_or(rest.len()));
        }
        Kind::Sign(_) => {}
        Kind::Text | Kind::LongText | Kind::Comment => return Some(first.range.end),
    }
    // A list, a number, or a text without its quotation marks.
    let is_list = first.is_sign('[');
    let mut depth = usize::from(is_list);
    let mut end = first.range.end;
    while let Some(token) = token_after(text, end) {
        if depth == 0 && text[end..token.range.start].contains('\n') {
            break;
        }
        match token.kind {
            Kind::Sign('{' | '[') => depth += 1,
            Kind::Sign('}' | ']') if depth > 0 => depth -= 1,
            Kind::Sign('}' | ']' | ',') if depth == 0 => break,
            _ => {}
        }
        end = token.range.end;
        if is_list && depth == 0 {
            break;
        }
    }
    Some(end)
}

/// Finds the values of parameters such as `password=x`.
fn secrets_of_paths(text: &str) -> Vec<Range<usize>> {
    let is_end = |character: char| character.is_whitespace() || matches!(character, '&' | '"');
    let mut found = Vec::new();
    // The start of the current name, and the end of the last secret.
    let (mut start, mut end) = (0, 0);
    for (index, character) in text.char_indices() {
        let next = index + character.len_utf8();
        if character == '=' && index >= end {
            if is_secret(&decode(&text[start..index])) {
                let rest = &text[next..];
                end = next + rest.find(is_end).unwrap_or(rest.len());
                found.extend((end > next).then_some(next..end));
            }
            start = next;
        } else if character == '?' || is_end(character) {
            start = next;
        }
    }
    found
}

#[cfg(test)]
mod tests {
    use std::time::{Duration, Instant};

    use super::*;

    /// The time for one megabyte. The tests run without optimizations, and next to each
    /// other.
    const LIMIT: Duration = Duration::from_secs(2);

    #[test]
    fn a_password_never_stays_in_the_text() {
        for (text, expected) in [
            (
                "PUT /_security/user/a\n{\"password\" : \"x, \\\" y\", \"roles\": []}",
                "PUT /_security/user/a\n{\"password\" : <hidden>, \"roles\": []}",
            ),
            (
                "{\"password_hash\": \"$2\", \"hash\": \"$2\", \"secret\":\"a\"}",
                "{\"password_hash\": <hidden>, \"hash\": <hidden>, \"secret\":<hidden>}",
            ),
            (
                "{\"secret_key\": 12, \"access_key\": [\"a\", [\"b\"]], \"token\": true}",
                "{\"secret_key\": <hidden>, \"access_key\": <hidden>, \"token\": <hidden>}",
            ),
            (
                "{\"api_key\": {\"id\": \"a\", \"api_key\": \"b\"}}",
                "{\"api_key\": {\"id\": \"a\", \"api_key\": <hidden>}}",
            ),
            (
                "{\"new_password\": \"a\", \"xpack.a.secure_password\": \"b\"}",
                "{\"new_password\": <hidden>, \"xpack.a.secure_password\": <hidden>}",
            ),
            (
                "{\"p\\u0061ssword\": \"a\", \"PASSWORD\"\n: /* \"b\" */ \"\"\"c\n\"d\" \"\"\"}",
                "{\"p\\u0061ssword\": <hidden>, \"PASSWORD\"\n: /* \"b\" */ <hidden>}",
            ),
            (
                "# {\"password\": \"a\"}\n// \"password\": \"b\"\n/* \"token\": \"c\" */",
                "# {\"password\": <hidden>}\n// \"password\": <hidden>\n/* \"token\": <hidden> */",
            ),
            (
                "{\"a\": \"\"\"{\"password\": \"b\"}\"\"\"}",
                "{\"a\": \"\"\"{\"password\": <hidden>}\"\"\"}",
            ),
            (
                "{\"Authorization\": \"Bearer a\", \"X-Api-Key\": \"b\", \"proxy-authorization\": \"c\"}",
                "{\"Authorization\": <hidden>, \"X-Api-Key\": <hidden>, \"proxy-authorization\": <hidden>}",
            ),
            (
                "{\"openAI_key\": \"a\", \"apiKey\": \"b\", \"awsAccessKey\": \"c\", \"SECRETKEY\": \"d\"}",
                "{\"openAI_key\": <hidden>, \"apiKey\": <hidden>, \"awsAccessKey\": <hidden>, \"SECRETKEY\": <hidden>}",
            ),
            (
                "{\"privateKey\": \"a\", \"passphrase\": \"b\", \"ssl.key_passphrase\": \"c\"}",
                "{\"privateKey\": <hidden>, \"passphrase\": <hidden>, \"ssl.key_passphrase\": <hidden>}",
            ),
            // Every value of a credential is a secret, whatever its name is.
            (
                "{\"credential\": {\"user\": \"a\", \"more\": {\"n\": 1, \"b\": [\"c\", {\"d\": 2}]}}, \"e\": \"f\"}",
                "{\"credential\": {\"user\": <hidden>, \"more\": {\"n\": <hidden>, \"b\": <hidden>}}, \"e\": \"f\"}",
            ),
            (
                "{\"Credentials\": [\"a\", {\"b\": 1}], \"c\": 2}",
                "{\"Credentials\": <hidden>, \"c\": 2}",
            ),
            (
                "{\"credential\": /* x */ {/* \"a\": \"b\" */ \"c\": \"\"\"d\"\"\"}, \"credential.f\": 1, \"g\": 2}",
                "{\"credential\": /* x */ {/* \"a\": <hidden> */ \"c\": <hidden>}, \"credential.f\": <hidden>, \"g\": 2}",
            ),
            ("{\"credential\": \"a\"}", "{\"credential\": <hidden>}"),
            (
                "{credential: {a: 'b', c: d",
                "{credential: {a: <hidden>, c: <hidden>",
            ),
            // The user did not finish the text, or it is not JSON.
            ("{\"password\": \"a\n}", "{\"password\": <hidden>\n}"),
            ("{\"password\": \"\"\"a\nb", "{\"password\": <hidden>"),
            ("{password: 'a, b', c: 1}", "{password: <hidden>, c: 1}"),
            ("{'password': a}", "{'password': <hidden>}"),
            ("{password: 'a\\'b', c: 1}", "{password: <hidden>, c: 1}"),
            ("/* password: a */ {}", "/* password: <hidden> */ {}"),
            // The rest of a wrong value does not stay.
            (
                "{password: token: \"a,b\", c: 1}",
                "{password: <hidden>, c: 1}",
            ),
            (
                "{password: 'a\"b', token: \"c\"}",
                "{password: <hidden>, token: <hidden>}",
            ),
            ("{password: 'a token=b' }", "{password: <hidden> }"),
            (
                "/* don't \" */ {\"password\": \"a\"}",
                "/* don't \" */ {\"password\": <hidden>}",
            ),
            (
                "{\"password\": # \"token\": \"a\"\n \"b\"}",
                "{\"password\": # \"token\": <hidden>\n <hidden>}",
            ),
            (
                "GET /a?user=b&password=c%20d&token=e\n{}",
                "GET /a?user=b&password=<hidden>&token=<hidden>\n{}",
            ),
            (
                "PUT /_bulk\n{\"index\": {}}\n{\"password\": \"a\"}\n{\"password\": \"b\"}",
                "PUT /_bulk\n{\"index\": {}}\n{\"password\": <hidden>}\n{\"password\": <hidden>}",
            ),
        ] {
            assert_eq!(mask_secrets(text), expected);
        }
    }

    #[test]
    fn other_values_stay() {
        for text in [
            "{\"properties\": {\"password\": {\"type\": \"keyword\"}}}",
            "{\"tokenizer\": \"standard\", \"a\": \"password\", \"passwords\": \"b\"}",
            "GET /password/_search?q=password",
            "{\"key\": \"a\", \"keyword\": \"b\", \"monkey\": \"c\", \"credentialed\": {\"a\": 1}}",
            "{\"password\":",
            "{\"password\": }",
            "GET /a?password=",
        ] {
            assert_eq!(mask_secrets(text), text);
        }
    }

    #[test]
    fn an_address_keeps_no_password() {
        for (text, expected) in [
            (
                "GET https://elastic:x@es.example.com:9200/orders/_search\n{}",
                "GET https://elastic:<hidden>@es.example.com:9200/orders/_search\n{}",
            ),
            (
                "{\"remote\": {\"host\": \"http://a:x@b:9200\", \"username\": \"c\"}}",
                "{\"remote\": {\"host\": \"http://a:<hidden>@b:9200\", \"username\": \"c\"}}",
            ),
            (
                "PUT /_snapshot/b\n{\"settings\": {\"url\": \"https://a:x@y/z@b/c\"}}",
                "PUT /_snapshot/b\n{\"settings\": {\"url\": \"https://a:<hidden>@b/c\"}}",
            ),
            // JSON permits other forms of two signs.
            (
                "{\"url\": \"https:\\/\\/a:x\\\"y@b\", \"c\": \"d@e\"}",
                "{\"url\": \"https:\\/\\/a:<hidden>@b\", \"c\": \"d@e\"}",
            ),
            (
                "# https://a:x@b\n{\"a\": \"\"\"[\"ftp://:y@c\"]\"\"\"}",
                "# https://a:<hidden>@b\n{\"a\": \"\"\"[\"ftp://:<hidden>@c\"]\"\"\"}",
            ),
            (
                "GET https://a:x@b/c?password=d@e",
                "GET https://a:<hidden>@b/c?password=<hidden>",
            ),
        ] {
            assert_eq!(mask_secrets(text), expected);
        }
        for text in [
            "GET https://elastic@es.example.com:9200/orders/_search",
            "{\"host\": \"http://b:9200\", \"mail\": \"user@example.com\"}",
            "GET /users/_search?q=mail:user@example.com",
            "{\"query\": {\"term\": {\"mail\": \"a:user@example.com\"}}}",
        ] {
            assert_eq!(mask_secrets(text), text);
        }
    }

    /// Creates a text with one megabyte.
    fn long(part: &str) -> String {
        part.repeat((1 << 20) / part.len())
    }

    #[test]
    fn a_long_text_does_not_need_much_time() {
        for part in [
            "/*",
            "//",
            "# ",
            "# a",
            "/* a ",
            "\"\"\"",
            "\"\"\" # ",
            "[",
            "'",
            "\"",
            ":",
            "=",
            "a=",
            " ",
            "\n",
            "{\"a\": 1}, ",
        ] {
            let text = long(part);
            let start = Instant::now();
            assert!(mask_secrets(&text) == text, "{part}");
            assert!(start.elapsed() < LIMIT, "{part}: {:?}", start.elapsed());
        }
        for part in [
            "password=",
            "password:",
            "password: [",
            "password: 'a', ",
            "\"password\": \"a\", ",
            "# password: a",
            "/* \"token\": ",
            "\"\"\"password: a",
            "?password=a&",
            "://",
            "://a:b",
            "://a@b",
            "://a:b@c",
            "://a:b@c ",
        ] {
            let text = long(part);
            let start = Instant::now();
            assert!(mask_secrets(&text).contains(MASK), "{part}");
            assert!(start.elapsed() < LIMIT, "{part}: {:?}", start.elapsed());
        }
    }
}
