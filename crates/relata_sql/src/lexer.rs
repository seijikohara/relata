//! Divides SQL text into tokens.

use crate::{
    Dialect, LineState, Token, TokenKind,
    token::{Open, Quote},
};

/// The word that ends a batch in a script for SQL Server.
const BATCH_SEPARATOR: &str = "GO";
/// The command that changes the delimiter in a script for MySQL.
const DELIMITER_COMMAND: &str = "DELIMITER";
/// The operators with more than one character, the longest first. PostgreSQL has
/// more operators, and lets a user add an operator.
const LONG_OPERATORS: [&str; 25] = [
    "<=>", "->>", "->", "::", ":=", "..", "<=", ">=", "<>", "!=", "==", "!<", "!>", "||", "&&",
    "<<", ">>", "+=", "-=", "*=", "/=", "%=", "&=", "|=", "^=",
];
/// The characters of an operator in PostgreSQL.
const POSTGRES_OPERATOR: &str = "+-*/<>=~!@#%^&|`?";

/// Divides the whole text into tokens. Unfinished text gives tokens too: a string
/// without an end continues to the end of the text.
#[must_use]
pub fn tokenize(dialect: Dialect, text: &str) -> Vec<Token> {
    Lexer::new(dialect, text, LineState::default()).collect()
}

/// Divides one line into tokens, and returns the state for the next line.
///
/// `state` is the result of the previous line, or the default for the first line.
/// The line may contain its line ending. The ranges count from the start of the
/// line. A string over several lines gives one token in each line.
#[must_use]
pub fn tokenize_line(dialect: Dialect, line: &str, state: &LineState) -> (Vec<Token>, LineState) {
    let mut lexer = Lexer::new(dialect, line, state.clone());
    let tokens = lexer.by_ref().collect();
    (tokens, lexer.state)
}

struct Lexer<'a> {
    dialect: Dialect,
    text: &'a str,
    position: usize,
    /// Only white space is between the start of the line and the position.
    is_first_in_line: bool,
    state: LineState,
}

impl Iterator for Lexer<'_> {
    type Item = Token;

    fn next(&mut self) -> Option<Token> {
        let start = self.position;
        if self.state.open != Open::Nothing && start < self.text.len() {
            let kind = self.continue_open();
            self.is_first_in_line = false;
            return Some(self.token(kind, start));
        }
        let rest = self.rest();
        let space = &rest[..rest.len() - rest.trim_start().len()];
        self.is_first_in_line |= space.contains('\n');
        let start = start + space.len();
        self.position = start;
        if start == self.text.len() {
            return None;
        }
        let kind = self.scan();
        self.is_first_in_line = false;
        Some(self.token(kind, start))
    }
}

impl<'a> Lexer<'a> {
    fn new(dialect: Dialect, text: &'a str, state: LineState) -> Self {
        Self {
            dialect,
            text,
            position: 0,
            is_first_in_line: true,
            state,
        }
    }

    fn token(&self, kind: TokenKind, start: usize) -> Token {
        Token {
            kind,
            range: start..self.position,
        }
    }

