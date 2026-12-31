//! The dialects of SQL, their words, and their quotation marks.

use crate::{functions, keywords};

/// The longest keyword is shorter than this number of bytes.
const LONGEST_KEYWORD: usize = 32;

/// The language of a database server.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Dialect {
    /// MySQL, MariaDB, and Aurora MySQL.
    MySql,
    /// PostgreSQL.
    Postgres,
    /// SQLite.
    Sqlite,
    /// SQL Server.
    SqlServer,
}

impl Dialect {
    /// Every dialect.
    pub const ALL: [Self; 4] = [Self::MySql, Self::Postgres, Self::Sqlite, Self::SqlServer];

    /// Lists the keywords in upper case, in alphabetical order.
    #[must_use]
    pub fn keywords(self) -> Vec<&'static str> {
        let mut words = [self.reserved_words(), self.other_words()].concat();
        words.sort_unstable();
        words
    }

    /// Lists the built-in functions that queries use often, in upper case and in
    /// alphabetical order.
    #[must_use]
    pub fn functions(self) -> Vec<&'static str> {
        let own = match self {
            Self::MySql => functions::MYSQL_FUNCTIONS,
            Self::Postgres => functions::POSTGRES_FUNCTIONS,
            Self::Sqlite => functions::SQLITE_FUNCTIONS,
            Self::SqlServer => functions::SQL_SERVER_FUNCTIONS,
        };
        let mut names = [functions::COMMON_FUNCTIONS, own].concat();
        names.sort_unstable();
        names
    }

    /// Reports whether the word has a meaning in the dialect, in any case.
    #[must_use]
    pub fn is_keyword(self, word: &str) -> bool {
        contains(self.reserved_words(), word) || contains(self.other_words(), word)
    }

    /// Reports whether the word cannot be a name without quotation marks.
    #[must_use]
    pub fn is_reserved(self, word: &str) -> bool {
        contains(self.reserved_words(), word)
    }

    /// Puts quotation marks around the name of a table, column, or other object.
    #[must_use]
    pub fn quote_identifier(self, name: &str) -> String {
        match self {
            Self::MySql => format!("`{}`", name.replace('`', "``")),
            Self::Postgres | Self::Sqlite => format!("\"{}\"", name.replace('"', "\"\"")),
            Self::SqlServer => format!("[{}]", name.replace(']', "]]")),
        }
    }

    /// Returns the name as a person writes it: with quotation marks only if the
    /// server reads the bare name in a different way.
    #[must_use]
    pub fn identifier(self, name: &str) -> String {
        // PostgreSQL changes a bare name to lower case.
        let is_letter = |c: char| match self {
            Self::Postgres => c.is_ascii_lowercase() || c == '_',
            _ => c.is_ascii_alphabetic() || c == '_',
        };
        let is_plain = name.starts_with(is_letter)
            && name.chars().all(|c| is_letter(c) || c.is_ascii_digit())
            && !self.is_keyword(name);
        if is_plain {
            name.to_owned()
        } else {
            self.quote_identifier(name)
        }
    }

    /// Removes the quotation marks of a name, also if the closing mark is missing.
    /// A bare name stays the same.
    #[must_use]
    pub fn unquote_identifier(self, text: &str) -> String {
        let marks = [('`', '`'), ('"', '"'), ('[', ']')];
        let Some((open, close)) = marks.into_iter().find(|(open, _)| text.starts_with(*open))
        else {
            return text.to_owned();
        };
        let name = &text[open.len_utf8()..];
        let name = name.strip_suffix(close).unwrap_or(name);
        // SQLite has no way to write a closing bracket in a name.
        if open == '[' && self == Self::Sqlite {
            name.to_owned()
        } else {
            name.replace(&format!("{close}{close}"), &close.to_string())
        }
    }

    /// Writes a value as a string literal.
    ///
    /// MySQL reads a backslash as an escape character. The result is wrong for a
    /// MySQL session with the mode `NO_BACKSLASH_ESCAPES`. PostgreSQL cannot store
    /// the character NUL, and rejects a literal that contains it.
    #[must_use]
    pub fn quote_string(self, value: &str) -> String {
        let doubled = value.replace('\'', "''");
        match self {
            Self::MySql => {
                let escaped = doubled.replace('\\', "\\\\").replace('\0', "\\0");
                format!("'{escaped}'")
            }
            // SQL Server replaces the other characters with "?" without the prefix.
            Self::SqlServer if !value.is_ascii() => format!("N'{doubled}'"),
            _ => format!("'{doubled}'"),
        }
    }

    fn reserved_words(self) -> &'static [&'static str] {
        match self {
            Self::MySql => keywords::MYSQL_RESERVED,
            Self::Postgres => keywords::POSTGRES_RESERVED,
            Self::Sqlite => keywords::SQLITE_RESERVED,
            Self::SqlServer => keywords::SQL_SERVER_RESERVED,
        }
    }

    fn other_words(self) -> &'static [&'static str] {
        match self {
            Self::MySql => keywords::MYSQL_OTHER,
            Self::Postgres => keywords::POSTGRES_OTHER,
            Self::Sqlite => keywords::SQLITE_OTHER,
            Self::SqlServer => keywords::SQL_SERVER_OTHER,
        }
    }
}

