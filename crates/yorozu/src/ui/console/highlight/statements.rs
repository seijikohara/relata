//! The colors for the languages with statements like SQL: PartiQL of DynamoDB, and the Cassandra
//! Query Language.

use std::ops::Range;

use super::{Token, is_word, length, quoted};

/// The keywords of PartiQL in upper case.
const PARTIQL_KEYWORDS: &[&str] = &[
    "ALL",
    "AND",
    "ASC",
    "BETWEEN",
    "BY",
    "DELETE",
    "DESC",
    "EXISTS",
    "FROM",
    "IN",
    "INSERT",
    "INTO",
    "IS",
    "MODIFIED",
    "NEW",
    "NOT",
    "OLD",
    "OR",
    "ORDER",
    "REMOVE",
    "RETURNING",
    "SELECT",
    "SET",
    "UPDATE",
    "VALUE",
    "WHERE",
];
const PARTIQL_CONSTANTS: &[&str] = &["FALSE", "MISSING", "NULL", "TRUE"];

/// The keywords of the Cassandra Query Language in upper case.
const CQL_KEYWORDS: &[&str] = &[
    "ADD",
    "AGGREGATE",
    "ALL",
    "ALLOW",
    "ALTER",
    "AND",
    "APPLY",
    "AS",
    "ASC",
    "AUTHORIZE",
    "BATCH",
    "BEGIN",
    "BY",
    "CALLED",
    "CLUSTERING",
    "COLUMNFAMILY",
    "COMPACT",
    "CONTAINS",
    "COUNTER",
    "CREATE",
    "CUSTOM",
    "DELETE",
    "DESC",
    "DESCRIBE",
    "DISTINCT",
    "DROP",
    "EXECUTE",
    "EXISTS",
    "FILTERING",
    "FROM",
    "FROZEN",
    "FULL",
    "FUNCTION",
    "FUNCTIONS",
    "GRANT",
    "GROUP",
    "IF",
    "IN",
    "INDEX",
    "INSERT",
    "INTO",
    "IS",
    "JSON",
    "KEY",
    "KEYS",
    "KEYSPACE",
    "KEYSPACES",
    "LANGUAGE",
    "LIKE",
    "LIMIT",
    "LIST",
    "LOGIN",
    "MATERIALIZED",
    "MODIFY",
    "NORECURSIVE",
    "NOSUPERUSER",
    "NOT",
    "OF",
    "ON",
    "OR",
    "ORDER",
    "PARTITION",
    "PASSWORD",
    "PER",
    "PERMISSION",
    "PERMISSIONS",
    "PRIMARY",
    "RENAME",
    "REPLACE",
    "RETURNS",
    "REVOKE",
    "ROLE",
    "ROLES",
    "SELECT",
    "SET",
    "STATIC",
    "SUPERUSER",
    "TABLE",
    "TABLES",
    "TIMESTAMP",
    "TO",
    "TRIGGER",
    "TRUNCATE",
    "TTL",
    "TYPE",
    "TYPES",
    "UNLOGGED",
    "UPDATE",
    "USE",
    "USER",
    "USERS",
    "USING",
    "VALUES",
    "VIEW",
    "WHERE",
    "WITH",
];
const CQL_CONSTANTS: &[&str] = &["FALSE", "INFINITY", "NAN", "NULL", "TRUE"];
/// The numbers of the hexadecimal digits in the parts of a UUID.
const UUID_PARTS: [usize; 5] = [8, 4, 4, 4, 12];
/// The sign around a text of Cassandra that contains quotation marks.
const LONG_QUOTE: &str = "$$";

/// The differences between the languages.
struct Rules {
    /// The signs that start a comment until the end of the line.
    comments: &'static [&'static str],
    /// The style of a text in double quotes.
    double_quotes: &'static str,
    /// Whether a backslash belongs to the next character in double quotes, as in JSON.
    has_escapes: bool,
    /// Whether the language has a UUID without quotation marks.
    has_uuids: bool,
    /// Returns the style of the word at a range.
    word: fn(&str, Range<usize>) -> Option<&'static str>,
}

