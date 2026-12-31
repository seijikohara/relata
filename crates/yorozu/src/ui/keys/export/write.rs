//! The JSON text for keys and their values.

use std::{
    collections::HashSet,
    io::{self, Write},
    path::Path,
    time::Duration,
};

use base64::{Engine as _, engine::general_purpose::STANDARD as BASE64};
use tempfile::NamedTempFile;
use yorozu_core::{
    Control, Data, DataStore, Error, KeyContent, KeyItems, KeyName, Keys, Place, ServerError,
};

use crate::{
    format,
    ui::keys::{elements::Known, scan::keys},
};

/// The number of attempts to read a value that another client changes at the same time.
const ATTEMPTS: usize = 3;

/// The names and the values of a hash or of an entry of a stream.
type Pairs = [(Vec<u8>, Vec<u8>)];

/// Reads a value with all its parts. Returns `None` for a missing key.
fn read_all(
    keys: &dyn Keys,
    place: &Place,
    name: &KeyName,
    control: &Control,
) -> Result<Option<KeyContent>, Error> {
    let mut attempt = 1;
    'value: loop {
        let Some(mut content) = keys.read(place, name, None, control)? else {
            return Ok(None);
        };
        let mut known = Known::new(&content.items);
        while let Some(next) = content.next.take() {
            if control.is_canceled() {
                return Err(Error::Canceled);
            }
            let is_added = match keys.read(place, name, Some(&next), control) {
                Ok(None) => return Ok(None),
                Ok(Some(more)) => {
                    content.next = more.next;
                    known.append(&mut content.items, more.items).is_ok()
                }
                Err(Error::Conflict(_)) => false,
                Err(error) => return Err(error),
            };
            if !is_added {
                if attempt == ATTEMPTS {
                    return Err(Error::Conflict(format!("the key {name}")));
                }
                attempt += 1;
                continue 'value;
            }
        }
        return Ok(Some(content));
    }
}

/// Writes the keys and their complete values to a file. Returns the number of the keys that
/// the server still had. The file appears only after the last key. The function blocks.
///
/// # Errors
///
/// Returns an error if the server rejects a request, or if the file is not writable.
pub fn write_keys(
    store: &DataStore,
    place: &Place,
    names: &[KeyName],
    path: &Path,
    control: &Control,
    on_progress: &mut dyn FnMut(u64),
) -> Result<u64, Error> {
    let keys = keys(store)?;
    replace_file(path, control, |file| {
        let mut count = 0;
        write(file, b"[")?;
        for (index, name) in names.iter().enumerate() {
            if control.is_canceled() {
                return Err(Error::Canceled);
            }
            let content = read_all(keys, place, name, control);
            if let Some(content) = content.map_err(|error| name_key(error, name))? {
                write(file, if count == 0 { b"\n  " } else { b",\n  " })?;
                write_key(file, &content).map_err(|error| failure(&error))?;
                count += 1;
            }
            on_progress(index as u64 + 1);
        }
        write(file, b"\n]\n")?;
        Ok(count)
    })
}

/// Adds the key to an error of the server. The user can then remove the key from the selection,
/// for example without a permission for the key.
fn name_key(error: Error, name: &KeyName) -> Error {
    match error {
        Error::Server(error) => Error::Server(ServerError {
            message: format!("The key {name}: {}", error.message),
            ..error
        }),
        error => error,
    }
}

/// Writes the complete text of a key to a file. The function blocks.
///
/// # Errors
///
/// Returns an error if the server rejects a request, or if the file is not writable.
pub fn write_text(
    store: &DataStore,
    place: &Place,
    name: &KeyName,
    path: &Path,
    control: &Control,
) -> Result<(), Error> {
    let content = read_all(keys(store)?, place, name, control)?;
    match content.map(|content| content.items) {
        Some(KeyItems::Text(text)) => write_bytes(&text, path, control),
        _ => Err(Error::Conflict(format!("the key {name}"))),
    }
}

/// Writes bytes to a file.
///
/// # Errors
///
/// Returns an error if the file is not writable.
pub fn write_bytes(bytes: &[u8], path: &Path, control: &Control) -> Result<(), Error> {
    replace_file(path, control, |file| write(file, bytes))
}

/// Returns the fields of an entry in the form for the file with the keys, with one line for
/// each field.
pub fn fields_text(fields: &Pairs) -> Vec<u8> {
    let mut text = Vec::new();
    // A list of bytes accepts every text.
    let _ = write_pairs(&mut text, fields);
    let document = std::str::from_utf8(&text).ok().map(Data::parse);
    match document {
        Some(Ok(document)) => document.to_pretty_text().into_bytes(),
        _ => text,
    }
}

