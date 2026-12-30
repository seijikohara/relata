//! Reads the text of a file in several encodings.

use std::{
    fs::File,
    io::{Read as _, Seek as _, SeekFrom},
    path::{Path, PathBuf},
};

use encoding_rs::{Decoder, Encoding, SHIFT_JIS, UTF_8, UTF_16BE, UTF_16LE};

use super::file_error;
use crate::Error;

/// The number of bytes that one step reads.
const PART_SIZE: usize = 64 * 1024;

/// The encoding of a text file. A byte order mark at the start is not a part of
/// the text.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum TextEncoding {
    /// UTF-8 with or without a byte order mark.
    #[default]
    Utf8,
    /// UTF-16 with the low byte first, as Windows writes it.
    Utf16Le,
    /// UTF-16 with the high byte first.
    Utf16Be,
    /// Shift_JIS with the additions of Windows, as Excel in Japan writes it.
    ShiftJis,
}

impl TextEncoding {
    /// All encodings.
    pub const ALL: [Self; 4] = [Self::Utf8, Self::Utf16Le, Self::Utf16Be, Self::ShiftJis];

    /// Returns the name for the screen.
    pub fn name(self) -> &'static str {
        match self {
            Self::Utf8 => "UTF-8",
            Self::Utf16Le => "UTF-16 LE",
            Self::Utf16Be => "UTF-16 BE",
            Self::ShiftJis => "Shift_JIS",
        }
    }

    fn encoding(self) -> &'static Encoding {
        match self {
            Self::Utf8 => UTF_8,
            Self::Utf16Le => UTF_16LE,
            Self::Utf16Be => UTF_16BE,
            Self::ShiftJis => SHIFT_JIS,
        }
    }

    /// Finds the encoding of a file. The function reads the complete file,
    /// because the first special character can be at the end.
    pub(super) fn guess(path: &Path) -> Result<Self, Error> {
        let mut start = Vec::new();
        let file = open(path)?;
        file.take(PART_SIZE as u64)
            .read_to_end(&mut start)
            .map_err(|error| file_error(path, error))?;
        if let Some((encoding, _)) = Encoding::for_bom(&start) {
            let mut all = Self::ALL.into_iter();
            return Ok(all
                .find(|item| item.encoding() == encoding)
                .unwrap_or_default());
        }
        // Only UTF-16 has the byte 0, because most delimiters have two bytes.
        if let Some(first) = start.iter().position(|byte| *byte == 0) {
            return Ok(if first % 2 == 0 {
                Self::Utf16Be
            } else {
                Self::Utf16Le
            });
        }
        for encoding in [Self::Utf8, Self::ShiftJis] {
            let mut text = TextReader::open(path, encoding)?;
            loop {
                match text.next_part() {
                    Ok(Some(_)) => {}
                    Ok(None) => return Ok(encoding),
                    Err(_) => break,
                }
            }
        }
        // The reader of the file explains the problem.
        Ok(Self::Utf8)
    }
}

fn open(path: &Path) -> Result<File, Error> {
    let file = File::open(path).map_err(|error| file_error(path, error))?;
    let metadata = file.metadata().map_err(|error| file_error(path, error))?;
    if metadata.is_dir() {
        return Err(file_error(path, "This is a folder."));
    }
    Ok(file)
}

/// Reads a text in parts.
pub(super) struct TextReader {
    path: PathBuf,
    file: File,
    encoding: TextEncoding,
    decoder: Decoder,
    bytes: Vec<u8>,
    text: String,
    /// The number of line feeds before the current part.
    lines: usize,
    is_over: bool,
}

impl TextReader {
    pub fn open(path: &Path, encoding: TextEncoding) -> Result<Self, Error> {
        let mut file = open(path)?;
        file.seek(SeekFrom::Start(0))
            .map_err(|error| file_error(path, error))?;
        Ok(Self {
            path: path.to_owned(),
            file,
            encoding,
            decoder: encoding.encoding().new_decoder_with_bom_removal(),
            bytes: vec![0; PART_SIZE],
            text: String::new(),
            lines: 0,
            is_over: false,
        })
    }

    /// Returns the next part, or `None` after the end.
    pub fn next_part(&mut self) -> Result<Option<&str>, Error> {
        if self.is_over {
            return Ok(None);
        }
        let error = |reason| file_error(&self.path, reason);
        let count = self.file.read(&mut self.bytes);
        let count = count.map_err(|reason| error(reason.to_string()))?;
        self.is_over = count == 0;
        self.lines += line_feeds(&self.text);
        self.text.clear();
        // The length of a small buffer always has a result.
        let length = self.decoder.max_utf8_buffer_length(count);
        self.text.reserve(length.unwrap_or(PART_SIZE * 4));
        let (_, _, has_errors) =
            self.decoder
                .decode_to_string(&self.bytes[..count], &mut self.text, self.is_over);
        if has_errors {
            let place = self.text.find(char::REPLACEMENT_CHARACTER).unwrap_or(0);
            let line = self.lines + line_feeds(&self.text[..place]) + 1;
            return Err(error(format!(
                "Line {line} is not valid text in the encoding {}. Choose another encoding.",
                self.encoding.name()
            )));
        }
        Ok(Some(&self.text))
    }
}

fn line_feeds(text: &str) -> usize {
    text.bytes().filter(|byte| *byte == b'\n').count()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read(path: &Path, encoding: TextEncoding) -> Result<String, Error> {
        let mut reader = TextReader::open(path, encoding)?;
        let mut text = String::new();
        while let Some(part) = reader.next_part()? {
            text.push_str(part);
        }
        Ok(text)
    }

    #[test]
    fn the_encoding_of_a_file_is_found() {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("file.csv");
        // The special characters are behind the first part of the file.
        let text = format!("{}日本①,b\n", "a,b\n".repeat(PART_SIZE));
        let utf16 = |order: fn(u16) -> [u8; 2]| -> Vec<u8> {
            text.encode_utf16().flat_map(order).collect()
        };
        let mark = |mark: &[u8], bytes: Vec<u8>| [mark, &bytes].concat();
        for (bytes, encoding) in [
            (text.clone().into_bytes(), TextEncoding::Utf8),
            (
                mark(b"\xEF\xBB\xBF", text.clone().into_bytes()),
                TextEncoding::Utf8,
            ),
            (utf16(u16::to_le_bytes), TextEncoding::Utf16Le),
            (utf16(u16::to_be_bytes), TextEncoding::Utf16Be),
            (
                mark(b"\xFF\xFE", utf16(u16::to_le_bytes)),
                TextEncoding::Utf16Le,
            ),
            (
                mark(b"\xFE\xFF", utf16(u16::to_be_bytes)),
                TextEncoding::Utf16Be,
            ),
            (
                SHIFT_JIS.encode(&text).0.into_owned(),
                TextEncoding::ShiftJis,
            ),
        ] {
            std::fs::write(&path, bytes).unwrap();
            assert_eq!(TextEncoding::guess(&path), Ok(encoding));
            assert_eq!(read(&path, encoding).unwrap(), text, "{encoding:?}");
        }
        let error = read(&path, TextEncoding::Utf8).unwrap_err();
        let expected = format!(
            "Cannot use the file {}: Line {} is not valid text in the encoding UTF-8. \
             Choose another encoding.",
            path.display(),
            PART_SIZE + 1
        );
        assert_eq!(error.to_string(), expected);
    }

    #[test]
    fn a_folder_and_a_missing_file_are_errors() {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("missing");
        for path in [folder.path(), &path] {
            assert!(matches!(TextEncoding::guess(path), Err(Error::File { .. })));
        }
    }
}