    fn rest(&self) -> &'a str {
        &self.text[self.position..]
    }

    /// Returns the byte at the distance from the position, or 0 after the end.
    fn peek(&self, distance: usize) -> u8 {
        let bytes = self.text.as_bytes();
        bytes.get(self.position + distance).copied().unwrap_or(0)
    }

    /// Moves over the text up to the end of the line.
    fn skip_line(&mut self) {
        let rest = self.rest();
        // PostgreSQL ends a comment at a carriage return too.
        let line = rest.split(['\n', '\r']).next().unwrap_or(rest);
        self.position += line.trim_end().len();
    }

    fn scan(&mut self) -> TokenKind {
        self.scan_separator()
            .or_else(|| self.scan_comment())
            .or_else(|| self.scan_quoted())
            .or_else(|| self.scan_parameter())
            .or_else(|| self.scan_number())
            .or_else(|| self.scan_word())
            .unwrap_or_else(|| self.scan_operator())
    }

    fn scan_separator(&mut self) -> Option<TokenKind> {
        if let Some(delimiter) = &self.state.delimiter {
            if self.rest().starts_with(&**delimiter) {
                self.position += delimiter.len();
                return Some(TokenKind::Separator);
            }
        } else if self.peek(0) == b';' {
            self.position += 1;
            return Some(TokenKind::Separator);
        }
        if !self.is_first_in_line {
            return None;
        }
        let line = self.rest().lines().next().unwrap_or_default();
        match self.dialect {
            Dialect::MySql => {
                let argument = strip_word(line, DELIMITER_COMMAND)?;
                let delimiter = argument.split_whitespace().next()?;
                self.state.delimiter = (delimiter != ";").then(|| delimiter.into());
                self.skip_line();
                Some(TokenKind::Command)
            }
            Dialect::SqlServer => {
                let argument = strip_word(line, BATCH_SEPARATOR)?;
                let count = argument.split("--").next().unwrap_or_default().trim_end();
                if !count.trim_start().bytes().all(|byte| byte.is_ascii_digit()) {
                    return None;
                }
                self.position += BATCH_SEPARATOR.len() + count.len();
                Some(TokenKind::Separator)
            }
            Dialect::Postgres | Dialect::Sqlite => None,
        }
    }

    fn scan_comment(&mut self) -> Option<TokenKind> {
        let is_mysql = self.dialect == Dialect::MySql;
        match (self.peek(0), self.peek(1)) {
            // MySQL reads "1--1" as an expression.
            (b'-', b'-') if !is_mysql || self.peek(2) <= b' ' => self.skip_line(),
            (b'#', _) if is_mysql => self.skip_line(),
            (b'/', b'*') if is_mysql && self.scan_conditional_start() => {}
            (b'/', b'*') => {
                self.position += 2;
                self.state.open = Open::Comment(1);
                self.continue_open();
            }
            (b'*', b'/') if self.state.in_conditional => {
                self.position += 2;
                self.state.in_conditional = false;
            }
            _ => return None,
        }
        Some(TokenKind::Comment)
    }

    /// Reads `/*!80000`, or `/*M!100100` of MariaDB. The server runs the text up to
    /// `*/`, so the text gives usual tokens.
    fn scan_conditional_start(&mut self) -> bool {
        let rest = self.rest();
        let Some(version) = ["/*!", "/*M!"]
            .iter()
            .find_map(|start| rest.strip_prefix(start))
        else {
            return false;
        };
        let after = version.trim_start_matches(|c: char| c.is_ascii_digit());
        self.position += rest.len() - after.len();
        self.state.in_conditional = true;
        true
    }

    fn scan_quoted(&mut self) -> Option<TokenKind> {
        let tag = dollar_tag(self.rest()).filter(|_| self.dialect == Dialect::Postgres);
        if let Some(tag) = tag {
            self.position += tag.len();
            self.state.open = Open::Dollar(tag.into());
        } else {
            let prefix = self.string_prefix_length();
            let quote = self.quote(prefix)?;
            self.position += prefix + 1;
            self.state.open = Open::Quoted(quote);
        }
        Some(self.continue_open())
    }

    /// Returns the length of a prefix such as `N` in `N'a'`.
    fn string_prefix_length(&self) -> usize {
        let is_quote = |byte| byte == b'\'';
        let first = self.peek(0).to_ascii_uppercase();
        let prefixes: &[u8] = match self.dialect {
            Dialect::MySql => b"NXB",
            Dialect::Postgres => b"EBXN",
            Dialect::Sqlite => b"X",
            Dialect::SqlServer => b"N",
        };
        if prefixes.contains(&first) && is_quote(self.peek(1)) {
            1
        } else if self.dialect == Dialect::Postgres
            && first == b'U'
            && self.peek(1) == b'&'
            && (is_quote(self.peek(2)) || self.peek(2) == b'"')
        {
            2
        } else {
            0
        }
    }

    /// Returns how the token ends that starts after the prefix.
    fn quote(&self, prefix: usize) -> Option<Quote> {
        use Dialect::{MySql, Postgres, SqlServer, Sqlite};
        let mark = self.peek(prefix);
        let string = Quote {
            kind: TokenKind::String,
            close: mark,
            doubles: true,
            backslash: self.dialect == MySql,
        };
        let name = Quote {
            kind: TokenKind::QuotedIdentifier,
            backslash: false,
            ..string
        };
        match (mark, self.dialect) {
            (b'\'', Postgres) => Some(Quote {
                backslash: prefix == 1 && self.peek(0).eq_ignore_ascii_case(&b'E'),
                ..string
            }),
            (b'\'', _) | (b'"', MySql) => Some(string),
            (b'"', _) | (b'`', MySql | Sqlite) => Some(name),
            (b'[', SqlServer | Sqlite) => Some(Quote {
                close: b']',
                doubles: self.dialect == SqlServer,
                ..name
            }),
            _ => None,
        }
    }

    /// Moves to the end of the open token, or to the end of the text.
    fn continue_open(&mut self) -> TokenKind {
        match std::mem::take(&mut self.state.open) {
            Open::Nothing => TokenKind::Operator,
            Open::Comment(depth) => {
                self.continue_comment(depth);
                TokenKind::Comment
            }
            Open::Quoted(quote) => {
                self.continue_quoted(quote);
                quote.kind
            }
            Open::Dollar(tag) => {
                if let Some(length) = self.rest().find(&*tag) {
                    self.position += length + tag.len();
                } else {
                    self.position = self.text.len();
                    self.state.open = Open::Dollar(tag);
                }
                TokenKind::String
            }
        }
    }

    fn continue_comment(&mut self, mut depth: u32) {
        let nests = matches!(self.dialect, Dialect::Postgres | Dialect::SqlServer);
        while self.position < self.text.len() {
            match (self.peek(0), self.peek(1)) {
                (b'*', b'/') => {
                    self.position += 2;
                    depth -= 1;
                    if depth == 0 {
                        return;
                    }
                }
                (b'/', b'*') if nests => {
                    self.position += 2;
                    depth += 1;
                }
                _ => self.position += 1,
            }
        }
        self.state.open = Open::Comment(depth);
    }

    fn continue_quoted(&mut self, quote: Quote) {
        while self.position < self.text.len() {
            let byte = self.peek(0);
            self.position += 1;
            if byte == b'\\' && quote.backslash {
                let escaped = self.rest().chars().next().map_or(0, char::len_utf8);
                self.position += escaped;
            } else if byte == quote.close {
                if !(quote.doubles && self.peek(0) == quote.close) {
                    return;
                }
                self.position += 1;
            }
        }
        self.state.open = Open::Quoted(quote);
    }

    fn scan_parameter(&mut self) -> Option<TokenKind> {
        use Dialect::{MySql, Postgres, SqlServer, Sqlite};
        let marks = match (self.peek(0), self.dialect) {
            (b'?', MySql | Sqlite) | (b'$', Postgres | Sqlite) => 1,
            (b':', Sqlite) => 1,
            (b'@', MySql | SqlServer) if self.peek(1) == b'@' => 2,
            (b'@', MySql | SqlServer | Sqlite) => 1,
            _ => return None,
        };
        let name = &self.rest()[marks..];
        let length = match (self.peek(0), self.dialect) {
            (b'?', MySql) => 0,
            (b'?', _) | (b'$', Postgres) => length_while(name, |c| c.is_ascii_digit()),
            _ => length_while(name, |c| self.continues_word(c)),
        };
        if length == 0 && self.peek(0) != b'?' {
            return None;
        }
        self.position += marks + length;
        Some(TokenKind::Parameter)
    }

    fn scan_number(&mut self) -> Option<TokenKind> {
        let starts_with_point = self.peek(0) == b'.';
        if !self.peek(usize::from(starts_with_point)).is_ascii_digit() {
            return None;
        }
        // "t.1st" is a name after a period in MySQL.
        if starts_with_point && self.follows_name() {
            return None;
        }
        let rest = self.rest();
        let is_radix = self.peek(0) == b'0' && matches!(self.peek(1) | 32, b'x' | b'b' | b'o');
        let length = if is_radix {
            length_while(rest, |c| c.is_ascii_alphanumeric() || c == '_')
        } else {
            decimal_length(rest)
        };
        let after = &rest[length..];
        if self.dialect == Dialect::MySql
            && !rest[..length].contains('.')
            && after.starts_with(|c| self.continues_word(c))
            && !self.starts_delimiter(self.position + length)
        {
            return None;
        }
        self.position += length;
        Some(TokenKind::Number)
    }

    fn scan_word(&mut self) -> Option<TokenKind> {
        let rest = self.rest();
        let start = self.position;
        // "END//" is a word and a delimiter.
        let length = rest
            .char_indices()
            .find(|(index, c)| !self.continues_word(*c) || self.starts_delimiter(start + index))
            .map_or(rest.len(), |(index, _)| index);
        if length == 0 {
            return None;
        }
        self.position += length;
        let is_qualified = start > 0 && self.text.as_bytes()[start - 1] == b'.';
        let is_qualifier = self.peek(0) == b'.' && !self.dialect.is_reserved(&rest[..length]);
        if !is_qualified && !is_qualifier && self.dialect.is_keyword(&rest[..length]) {
            Some(TokenKind::Keyword)
        } else {
            Some(TokenKind::Identifier)
        }
    }

    fn scan_operator(&mut self) -> TokenKind {
        let rest = self.rest();
        let long = LONG_OPERATORS
            .iter()
            .find(|operator| rest.starts_with(**operator))
            .map_or(1, |operator| operator.len());
        self.position += match (self.dialect, rest.chars().next()) {
            (Dialect::Postgres, _) => postgres_operator_length(rest).max(long),
            // The text may contain a character that no dialect uses.
            (_, first) => long.max(first.map_or(0, char::len_utf8)),
        };
        TokenKind::Operator
    }

    fn continues_word(&self, c: char) -> bool {
        c.is_alphanumeric()
            || c == '_'
            || !c.is_ascii() && !c.is_whitespace()
            || c == '$'
            || self.dialect == Dialect::SqlServer && matches!(c, '@' | '#')
    }

    /// Reports whether the delimiter that the script set is at the position.
    fn starts_delimiter(&self, position: usize) -> bool {
        let delimiter = self.state.delimiter.as_deref();
        delimiter.is_some_and(|delimiter| self.text[position..].starts_with(delimiter))
    }

    /// Reports whether a name or a closing mark is directly before the position.
    fn follows_name(&self) -> bool {
        self.text[..self.position].ends_with(|c| self.continues_word(c) || "`\"]".contains(c))
    }
}