/// Writes a new file next to the path, and moves it to the path at the end. An earlier file
/// stays after a failure and after a stop.
fn replace_file<T>(
    path: &Path,
    control: &Control,
    fill: impl FnOnce(&mut dyn Write) -> Result<T, Error>,
) -> Result<T, Error> {
    let folder = path.parent().unwrap_or(Path::new("."));
    let mut file = NamedTempFile::new_in(folder).map_err(|error| failure(&error))?;
    let mut buffer = io::BufWriter::new(file.as_file_mut());
    let result = fill(&mut buffer)?;
    buffer.flush().map_err(|error| failure(&error))?;
    drop(buffer);
    if control.is_canceled() {
        return Err(Error::Canceled);
    }
    // A network volume can report a full disk only here.
    yorozu_core::flush(file.as_file()).map_err(|error| failure(&error))?;
    file.persist(path).map_err(|error| failure(&error.error))?;
    Ok(result)
}

fn write(file: &mut dyn Write, bytes: &[u8]) -> Result<(), Error> {
    file.write_all(bytes).map_err(|error| failure(&error))
}

fn failure(error: &io::Error) -> Error {
    Error::NotPossible(format!("Yorozu cannot write the file: {error}"))
}

fn write_key(file: &mut dyn Write, content: &KeyContent) -> io::Result<()> {
    let entry = &content.entry;
    file.write_all(b"{\"key\": ")?;
    write_value(file, &entry.name.0)?;
    file.write_all(b", \"type\": ")?;
    write_value(file, type_name(content).as_bytes())?;
    match entry.expires_in {
        Some(time) => write!(file, ", \"ttl\": {}", seconds(time))?,
        None => file.write_all(b", \"ttl\": null")?,
    }
    file.write_all(b", \"value\": ")?;
    write_items(file, &content.items)?;
    file.write_all(b"}")
}

/// Returns the type as the command `TYPE` of the server names it.
fn type_name(content: &KeyContent) -> &str {
    match &content.items {
        KeyItems::Text(_) => "string",
        KeyItems::List(_) => "list",
        KeyItems::Set(_) => "set",
        KeyItems::SortedSet(_) => "zset",
        KeyItems::Hash(_) => "hash",
        KeyItems::Stream(_) => "stream",
        KeyItems::Json(_) => "json",
        KeyItems::Unknown => content.entry.kind.name(),
    }
}

/// Returns full seconds. A key that still exists has more than 0 seconds.
fn seconds(time: Duration) -> u64 {
    time.as_secs() + u64::from(time.subsec_nanos() > 0)
}

fn write_items(file: &mut dyn Write, items: &KeyItems) -> io::Result<()> {
    match items {
        KeyItems::Text(text) => write_value(file, text),
        KeyItems::List(items) | KeyItems::Set(items) => {
            write_array(file, items, |file, item| write_value(file, item))
        }
        KeyItems::SortedSet(items) => write_array(file, items, |file, (member, score)| {
            file.write_all(b"{\"value\": ")?;
            write_value(file, member)?;
            file.write_all(b", \"score\": ")?;
            if format::is_json_number(score) {
                file.write_all(score.as_bytes())?;
            } else {
                write_value(file, score.as_bytes())?;
            }
            file.write_all(b"}")
        }),
        KeyItems::Hash(pairs) => write_pairs(file, pairs),
        KeyItems::Stream(entries) => write_array(file, entries, |file, entry| {
            file.write_all(b"{\"id\": ")?;
            write_value(file, entry.id.as_bytes())?;
            file.write_all(b", \"fields\": ")?;
            write_pairs(file, &entry.fields)?;
            file.write_all(b"}")
        }),
        KeyItems::Json(document) => file.write_all(document.to_text().as_bytes()),
        KeyItems::Unknown => file.write_all(b"null"),
    }
}

fn write_array<T>(
    file: &mut dyn Write,
    items: &[T],
    write_item: impl Fn(&mut dyn Write, &T) -> io::Result<()>,
) -> io::Result<()> {
    file.write_all(b"[")?;
    for (index, item) in items.iter().enumerate() {
        if index > 0 {
            file.write_all(b", ")?;
        }
        write_item(file, item)?;
    }
    file.write_all(b"]")
}

/// Writes an object, or an array if a name is not a text or occurs twice.
fn write_pairs(file: &mut dyn Write, pairs: &Pairs) -> io::Result<()> {
    let mut names = HashSet::new();
    let is_object = pairs
        .iter()
        .all(|(name, _)| std::str::from_utf8(name).is_ok() && names.insert(name));
    if !is_object {
        return write_array(file, pairs, |file, (name, value)| {
            file.write_all(b"{\"name\": ")?;
            write_value(file, name)?;
            file.write_all(b", \"value\": ")?;
            write_value(file, value)?;
            file.write_all(b"}")
        });
    }
    file.write_all(b"{")?;
    for (index, (name, value)) in pairs.iter().enumerate() {
        if index > 0 {
            file.write_all(b", ")?;
        }
        write_value(file, name)?;
        file.write_all(b": ")?;
        write_value(file, value)?;
    }
    file.write_all(b"}")
}

/// Writes a text, or the bytes in the form of Base64.
fn write_value(file: &mut dyn Write, bytes: &[u8]) -> io::Result<()> {
    match std::str::from_utf8(bytes) {
        Ok(text) => file.write_all(serde_json::to_string(text)?.as_bytes()),
        Err(_) => write!(file, "{{\"base64\": \"{}\"}}", BASE64.encode(bytes)),
    }
}

#[cfg(test)]
mod tests;
