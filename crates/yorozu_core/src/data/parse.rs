//! Reads the text of a value.
//!
//! The syntax contains JSON. It also accepts the forms that users copy from programs:
//! names without quotation marks, single quotation marks, comments, a comma at the end
//! of a list, `/pattern/i`, and calls such as `new Date("2026-12-31")`.

use std::ops::Range;

use super::{Data, Fields, Typed};

/// The deepest nesting. A deeper value could exhaust the memory of the thread.
const MAX_DEPTH: usize = 200;

/// Explains why a text is not a value.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
#[error("{message}")]
pub struct SyntaxProblem {
    /// The explanation. The text is ready for the user.
    pub message: String,
    /// The part of the text with the problem, in bytes.
    pub range: Range<usize>,
}

impl Data {
    /// Reads one value.
    ///
    /// # Errors
    ///
    /// Returns an error if the text is not a value, or if more text follows.
    pub fn parse(text: &str) -> Result<Self, SyntaxProblem> {
        let mut reader = Reader::new(text);
        let value = reader.value()?;
        reader.finish()?;
        Ok(value)
    }

    /// Reads the fields of a document. The braces around all fields can be missing, so
    /// the text `status: "open"` is valid. An empty text has no fields.
    ///
    /// # Errors
    ///
    /// Returns an error if the text contains something else.
    pub fn parse_fields(text: &str) -> Result<Fields, SyntaxProblem> {
        let mut reader = Reader::new(text);
        reader.skip_space();
        let fields = if reader.rest().starts_with('{') {
            reader.object()?
        } else {
            reader.fields(None)?
        };
        reader.finish()?;
        Ok(fields)
    }
}

/// Reads values from a position of a text.
pub(crate) struct Reader<'a> {
    text: &'a str,
    position: usize,
    depth: usize,
}

impl<'a> Reader<'a> {
    pub fn new(text: &'a str) -> Self {
        Self::at(text, 0)
    }

    /// Starts at a position in bytes.
    pub fn at(text: &'a str, position: usize) -> Self {
        Self {
            text,
            position,
            depth: 0,
        }
    }

    /// Returns the position in bytes.
    pub fn position(&self) -> usize {
        self.position
    }