/// Finds a word in a sorted list of words in upper case, without an allocation.
/// The highlighting of each line calls the function for each word.
fn contains(words: &[&str], word: &str) -> bool {
    let mut buffer = [0; LONGEST_KEYWORD];
    let Some(upper) = buffer.get_mut(..word.len()) else {
        return false;
    };
    upper.copy_from_slice(word.as_bytes());
    upper.make_ascii_uppercase();
    words
        .binary_search_by(|candidate| candidate.as_bytes().cmp(upper))
        .is_ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_lists_are_sorted_and_have_no_duplicates() {
        for dialect in Dialect::ALL {
            for words in [dialect.keywords(), dialect.functions()] {
                assert!(words.is_sorted_by(|a, b| a < b), "{dialect:?}");
                assert!(words.iter().all(|word| word.len() < LONGEST_KEYWORD));
            }
            assert!(dialect.reserved_words().is_sorted());
            assert!(dialect.other_words().is_sorted());
        }
    }

    #[test]
    fn a_keyword_matches_in_any_case() {
        assert!(Dialect::MySql.is_keyword("Select"));
        assert!(Dialect::MySql.is_reserved("select"));
        assert!(!Dialect::Postgres.is_reserved("date"));
        assert!(!Dialect::Postgres.is_keyword("selected"));
        assert!(!Dialect::Postgres.is_keyword(&"select".repeat(10)));
        assert!(!Dialect::Postgres.is_keyword(""));
    }

    #[test]
    fn a_quoted_identifier_doubles_the_closing_mark() {
        assert_eq!(Dialect::MySql.quote_identifier("a`b"), "`a``b`");
        assert_eq!(Dialect::Postgres.quote_identifier("a\"b"), "\"a\"\"b\"");
        assert_eq!(Dialect::Sqlite.quote_identifier("a b"), "\"a b\"");
        assert_eq!(Dialect::SqlServer.quote_identifier("a[b]"), "[a[b]]]");
    }

    #[test]
    fn the_name_without_marks_is_the_original_name() {
        for dialect in Dialect::ALL {
            for name in ["a", "a b", "a`b", "a\"b", "a[b", ""] {
                let quoted = dialect.quote_identifier(name);
                assert_eq!(dialect.unquote_identifier(&quoted), name);
            }
            assert_eq!(dialect.unquote_identifier("a"), "a");
            assert_eq!(dialect.unquote_identifier("\"a"), "a");
        }
        assert_eq!(Dialect::SqlServer.unquote_identifier("[a]]b]"), "a]b");
    }

    #[test]
    fn a_plain_name_needs_no_quotation_marks() {
        assert_eq!(Dialect::Postgres.identifier("user_id2"), "user_id2");
        assert_eq!(Dialect::Postgres.identifier("userId"), "\"userId\"");
        assert_eq!(Dialect::MySql.identifier("userId"), "userId");
        assert_eq!(Dialect::MySql.identifier("order"), "`order`");
        assert_eq!(Dialect::MySql.identifier("rank"), "`rank`");
        assert_eq!(Dialect::Sqlite.identifier("2nd"), "\"2nd\"");
        assert_eq!(Dialect::SqlServer.identifier(""), "[]");
        assert_eq!(Dialect::MySql.identifier("名前"), "`名前`");
    }

    #[test]
    fn a_string_literal_keeps_the_value() {
        assert_eq!(Dialect::MySql.quote_string(r"it's C:\"), r"'it''s C:\\'");
        assert_eq!(Dialect::Postgres.quote_string(r"it's C:\"), r"'it''s C:\'");
        assert_eq!(Dialect::SqlServer.quote_string("a"), "'a'");
        assert_eq!(Dialect::SqlServer.quote_string("名前"), "N'名前'");
        assert_eq!(Dialect::Sqlite.quote_string(""), "''");
    }
}
