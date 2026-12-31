//! Reads and writes the words of a Redis command like `redis-cli`. The rules are a part of
//! `yorozu_core`, but the crate does not export them.

use std::fmt::Write as _;

/// Reads the words of a line. Returns `None` if a quotation mark has no end.
pub fn split(line: &str) -> Option<Vec<Vec<u8>>> {
    let mut words = Vec::new();
    let mut bytes = line.bytes().peekable();
    loop {
        while bytes.next_if(u8::is_ascii_whitespace).is_some() {}
        let Some(first) = bytes.peek().copied() else {
            return Some(words);
        };
        let mut word = Vec::new();
        if !matches!(first, b'"' | b'\'') {
            while let Some(byte) = bytes.next_if(|byte| !byte.is_ascii_whitespace()) {
                word.push(byte);
            }
            words.push(word);
            continue;
        }
        bytes.next();
        loop {
            match bytes.next()? {
                mark if mark == first => break,
                b'\\' if first == b'"' => word.push(match bytes.next()? {
                    b'x' => {
                        let mut digit = || char::from(bytes.next()?).to_digit(16);
                        u8::try_from(digit()? * 16 + digit()?).ok()?
                    }
                    b'n' => b'\n',
                    b'r' => b'\r',
                    b't' => b'\t',
                    other => other,
                }),
                byte => word.push(byte),
            }
        }
        words.push(word);
    }
}

/// Writes a word. The text has quotation marks only if it needs them.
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
    for chunk in bytes.utf8_chunks() {
        for character in chunk.valid().chars() {
            match character {
                '"' => text.push_str("\\\""),
                '\\' => text.push_str("\\\\"),
                '\n' => text.push_str("\\n"),
                '\r' => text.push_str("\\r"),
                '\t' => text.push_str("\\t"),
                character if character.is_ascii_control() => {
                    // Writing into a text cannot fail.
                    let _ = write!(text, "\\x{:02x}", u32::from(character));
                }
                character => text.push(character),
            }
        }
        for byte in chunk.invalid() {
            let _ = write!(text, "\\x{byte:02x}");
        }
    }
    text
}