/// Finds the parts of PartiQL, and of the operations of DynamoDB with a body in JSON.
pub(super) fn partiql(text: &str) -> Vec<Token> {
    let rules = Rules {
        comments: &["--"],
        double_quotes: "string",
        has_escapes: true,
        has_uuids: false,
        word: partiql_word,
    };
    scan(text, &rules)
}

/// Finds the parts of the Cassandra Query Language. Double quotes contain a name.
pub(super) fn cql(text: &str) -> Vec<Token> {
    let rules = Rules {
        comments: &["--", "//"],
        double_quotes: "property",
        has_escapes: false,
        has_uuids: true,
        word: cql_word,
    };
    scan(text, &rules)
}

/// Finds the parts of a text. A quotation mark inside a text appears two times, so the scan finds
/// two texts without a space between them.
fn scan(text: &str, rules: &Rules) -> Vec<Token> {
    let mut tokens: Vec<Token> = Vec::new();
    let mut position = 0;
    while let Some(first) = text[position..].chars().next() {
        let rest = &text[position..];
        let uuid = uuid(rest).filter(|_| rules.has_uuids);
        let (size, name) = match first {
            _ if let Some(size) = uuid => (size, Some("number")),
            _ if rules.comments.iter().any(|sign| rest.starts_with(sign)) => {
                (length(rest, |part| part != '\n'), Some("comment"))
            }
            '/' if rest.starts_with("/*") => {
                let end = rest[2..].find("*/").map(|end| end + 4);
                (end.unwrap_or(rest.len()), Some("comment"))
            }
            '$' if rest.starts_with(LONG_QUOTE) => {
                let end = rest[LONG_QUOTE.len()..].find(LONG_QUOTE);
                let end = end.map(|end| end + LONG_QUOTE.len() * 2);
                (end.unwrap_or(rest.len()), Some("string"))
            }
            '\'' => (quoted(rest, false), Some("string")),
            '"' => (quoted(rest, rules.has_escapes), Some(rules.double_quotes)),
            digit if digit.is_ascii_digit() => {
                let is_number = |part: char| part.is_ascii_alphanumeric() || part == '.';
                (length(rest, is_number), Some("number"))
            }
            letter if is_word(letter) => {
                let size = length(rest, is_word);
                (size, (rules.word)(text, position..position + size))
            }
            other => (other.len_utf8(), None),
        };
        if let Some(name) = name {
            tokens.push((position..position + size, name));
        }
        position += size;
    }
    tokens
}

/// Returns the length of the UUID at the start of a text.
fn uuid(text: &str) -> Option<usize> {
    let mut end = 0;
    for (index, size) in UUID_PARTS.into_iter().enumerate() {
        if index > 0 {
            end += text[end..].starts_with('-').then_some(1)?;
        }
        let part = length(&text[end..], is_word);
        let digits = &text[end..end + part];
        end += (part == size && digits.bytes().all(|byte| byte.is_ascii_hexdigit()))
            .then_some(size)?;
    }
    Some(end)
}

fn partiql_word(text: &str, range: Range<usize>) -> Option<&'static str> {
    if is_operation(text, &range) {
        return Some("function");
    }
    word(text, range, PARTIQL_KEYWORDS, PARTIQL_CONSTANTS)
}

fn cql_word(text: &str, range: Range<usize>) -> Option<&'static str> {
    word(text, range, CQL_KEYWORDS, CQL_CONSTANTS)
}

/// Returns whether a word is the name of an operation, such as `DescribeTable`. The name starts
/// a line, and has small and capital letters.
fn is_operation(text: &str, range: &Range<usize>) -> bool {
    let line = text[..range.start].rsplit('\n').next().unwrap_or_default();
    let mut letters = text[range.clone()].chars();
    line.trim().is_empty()
        && letters.next().is_some_and(char::is_uppercase)
        && letters.next().is_some_and(char::is_lowercase)
        && letters.any(char::is_uppercase)
}

