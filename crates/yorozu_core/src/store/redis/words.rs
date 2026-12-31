//! The text of commands, as `redis-cli` reads and writes it.

use std::{fmt::Write as _, ops::Range};

use crate::SyntaxProblem;

/// An argument of a command, or its name.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Word {
    /// The value without the quotation marks.
    pub bytes: Vec<u8>,
    /// The position in the line in bytes, with the quotation marks.
    pub range: Range<usize>,
}

impl Word {
    /// Returns whether the word is a keyword of a command. The case has no meaning.
    pub fn is(&self, keyword: &str) -> bool {
        self.bytes.eq_ignore_ascii_case(keyword.as_bytes())
    }
}

/// Reads the words of a line. Double quotation marks allow `\n`, `\xff`, and the other
/// escapes of `redis-cli`. Single quotation marks allow only `\'`.
pub(super) fn split(line: &str) -> Result<Vec<Word>, SyntaxProblem> {
    let bytes = line.as_bytes();
    let mut words = Vec::new();
    let mut position = 0;
    while let Some(byte) = bytes.get(position) {
        if byte.is_ascii_whitespace() {
            position += 1;
            continue;
        }
        let start = position;
        let mut word = Vec::new();
        while let Some(&byte) = bytes.get(position) {
            match byte {
                b'"' | b'\'' => position = quoted(line, position, &mut word)?,
                byte if byte.is_ascii_whitespace() => break,
                byte => {
                    word.push(byte);
                    position += 1;
                }
            }
        }
        words.push(Word {
            bytes: word,
            range: start..position,
        });
    }
    Ok(words)
}

/// Reads the words of a line without their positions. The rules for the quotation marks are the
/// ones of `redis-cli`.
///
/// # Errors
///
/// Returns the position of a quotation mark without an end, or without a space after it.
pub fn split_words(line: &str) -> Result<Vec<Vec<u8>>, SyntaxProblem> {
    let words = split(line)?.into_iter();
    Ok(words.map(|word| word.bytes).collect())
}

/// Reads the text in quotation marks, and returns the position after them.
fn quoted(line: &str, start: usize, word: &mut Vec<u8>) -> Result<usize, SyntaxProblem> {
    let bytes = line.as_bytes();
    let mark = bytes[start];
    let mut position = start + 1;
    while let Some(&byte) = bytes.get(position) {
        position += 1;
        if byte == mark {
            return match bytes.get(position) {
                Some(next) if !next.is_ascii_whitespace() => Err(SyntaxProblem {
                    message: "Add a space after the quotation mark.".to_owned(),
                    range: position - 1..position,
                }),
                _ => Ok(position),
            };
        }
        match (byte, bytes.get(position)) {
            (b'\\', Some(b'\'')) if mark == b'\'' => {
                word.push(b'\'');
                position += 1;
            }
            (b'\\', Some(&next)) if mark == b'"' => {
                position += 1;
                let code = bytes.get(position..position + 2).and_then(hexadecimal);
                word.push(match (next, code) {
                    (b'x', Some(code)) => {
                        position += 2;
                        code
                    }
                    (b'n', _) => b'\n',
                    (b'r', _) => b'\r',
                    (b't', _) => b'\t',
                    (b'a', _) => b'\x07',
                    (b'b', _) => b'\x08',
                    (other, _) => other,
                });
            }
            _ => word.push(byte),
        }
    }
    Err(SyntaxProblem {
        message: "The quotation mark has no end.".to_owned(),
        range: start..line.len(),
    })
}

fn hexadecimal(digits: &[u8]) -> Option<u8> {
    let digit = |digit: u8| char::from(digit).to_digit(16);
    let code = digit(digits[0])? * 16 + digit(digits[1])?;
    u8::try_from(code).ok()
}

/// Writes a word of a command as `redis-cli` reads it. The text has quotation marks only if it
/// needs them.
pub fn quote(bytes: &[u8]) -> String {
    let needs_marks = |character: char| {
        character.is_whitespace() || character.is_control() || "\"'\\#".contains(character)
    };
    match str::from_utf8(bytes) {
        Ok(text) if !text.is_empty() && !text.contains(needs_marks) => text.to_owned(),
        _ => format!("\"{}\"", escape(bytes)),
    }
}

/// Writes bytes as the text between double quotation marks.
pub fn escape(bytes: &[u8]) -> String {
    let mut text = String::with_capacity(bytes.len());
    // Writing into a text cannot fail.
    let code = |text: &mut String, byte: u8| {
        let _ = write!(text, "\\x{byte:02x}");
    };
    for chunk in bytes.utf8_chunks() {
        for character in chunk.valid().chars() {
            match character {
                '"' => text.push_str("\\\""),
                '\\' => text.push_str("\\\\"),
                '\n' => text.push_str("\\n"),
                '\r' => text.push_str("\\r"),
                '\t' => text.push_str("\\t"),
                character if character.is_control() => {
                    let mut buffer = [0; 4];
                    for byte in character.encode_utf8(&mut buffer).bytes() {
                        code(&mut text, byte);
                    }
                }
                character => text.push(character),
            }
        }
        for byte in chunk.invalid() {
            code(&mut text, *byte);
        }
    }
    text
}

/// Writes a command.
pub(super) fn join<'a>(words: impl IntoIterator<Item = &'a [u8]>) -> String {
    let words: Vec<String> = words.into_iter().map(quote).collect();
    words.join(" ")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn values(line: &str) -> Vec<Vec<u8>> {
        split_words(line).unwrap()
    }

    #[test]
    fn a_line_has_words_with_and_without_marks() {
        assert_eq!(
            values(r#"  SET "a b"	'it\'s \n' 日本 x"y" "\x00\xFf\n\"\q" "" "#),
            [
                b"SET".as_slice(),
                b"a b",
                b"it's \\n",
                "日本".as_bytes(),
                b"xy",
                b"\x00\xff\n\"q",
                b"",
            ]
        );
        assert_eq!(values(r#""\xzz""#), [b"xzz"]);
        assert_eq!(values(" "), [b""; 0]);
        assert_eq!(split("GET 'a b'").unwrap()[1].range, 4..9);
    }

    #[test]
    fn a_problem_has_a_position() {
        assert_eq!(split("GET \"a").unwrap_err().range, 4..6);
        assert_eq!(split("GET \"a\\").unwrap_err().range, 4..7);
        assert_eq!(split("GET 'a'b").unwrap_err().range, 6..7);
    }

    #[test]
    fn every_value_returns() {
        let all: Vec<u8> = (0..=u8::MAX).collect();
        let texts = [
            "", " ", "a", "a b", "日本", "\u{85}", "\u{3000}", "#1", "\\x41", "'\"\\'",
        ];
        let values = texts.iter().map(|text| text.as_bytes()).chain([
            all.as_slice(),
            b"\xe6\x97",
            b"\xff41",
        ]);
        for value in values {
            let words = split(&quote(value)).unwrap();
            assert_eq!(words.len(), 1, "{value:?}");
            assert_eq!(words[0].bytes, value);
        }
        assert_eq!(quote(b"user:1"), "user:1");
        assert_eq!(quote("日 本".as_bytes()), "\"日 本\"");
        assert_eq!(
            join([b"SET".as_slice(), b"a b", b"\xff"]),
            r#"SET "a b" "\xff""#
        );
    }
}
