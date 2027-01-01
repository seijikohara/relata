//! Writes names and texts for statements. No other module adds quotation marks.

/// The words that cannot be a name without quotation marks. The list also contains words that
/// only some versions reserve, because quotation marks do not change a name with small letters.
const RESERVED: &[&str] = &[
    "add",
    "allow",
    "alter",
    "and",
    "apply",
    "asc",
    "authorize",
    "batch",
    "begin",
    "between",
    "by",
    "column",
    "columnfamily",
    "commit",
    "create",
    "default",
    "delete",
    "desc",
    "describe",
    "drop",
    "else",
    "end",
    "entries",
    "execute",
    "from",
    "full",
    "grant",
    "if",
    "in",
    "index",
    "infinity",
    "insert",
    "into",
    "is",
    "keyspace",
    "let",
    "limit",
    "materialized",
    "mbean",
    "mbeans",
    "modify",
    "nan",
    "norecursive",
    "not",
    "null",
    "of",
    "on",
    "or",
    "order",
    "primary",
    "rename",
    "replace",
    "revoke",
    "schema",
    "select",
    "set",
    "table",
    "then",
    "to",
    "token",
    "transaction",
    "truncate",
    "unlogged",
    "unset",
    "update",
    "use",
    "using",
    "view",
    "where",
    "with",
];

/// Writes a name. A name with only small letters, digits, and `_` needs no quotation marks.
pub(super) fn name(name: &str) -> String {
    let is_part = |byte: u8| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'_';
    let is_plain = name.starts_with(|first: char| first.is_ascii_lowercase())
        && name.bytes().all(is_part)
        && !RESERVED.contains(&name);
    match is_plain {
        true => name.to_owned(),
        false => format!("\"{}\"", name.replace('"', "\"\"")),
    }
}

/// Writes a text.
pub(super) fn text(value: &str) -> String {
    format!("'{}'", value.replace('\'', "''"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_an_unusual_name_has_quotation_marks() {
        for plain in ["id", "order_items", "a1", "timestamp", "key"] {
            assert_eq!(name(plain), plain);
        }
        for (raw, quoted) in [
            ("Orders", "\"Orders\""),
            ("order", "\"order\""),
            ("1a", "\"1a\""),
            ("_a", "\"_a\""),
            ("", "\"\""),
            ("受注", "\"受注\""),
            ("a\"; DROP TABLE b --", "\"a\"\"; DROP TABLE b --\""),
        ] {
            assert_eq!(name(raw), quoted);
        }
    }

    #[test]
    fn a_text_stays_between_its_quotation_marks() {
        for (raw, quoted) in [
            ("a", "'a'"),
            ("", "''"),
            ("it's", "'it''s'"),
            ("'; DROP TABLE a; --", "'''; DROP TABLE a; --'"),
            ("a\n/* \\ 日本語 $$", "'a\n/* \\ 日本語 $$'"),
        ] {
            assert_eq!(text(raw), quoted);
        }
    }
}
