//! Writes rows into files, and reads rows from files.

mod delimited;
mod encoding;
mod export;
mod import;

use std::path::Path;

use crate::Error;

pub use encoding::TextEncoding;
pub use export::{Exporter, Format, InsertTarget, export_rows};
pub use import::{
    CHANGE_SET_ROWS, Delimiter, Import, ImportCheck, ImportOptions, ImportPreview, ImportProblem,
    ImportedRows,
};

/// Explains a problem with a file.
fn file_error(path: &Path, reason: impl std::fmt::Display) -> Error {
    Error::File {
        path: path.to_owned(),
        reason: reason.to_string(),
    }
}

#[cfg(test)]
mod tests;