fn word(
    text: &str,
    range: Range<usize>,
    keywords: &[&str],
    constants: &[&str],
) -> Option<&'static str> {
    let word = text[range.clone()].to_ascii_uppercase();
    if constants.contains(&word.as_str()) {
        Some("constant")
    } else if keywords.contains(&word.as_str()) {
        Some("keyword")
    } else if text[range.end..].starts_with('(') {
        Some("function")
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parts(text: &str, tokens: &[Token]) -> Vec<(String, &'static str)> {
        let tokens = tokens.iter();
        tokens
            .map(|(range, name)| (text[range.clone()].to_owned(), *name))
            .collect()
    }

    #[test]
    fn partiql_has_statements_and_operations() {
        let text = "-- all\nselect * FROM \"orders\" WHERE contains(\"note\", 'it''s') AND total = \
                    12.5;\nDescribeTable {\"TableName\": \"a\\\"b\"} /* x */ Size IS MISSING";
        let expected = [
            ("-- all", "comment"),
            ("select", "keyword"),
            ("FROM", "keyword"),
            ("\"orders\"", "string"),
            ("WHERE", "keyword"),
            ("contains", "function"),
            ("\"note\"", "string"),
            ("'it'", "string"),
            ("'s'", "string"),
            ("AND", "keyword"),
            ("12.5", "number"),
            ("DescribeTable", "function"),
            ("\"TableName\"", "string"),
            ("\"a\\\"b\"", "string"),
            ("/* x */", "comment"),
            ("IS", "keyword"),
            ("MISSING", "constant"),
        ];
        let expected = expected.map(|(part, name)| (part.to_owned(), name));
        assert_eq!(parts(text, &partiql(text)), expected);
    }

    #[test]
    fn cql_has_names_and_long_texts() {
        let text = "// all\nUPDATE shop.\"Orders\" SET note = $$it's; --$$ WHERE id = now() IF \
                    EXISTS; -- end";
        let expected = [
            ("// all", "comment"),
            ("UPDATE", "keyword"),
            ("\"Orders\"", "property"),
            ("SET", "keyword"),
            ("$$it's; --$$", "string"),
            ("WHERE", "keyword"),
            ("now", "function"),
            ("IF", "keyword"),
            ("EXISTS", "keyword"),
            ("-- end", "comment"),
        ];
        let expected = expected.map(|(part, name)| (part.to_owned(), name));
        assert_eq!(parts(text, &cql(text)), expected);
    }

    #[test]
    fn a_uuid_is_one_value() {
        let text = "WHERE id IN (6774a1c0-0000-4000-8000-00000000000F,a774a1c0-beef-4e10-8000-\
                    000000000001) AND a = 6774a1c0-1 AND b = 6774a1c0-0000-4000-8000-000000000000x \
                    AND c = あ774a1c0-0000-4000-8000-00000000000";
        let values: Vec<_> = parts(text, &cql(text))
            .into_iter()
            .filter(|(_, name)| *name != "keyword")
            .map(|(part, _)| part)
            .collect();
        let expected = [
            "6774a1c0-0000-4000-8000-00000000000F",
            "a774a1c0-beef-4e10-8000-000000000001",
            "6774a1c0",
            "1",
            "6774a1c0",
            "0000",
            "4000",
            "8000",
            "000000000000x",
            "0000",
            "4000",
            "8000",
            "00000000000",
        ];
        assert_eq!(values, expected);
    }

    #[test]
    fn a_text_without_an_end_does_not_stop_the_scan() {
        for text in ["\"a", "/* a", "'あ", "$", "$$あ", "あ é", "\"\\", "-", "--"] {
            for tokens in [partiql(text), cql(text)] {
                assert!(
                    tokens
                        .iter()
                        .all(|(range, _)| text.get(range.clone()).is_some())
                );
            }
        }
    }
}
