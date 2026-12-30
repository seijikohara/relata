//! Reads and writes the fields of CSV and TSV.

/// The mark around a field.
const QUOTE: u8 = b'"';

/// A line of a file. A field in quotation marks can contain line breaks, so a
/// record can have several lines.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(super) struct Record {
    /// The number of the first line, starting at 1.
    pub line: u64,
    /// The fields. A field without a text and without quotation marks is `None`.
    pub fields: Vec<Option<String>>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum State {
    /// Before the first character of a field.
    Start,
    /// In a field without quotation marks.
    Plain,
    /// Between two quotation marks.
    Quoted,
    /// After a quotation mark that ends the field, or that is the first of two.
    Closed,
}

/// Divides a text into records. The text arrives in parts.
#[derive(Debug)]
pub(super) struct Parser {
    delimiter: u8,
    state: State,
    /// Whether the last byte was a carriage return that ended a record.
    is_after_return: bool,
    /// The number of the current line, starting at 1.
    line: u64,
    /// The line of the last opening quotation mark.
    quote_line: u64,
    field: Vec<u8>,
    record: Record,
}

impl Parser {
    pub fn new(delimiter: u8) -> Self {
        Self {
            delimiter,
            state: State::Start,
            is_after_return: false,
            line: 1,
            quote_line: 0,
            field: Vec::new(),
            record: Record {
                line: 1,
                fields: Vec::new(),
            },
        }
    }

    /// Reads the next part of the text, and adds the complete records.
    pub fn read(&mut self, text: &str, records: &mut Vec<Record>) {
        for &byte in text.as_bytes() {
            let is_second = std::mem::take(&mut self.is_after_return) && byte == b'\n';
            if is_second {
                continue;
            }
            let is_break = byte == b'\n' || byte == b'\r';
            match (self.state, byte) {
                (State::Quoted, QUOTE) => self.state = State::Closed,
                (State::Quoted, _) => {
                    // A line break counts once also if it has two characters.
                    self.line += u64::from(byte == b'\n');
                    self.field.push(byte);
                }
                (State::Closed, QUOTE) => {
                    self.field.push(QUOTE);
                    self.state = State::Quoted;
                }
                (State::Start, QUOTE) => {
                    self.quote_line = self.line;
                    self.state = State::Quoted;
                }
                (_, byte) if byte == self.delimiter => self.end_field(),
                _ if is_break => {
                    self.is_after_return = byte == b'\r';
                    self.end_record(records);
                    self.line += 1;
                    self.record.line = self.line;
                }
                // Some programs write a text behind the closing mark.
                (State::Closed | State::Plain, _) => self.field.push(byte),
                (State::Start, _) => {
                    self.field.push(byte);
                    self.state = State::Plain;
                }
            }
        }
    }

    /// Ends the text. Returns the line of the quotation mark that is still open.
    pub fn finish(mut self, records: &mut Vec<Record>) -> Result<(), u64> {
        if self.state == State::Quoted {
            return Err(self.quote_line);
        }
        // The last line usually ends with a line break.
        if self.state != State::Start || !self.record.fields.is_empty() {
            self.end_record(records);
        }
        Ok(())
    }

    fn end_field(&mut self) {
        let field = std::mem::take(&mut self.field);
        // The text was valid, and the delimiter is an ASCII character.
        let field = String::from_utf8(field).unwrap_or_default();
        let is_empty = std::mem::replace(&mut self.state, State::Start) == State::Start;
        self.record.fields.push((!is_empty).then_some(field));
    }

    fn end_record(&mut self, records: &mut Vec<Record>) {
        self.end_field();
        records.push(std::mem::take(&mut self.record));
    }
}

/// Adds a field to a line. `None` stands for NULL.
pub(super) fn write_field(line: &mut String, delimiter: u8, field: Option<&str>) {
    let Some(field) = field else {
        return;
    };
    let is_special = |byte: u8| byte == delimiter || matches!(byte, QUOTE | b'\n' | b'\r');
    let needs_quotes = field.is_empty()
        || field.starts_with(' ')
        || field.ends_with(' ')
        || field.bytes().any(is_special);
    if needs_quotes {
        line.push('"');
        line.push_str(&field.replace('"', "\"\""));
        line.push('"');
    } else {
        line.push_str(field);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Reads a text in parts of `size` characters.
    fn parse(text: &str, size: usize) -> Result<Vec<Record>, u64> {
        let mut parser = Parser::new(b',');
        let mut records = Vec::new();
        let characters: Vec<char> = text.chars().collect();
        for part in characters.chunks(size) {
            parser.read(&part.iter().collect::<String>(), &mut records);
        }
        parser.finish(&mut records).map(|()| records)
    }

    fn record(line: u64, fields: &[Option<&str>]) -> Record {
        let fields = fields.iter().map(|field| field.map(str::to_owned));
        Record {
            line,
            fields: fields.collect(),
        }
    }

    #[test]
    fn a_text_becomes_records() {
        let text = "a,\"b\"\"c\nd\",\r\n,\"\",é\n\n\"x\"y,1\"2\rlast";
        let expected = [
            record(1, &[Some("a"), Some("b\"c\nd"), None]),
            record(3, &[None, Some(""), Some("é")]),
            record(4, &[None]),
            record(5, &[Some("xy"), Some("1\"2")]),
            record(6, &[Some("last")]),
        ];
        for size in 1..=text.len() {
            assert_eq!(parse(text, size).unwrap(), expected, "{size}");
        }
        assert_eq!(parse("", 1), Ok(Vec::new()));
        assert_eq!(parse("a\n", 1), Ok(vec![record(1, &[Some("a")])]));
        assert_eq!(parse("a,", 1), Ok(vec![record(1, &[Some("a"), None])]));
    }

    #[test]
    fn an_open_quotation_mark_is_an_error() {
        assert_eq!(parse("a\n\"b\nc", 1), Err(2));
    }

    #[test]
    fn a_field_survives_the_file() {
        let fields = [
            None,
            Some(""),
            Some("a"),
            Some("a,b"),
            Some("\""),
            Some(" a"),
            Some("a "),
            Some("\r"),
            Some("a\r\nb"),
            Some("é"),
            Some("NULL"),
        ];
        let mut line = String::new();
        for (index, field) in fields.iter().enumerate() {
            if index > 0 {
                line.push(',');
            }
            write_field(&mut line, b',', *field);
        }
        assert_eq!(parse(&line, 3).unwrap(), [record(1, &fields)]);
    }
}
