//! The bytes of a value as hexadecimal numbers.

use std::fmt::Write as _;

/// The number of bytes in a line.
const LINE: usize = 16;

/// Returns the number of lines.
pub fn count(bytes: &[u8]) -> usize {
    bytes.len().div_ceil(LINE)
}

/// Returns the position, the numbers, and the characters of a line.
pub fn line(bytes: &[u8], index: usize) -> (String, String, String) {
    let start = index * LINE;
    let part = bytes.get(start..).unwrap_or_default();
    let part = &part[..part.len().min(LINE)];
    let mut numbers = String::with_capacity(LINE * 3 + 1);
    for (position, byte) in part.iter().enumerate() {
        if position == LINE / 2 {
            numbers.push(' ');
        }
        // Writing to a text cannot fail.
        let _ = write!(numbers, "{byte:02x} ");
    }
    let characters = part.iter().map(|byte| match byte {
        b' '..=b'~' => char::from(*byte),
        _ => '.',
    });
    (format!("{start:08x}"), numbers, characters.collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_line_has_sixteen_bytes() {
        let bytes: Vec<u8> = (0x3a..0x3a + 18).collect();
        assert_eq!(count(&bytes), 2);
        let (position, numbers, characters) = line(&bytes, 0);
        assert_eq!(position, "00000000");
        assert_eq!(numbers.split_whitespace().count(), 16);
        assert_eq!(characters, ":;<=>?@ABCDEFGHI");
        let (position, numbers, characters) = line(&bytes, 1);
        assert_eq!((position.as_str(), numbers.trim()), ("00000010", "4a 4b"));
        assert_eq!(characters, "JK");
        assert_eq!(count(b""), 0);
        assert_eq!(line(b"\x00\xff", 0).2, "..");
    }
}
