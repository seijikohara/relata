//! The text form of names and values, which can contain every byte.

use std::fmt::Write as _;

/// The part of a wrong form that an explanation shows. A byte has three characters.
const SHOWN_CHARACTERS: usize = 3;

/// Explains the text form below a field with one line.
pub const HINT: &str =
    r"Write a byte as \xff, a line break as \n, a tab as \t, and a backslash as \\.";
/// Explains the text form below a field with several lines.
pub const LINES_HINT: &str = r"Write a byte as \xff, and a backslash as \\.";

/// Writes bytes for a field with one line. [`read`] returns the same bytes.
pub fn write_line(bytes: &[u8]) -> String {
    write(bytes, |character| match character {
        '\n' => Some("\\n"),
        '\t' => Some("\\t"),
        '\r' => Some("\\r"),
        _ => None,
    })
}

/// Writes bytes for a field with several lines. [`read`] returns the same bytes.
pub fn write_lines(bytes: &[u8]) -> String {
    write(bytes, |character| match character {
        '\n' => Some("\n"),
        '\t' => Some("\t"),
        // A field would change the line break of another system.
        '\r' => Some("\\r"),
        _ => None,
    })
}

fn write(bytes: &[u8], replace: impl Fn(char) -> Option<&'static str>) -> String {
    let mut text = String::with_capacity(bytes.len());
    let add_byte = |text: &mut String, byte: u8| {
        // Writing to a text cannot fail.
        let _ = write!(text, "\\x{byte:02x}");
    };
    for chunk in bytes.utf8_chunks() {
        for character in chunk.valid().chars() {
            if character == '\\' {
                text.push_str("\\\\");
            } else if let Some(replacement) = replace(character) {
                text.push_str(replacement);
            } else if character.is_control() || matches!(character, '\u{2028}' | '\u{2029}') {
                let mut buffer = [0; 4];
                for byte in character.encode_utf8(&mut buffer).bytes() {
                    add_byte(&mut text, byte);
                }
            } else {
                text.push(character);
            }
        }
        for byte in chunk.invalid() {
            add_byte(&mut text, *byte);
        }
    }
    text
}

/// Reads the text of a field.
///
/// # Errors
///
/// Returns an explanation if a backslash starts no known form.
pub fn read(text: &str) -> Result<Vec<u8>, String> {
    let mut bytes = Vec::with_capacity(text.len());
    let mut parts = text.split('\\');
    bytes.extend_from_slice(parts.next().unwrap_or_default().as_bytes());
    while let Some(part) = parts.next() {
        let mut characters = part.chars();
        let byte = match characters.next() {
            // Two backslashes have an empty part between them.
            None => match parts.next() {
                Some(rest) => {
                    bytes.push(b'\\');
                    bytes.extend_from_slice(rest.as_bytes());
                    continue;
                }
                None => return Err(problem(part)),
            },
            Some('n') => b'\n',
            Some('r') => b'\r',
            Some('t') => b'\t',
            Some('x') => {
                let mut digit = || characters.next()?.to_digit(16);
                let byte = digit().zip(digit()).map(|(high, low)| high * 16 + low);
                match byte.and_then(|byte| u8::try_from(byte).ok()) {
                    Some(byte) => byte,
                    None => return Err(problem(part)),
                }
            }
            Some(_) => return Err(problem(part)),
        };
        bytes.push(byte);
        bytes.extend_from_slice(characters.as_str().as_bytes());
    }
    Ok(bytes)
}

fn problem(part: &str) -> String {
    let start: String = part.chars().take(SHOWN_CHARACTERS).collect();
    format!(r"\{start} is not a byte. Write a byte as \xff, and a backslash as \\.")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_byte_returns_from_both_fields() {
        let all: Vec<u8> = (0..=255).collect();
        let samples: [&[u8]; 9] = [
            b"",
            &all,
            "session:日本 \u{85}\u{2028}é".as_bytes(),
            br"C:\new\xff",
            b"\\",
            b"a\r\nb\tc\n",
            b"cache:\xff\x00\x9c",
            b"\xe6\x97",
            br#"{"a": "\u0007"}"#,
        ];
        for bytes in samples {
            assert_eq!(read(&write_line(bytes)).unwrap(), bytes);
            assert_eq!(read(&write_lines(bytes)).unwrap(), bytes);
            let line = write_line(bytes);
            assert!(!line.contains(char::is_control), "{line:?}");
            assert_eq!(write_line(&read(&line).unwrap()), line);
        }
    }

    #[test]
    fn a_field_shows_text_as_it_is() {
        assert_eq!(
            write_line("session:日本 'x'".as_bytes()),
            "session:日本 'x'"
        );
        assert_eq!(write_line(b"a\xff\n\\"), r"a\xff\n\\");
        assert_eq!(write_lines(b"a\n\tb\r"), "a\n\tb\\r");
        assert_eq!(read(r"\x4A\x4a").unwrap(), b"JJ");
    }

    #[test]
    fn another_character_after_a_backslash_is_a_problem() {
        for text in [r"\", r"\q", r"\x", r"\x1", r"\xg0", r"C:\data", r"\x+1"] {
            let problem = read(text).unwrap_err();
            assert!(problem.contains(r"\\"), "{problem}");
        }
    }
}