/// Removes a word from the start of the line, in any case.
fn strip_word<'a>(line: &'a str, word: &str) -> Option<&'a str> {
    let (start, rest) = line.split_at_checked(word.len())?;
    let ends = rest.is_empty() || rest.starts_with(char::is_whitespace) || rest.starts_with("--");
    (start.eq_ignore_ascii_case(word) && ends).then_some(rest)
}

fn length_while(text: &str, matches: impl Fn(char) -> bool) -> usize {
    text.find(|c| !matches(c)).unwrap_or(text.len())
}

/// Returns the length of a number such as `1_000`, `1.5`, or `2e-3`.
fn decimal_length(text: &str) -> usize {
    let digits =
        |from: usize| from + length_while(&text[from..], |c| c.is_ascii_digit() || c == '_');
    let mut length = digits(0);
    // "1..10" is a range in PL/pgSQL.
    if text[length..].starts_with('.') && !text[length..].starts_with("..") {
        length = digits(length + 1);
    }
    if text[length..].starts_with(['e', 'E']) {
        let sign = usize::from(text[length + 1..].starts_with(['+', '-']));
        let exponent = length + 1 + sign;
        if text[exponent..].starts_with(|c: char| c.is_ascii_digit()) {
            length = digits(exponent);
        }
    }
    length
}

/// Returns the tag at the start of the text, such as `$$` or `$body$`.
fn dollar_tag(text: &str) -> Option<&str> {
    let name = text.strip_prefix('$')?;
    let length = length_while(name, |c| c.is_alphanumeric() || c == '_');
    let is_tag = name[length..].starts_with('$') && !name.starts_with(|c: char| c.is_ascii_digit());
    is_tag.then(|| &text[..length + 2])
}

/// Returns the length of an operator with the rules of PostgreSQL, or 0.
fn postgres_operator_length(text: &str) -> usize {
    let mut operator = &text[..length_while(text, |c| POSTGRES_OPERATOR.contains(c))];
    for comment in ["--", "/*"] {
        operator = operator.split(comment).next().unwrap_or(operator);
    }
    // "a=-1" has a sign after the operator, but "@-" is one operator.
    if !operator.contains(|c| "~!@#%^&|`?".contains(c)) {
        while operator.len() > 1 && operator.ends_with(['+', '-']) {
            operator = &operator[..operator.len() - 1];
        }
    }
    operator.len()
}

#[cfg(test)]
#[path = "lexer_tests.rs"]
mod tests;