    /// Returns the text that follows.
    pub fn rest(&self) -> &'a str {
        self.text.get(self.position..).unwrap_or_default()
    }

    /// Skips spaces, line breaks, and comments.
    pub fn skip_space(&mut self) {
        loop {
            let rest = self.rest();
            let space = rest.len() - rest.trim_start().len();
            self.position += space;
            let rest = self.rest();
            let comment = if rest.starts_with("//") {
                rest.find('\n').unwrap_or(rest.len())
            } else if let Some(comment) = rest.strip_prefix("/*") {
                comment.find("*/").map_or(rest.len(), |end| end + 4)
            } else {
                return;
            };
            self.position += comment;
        }
    }

    /// Skips a character if it follows.
    pub fn take(&mut self, character: char) -> bool {
        self.skip_space();
        let follows = self.rest().starts_with(character);
        if follows {
            self.position += character.len_utf8();
        }
        follows
    }

    /// Reads a name such as `$gt` or `ObjectId`.
    pub fn name(&mut self) -> Option<&'a str> {
        self.skip_space();
        let rest = self.rest();
        let is_part =
            |character: char| character.is_alphanumeric() || matches!(character, '_' | '$');
        if rest.starts_with(|character: char| character.is_ascii_digit()) {
            return None;
        }
        let end = rest
            .find(|character| !is_part(character))
            .unwrap_or(rest.len());
        self.position += end;
        (end > 0).then(|| &rest[..end])
    }

    /// Checks that no more text follows.
    pub fn finish(&mut self) -> Result<(), SyntaxProblem> {
        self.skip_space();
        if self.rest().is_empty() {
            return Ok(());
        }
        Err(self.problem("The text must end here"))
    }

    /// Creates a problem at the next character.
    pub fn problem(&self, message: impl Into<String>) -> SyntaxProblem {
        let length = self.rest().chars().next().map_or(0, char::len_utf8);
        SyntaxProblem {
            message: message.into(),
            range: self.position..self.position + length,
        }
    }

    /// Reads one value.
    pub fn value(&mut self) -> Result<Data, SyntaxProblem> {
        self.skip_space();
        if self.depth >= MAX_DEPTH {
            return Err(self.problem("The value has too many levels"));
        }
        self.depth += 1;
        let value = self.value_at_depth();
        self.depth -= 1;
        value
    }

    fn value_at_depth(&mut self) -> Result<Data, SyntaxProblem> {
        let Some(first) = self.rest().chars().next() else {
            return Err(self.problem("A value is missing at the end"));
        };
        match first {
            '{' => self.object().map(Data::Object),
            '[' => {
                self.position += 1;
                self.list(']').map(Data::Array)
            }
            '"' | '\'' => self.string(first).map(Data::Text),
            '/' => self.pattern(),
            '-' | '+' | '.' | '0'..='9' => self.number(),
            _ => self.word(),
        }
    }

    /// Reads the values between parentheses. The reader is at the first parenthesis.
    pub fn arguments(&mut self) -> Result<Vec<Data>, SyntaxProblem> {
        if !self.take('(') {
            return Err(self.problem("A parenthesis is missing"));
        }
        self.list(')')
    }

    fn list(&mut self, end: char) -> Result<Vec<Data>, SyntaxProblem> {
        let mut parts = Vec::new();
        while !self.take(end) {
            parts.push(self.value()?);
            if !self.take(',') && !self.follows(end) {
                return Err(self.problem(format!("A comma or {end} is missing")));
            }
        }
        Ok(parts)
    }

    fn follows(&mut self, character: char) -> bool {
        self.skip_space();
        self.rest().starts_with(character)
    }

    fn object(&mut self) -> Result<Fields, SyntaxProblem> {
        self.position += 1;
        self.fields(Some('}'))
    }

    /// Reads fields until a character, or until the end of the text.
    fn fields(&mut self, end: Option<char>) -> Result<Fields, SyntaxProblem> {
        let mut fields = Fields::new();
        loop {
            self.skip_space();
            match end {
                Some(end) if self.take(end) => return Ok(fields),
                None if self.rest().is_empty() => return Ok(fields),
                _ => {}
            }
            let name = self.field_name()?;
            if !self.take(':') {
                return Err(self.problem("A colon is missing after the name of the field"));
            }
            fields.push((name, self.value()?));
            let is_over = match end {
                Some(end) => self.follows(end),
                None => self.rest().trim_start().is_empty(),
            };
            if !self.take(',') && !is_over {
                let expected = end.map_or("A comma is missing".to_owned(), |end| {
                    format!("A comma or {end} is missing")
                });
                return Err(self.problem(expected));
            }
        }
    }

    fn field_name(&mut self) -> Result<String, SyntaxProblem> {
        if let Some(quote) = self
            .rest()
            .chars()
            .next()
            .filter(|c| matches!(c, '"' | '\''))
        {
            return self.string(quote);
        }
        if let Some(name) = self.name() {
            return Ok(name.to_owned());
        }
        let rest = self.rest();
        let digits = rest
            .find(|c: char| !c.is_ascii_digit())
            .unwrap_or(rest.len());
        if digits == 0 {
            return Err(self.problem("The name of a field is missing"));
        }
        self.position += digits;
        Ok(rest[..digits].to_owned())
    }

    fn string(&mut self, quote: char) -> Result<String, SyntaxProblem> {
        let start = self.position;
        self.position += 1;
        let mut text = String::new();
        loop {
            let rest = self.rest();
            let Some(character) = rest.chars().next() else {
                return Err(SyntaxProblem {
                    message: "The text has no quotation mark at its end".to_owned(),
                    range: start..start + 1,
                });
            };
            self.position += character.len_utf8();
            match character {
                '\\' => self.escape(&mut text)?,
                character if character == quote => return Ok(text),
                character => text.push(character),
            }
        }
    }

    /// Reads the characters after a backslash.
    fn escape(&mut self, text: &mut String) -> Result<(), SyntaxProblem> {
        let start = self.position - 1;
        let character = self.rest().chars().next();
        self.position += character.map_or(0, char::len_utf8);
        let value = match character {
            Some('n') => Some('\n'),
            Some('r') => Some('\r'),
            Some('t') => Some('\t'),
            Some('b') => Some('\u{8}'),
            Some('f') => Some('\u{c}'),
            Some('v') => Some('\u{b}'),
            Some('0') => Some('\0'),
            Some('x') => self.digits(2).and_then(char::from_u32),
            Some('u') => self.unicode(),
            // A backslash at the end of a line continues the text.
            Some('\n') => return Ok(()),
            // JSON permits this form of a slash. JavaScript permits all characters.
            other => other,
        };
        match value {
            Some(value) => {
                text.push(value);
                Ok(())
            }
            None => Err(SyntaxProblem {
                message: "The code after the backslash is not a character".to_owned(),
                range: start..self.position,
            }),
        }
    }

    /// Reads the digits of `\u`. Two codes together can describe one character.
    fn unicode(&mut self) -> Option<char> {
        if self.rest().starts_with('{') {
            let (digits, _) = self.rest()[1..].split_once('}')?;
            self.position += digits.len() + 2;
            return char::from_u32(u32::from_str_radix(digits, 16).ok()?);
        }
        let first = self.digits(4)?;
        if !(0xd800..0xdc00).contains(&first) {
            return char::from_u32(first);
        }
        if !self.rest().starts_with("\\u") {
            return None;
        }
        self.position += 2;
        let second = self.digits(4)?;
        let units = [u16::try_from(first).ok()?, u16::try_from(second).ok()?];
        char::decode_utf16(units).next()?.ok()
    }

    fn digits(&mut self, count: usize) -> Option<u32> {
        let digits = self.rest().get(..count)?;
        let is_valid = digits.bytes().all(|byte| byte.is_ascii_hexdigit());
        self.position += if is_valid { count } else { 0 };
        is_valid.then(|| u32::from_str_radix(digits, 16).ok())?
    }

    fn number(&mut self) -> Result<Data, SyntaxProblem> {
        let start = self.position;
        let rest = self.rest();
        let (sign, digits) = match rest.strip_prefix(['-', '+']) {
            Some(digits) if rest.starts_with('-') => ("-", digits),
            Some(digits) => ("", digits),
            None => ("", rest),
        };
        if let Some(name) = ["Infinity", "NaN"]
            .into_iter()
            .find(|name| digits.starts_with(name))
        {
            self.position += rest.len() - digits.len() + name.len();
            return Ok(Data::Number(format!("{sign}{name}")));
        }
        let is_part = |c: char| c.is_ascii_alphanumeric() || matches!(c, '.' | '_');
        let mut end = digits.find(|c| !is_part(c)).unwrap_or(digits.len());
        // The sign of an exponent.
        if digits[..end].ends_with(['e', 'E']) && digits[end..].starts_with(['-', '+']) {
            let tail = &digits[end + 1..];
            end += 1 + tail.find(|c| !is_part(c)).unwrap_or(tail.len());
        }
        self.position += rest.len() - digits.len() + end;
        let digits = &digits[..end];
        let (mantissa, exponent) = match digits.find(['e', 'E']) {
            Some(position) => digits.split_at(position),
            None => (digits, ""),
        };
        let (whole, fraction) = match mantissa.split_once('.') {
            Some((whole, fraction)) => (whole, Some(fraction)),
            None => (mantissa, None),
        };
        let is_number = |text: &str| !text.is_empty() && text.bytes().all(|b| b.is_ascii_digit());
        let is_valid = (is_number(whole) || (whole.is_empty() && fraction.is_some_and(is_number)))
            && fraction.is_none_or(|fraction| fraction.is_empty() || is_number(fraction))
            && (exponent.is_empty()
                || is_number(
                    exponent[1..]
                        .strip_prefix(['-', '+'])
                        .unwrap_or(&exponent[1..]),
                ));
        if !is_valid {
            return Err(SyntaxProblem {
                message: "The text is not a number".to_owned(),
                range: start..self.position,
            });
        }
        let whole = if whole.is_empty() { "0" } else { whole };
        let fraction = match fraction {
            Some("") => ".0".to_owned(),
            Some(fraction) => format!(".{fraction}"),
            None => String::new(),
        };
        Ok(Data::Number(format!("{sign}{whole}{fraction}{exponent}")))
    }

    /// Reads a regular expression such as `/^a/i`.
    fn pattern(&mut self) -> Result<Data, SyntaxProblem> {
        let start = self.position;
        let mut is_escaped = false;
        let mut is_in_class = false;
        let end = self.rest()[1..]
            .char_indices()
            .find_map(|(index, character)| {
                let is_end = character == '/' && !is_escaped && !is_in_class;
                match character {
                    '[' if !is_escaped => is_in_class = true,
                    ']' if !is_escaped => is_in_class = false,
                    _ => {}
                }
                is_escaped = character == '\\' && !is_escaped;
                is_end.then_some(index)
            });
        let Some(end) = end else {
            return Err(SyntaxProblem {
                message: "The regular expression has no slash at its end".to_owned(),
                range: start..start + 1,
            });
        };
        let pattern = self.rest()[1..=end].to_owned();
        self.position += end + 2;
        let rest = self.rest();
        let flags = rest
            .find(|c: char| !c.is_ascii_lowercase())
            .unwrap_or(rest.len());
        self.position += flags;
        Ok(Data::typed(
            "RegExp",
            [Data::Text(pattern), Data::text(&rest[..flags])],
        ))
    }

    /// Reads a literal, or the call of a type.
    fn word(&mut self) -> Result<Data, SyntaxProblem> {
        let start = self.position;
        let Some(mut name) = self.name() else {
            return Err(self.problem("No value starts with the character"));
        };
        match name {
            "null" => return Ok(Data::Null),
            "true" => return Ok(Data::Bool(true)),
            "false" => return Ok(Data::Bool(false)),
            "NaN" | "Infinity" => return Ok(Data::Number(name.to_owned())),
            "new" => name = self.name().unwrap_or_default(),
            _ => {}
        }
        if !name.is_empty() && self.follows('(') {
            return Ok(Data::Typed(Typed {
                name: name.to_owned(),
                arguments: self.arguments()?,
            }));
        }
        Err(SyntaxProblem {
            message: "A text needs quotation marks".to_owned(),
            range: start..self.position,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(text: &str) -> Data {
        Data::parse(text).unwrap_or_else(|problem| panic!("{text}: {problem:?}"))
    }

    fn problem(text: &str) -> (String, &str) {
        let problem = Data::parse(text).expect_err(text);
        (problem.message, &text[problem.range])
    }

    #[test]
    fn json_returns_the_same_text() {
        for text in [
            r#"{"a": [1, 2.50, -3e10, true, null], "b": {"c": "d\n"}}"#,
            "[]",
            "{}",
            "123456789012345678901234567890",
            r#""\u0007 é 😀""#,
            r#"[ObjectId("6774a1c0e5b2f3a4d5c6b7a8"), Timestamp(1, 2)]"#,
        ] {
            assert_eq!(parse(text).to_text(), text);
        }
    }

    #[test]
    fn the_pretty_text_has_the_same_value() {
        let text = r#"{"items": [{"name": "a", "price": Decimal128("1.10")}, []], "x": "y"}"#;
        let value = parse(text);
        assert_eq!(parse(&value.to_pretty_text()), value);
    }

    #[test]
    fn the_forms_of_a_program_are_valid() {
        let text = "{ // all open orders\n status: 'open', $or: [{ n: { $gt: 5. } }, ], 'a b': /x\\/[/]/i,\n\
                    /* since */ at: new Date(\"2026-12-31\"), 7: +.5, }";
        assert_eq!(
            parse(text).to_text(),
            "{\"status\": \"open\", \"$or\": [{\"n\": {\"$gt\": 5.0}}], \"a b\": \
             RegExp(\"x\\\\/[/]\", \"i\"), \"at\": Date(\"2026-12-31\"), \"7\": 0.5}"
        );
        assert_eq!(parse("-Infinity"), Data::Number("-Infinity".to_owned()));
        assert_eq!(parse("\"\\ud83d\\ude00\\x41\\u{42}\""), Data::text("😀AB"));
    }

    #[test]
    fn the_braces_of_a_filter_can_be_missing() {
        let fields = Data::parse_fields("status: 'open', n: {$gt: 5}").unwrap();
        let same = Data::parse_fields("{status: 'open', n: {$gt: 5}}").unwrap();
        assert_eq!(fields, same);
        assert_eq!(fields.len(), 2);
        assert_eq!(Data::parse_fields("  ").unwrap(), []);
        assert_eq!(Data::parse_fields("a: 1,").unwrap().len(), 1);
        let problem = Data::parse_fields("a: 1 b: 2").unwrap_err();
        assert_eq!(
            (problem.message.as_str(), problem.range),
            ("A comma is missing", 5..6)
        );
    }

    #[test]
    fn a_problem_has_a_position() {
        assert_eq!(
            problem("{a: open}"),
            ("A text needs quotation marks".into(), "open")
        );
        assert_eq!(problem("[1 2]"), ("A comma or ] is missing".into(), "2"));
        assert_eq!(
            problem("{a 1}").0,
            "A colon is missing after the name of the field"
        );
        assert_eq!(problem("\"abc").1, "\"");
        assert_eq!(
            problem("[1.2.3]"),
            ("The text is not a number".into(), "1.2.3")
        );
        assert_eq!(problem("1 2"), ("The text must end here".into(), "2"));
        assert_eq!(problem("").0, "A value is missing at the end");
        assert_eq!(problem("\"\\ud83d\"").1, "\\ud83d");
        assert_eq!(
            problem("/a").0,
            "The regular expression has no slash at its end"
        );
        assert_eq!(problem("}").0, "No value starts with the character");
        assert_eq!(problem("é/").1, "é");
    }

    #[test]
    fn a_deep_value_is_a_problem() {
        let text = "[".repeat(100_000);
        assert_eq!(problem(&text).0, "The value has too many levels");
        let text = format!("{}{}", "[".repeat(150), "]".repeat(150));
        assert_eq!(parse(&text).to_text(), text);
    }

    #[test]
    fn a_reader_continues_after_a_value() {
        let text = "db.orders.find({a: 1}, {b: 1}).sort({c: -1})";
        let mut reader = Reader::at(text, "db.orders.find".len());
        assert_eq!(reader.arguments().unwrap().len(), 2);
        assert!(reader.take('.'));
        assert_eq!(reader.name(), Some("sort"));
        assert_eq!(reader.arguments().unwrap()[0].to_text(), "{\"c\": -1}");
        assert!(reader.finish().is_ok());
    }
}
