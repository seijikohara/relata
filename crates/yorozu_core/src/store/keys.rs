//! The keys of a key-value store.

use std::{fmt, time::Duration};

use super::{ChangePlan, ChangeReport, Mark, Permit, Place};
use crate::{Control, Data, Error};

/// The name of a key, or another text of a key-value store. The bytes can have any value.
#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct KeyName(pub Vec<u8>);

/// The type of the value of a key.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum KeyKind {
    /// A text or binary data.
    Text,
    /// Elements with an order.
    List,
    /// Elements without an order.
    Set,
    /// Elements with a number that gives the order.
    SortedSet,
    /// Named values.
    Hash,
    /// Entries with a time that the server only appends.
    Stream,
    /// A JSON document.
    Json,
    /// A type of an extension that Yorozu does not know, with the name from the server.
    Unknown(TypeName),
    /// The type of a key that the user has no permission to read.
    Hidden,
}

/// The name of a type of an extension, such as `TSDB-TYPE`.
///
/// The name of a type of a Redis module has 9 characters. A longer name loses its end, so
/// that a type needs no memory of its own.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct TypeName {
    bytes: [u8; TypeName::CAPACITY],
    length: u8,
}

/// The keys to find.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct KeyQuery {
    /// The pattern of the names, such as `session:*`. An empty text selects all keys.
    pub pattern: String,
    /// The type of the values, or `None` for all types.
    pub kind: Option<KeyKind>,
    /// The number of keys after which a page ends. A page can have some more keys.
    pub page_size: usize,
}

/// A key in a list.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct KeyEntry {
    /// The name.
    pub name: KeyName,
    /// The type of the value.
    pub kind: KeyKind,
    /// The time until the server deletes the key. `None` for a key that stays.
    pub expires_in: Option<Duration>,
    /// The number of bytes of a text, or the number of elements.
    pub length: Option<u64>,
    /// The memory of the key in bytes.
    pub memory: Option<u64>,
}

/// A part of the keys of a query.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct KeyPage {
    /// The keys, in the order of the server.
    pub entries: Vec<KeyEntry>,
    /// Where the next page starts, or `None` after all keys.
    pub next: Option<Mark>,
    /// The number of keys that the server examined for the page.
    pub examined: u64,
}

/// The value of a key, or a part of a large value.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct KeyContent {
    /// The key.
    pub entry: KeyEntry,
    /// The elements.
    pub items: KeyItems,
    /// Where the next elements start, or `None` after all elements.
    pub next: Option<Mark>,
}

/// The elements of a value.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum KeyItems {
    /// The bytes of a text.
    Text(Vec<u8>),
    /// The elements of a list, from the first one.
    List(Vec<Vec<u8>>),
    /// The elements of a set.
    Set(Vec<Vec<u8>>),
    /// The elements of a sorted set with their numbers. The text of a number keeps all
    /// digits.
    SortedSet(Vec<(Vec<u8>, String)>),
    /// The names and the values of a hash.
    Hash(Vec<(Vec<u8>, Vec<u8>)>),
    /// The entries of a stream, the newest one first.
    Stream(Vec<StreamEntry>),
    /// A JSON document.
    Json(Data),
    /// The value of a type that Yorozu does not know.
    Unknown,
}

/// An entry of a stream.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StreamEntry {
    /// The time and the number that the server assigned, such as `1767139200000-0`.
    pub id: String,
    /// The names and the values.
    pub fields: Vec<(Vec<u8>, Vec<u8>)>,
}

/// A change of one key.
///
/// A change with an earlier value fails if another client changed the value after the
/// user read it. The undo of [`Self::Create`] is [`Self::Delete`], which has no earlier
/// value, so it also removes the later changes of other clients.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum KeyChange {
    /// Adds a key. The change fails if the key exists.
    Create {
        /// The name of the new key.
        name: KeyName,
        /// The elements.
        items: KeyItems,
        /// The time until the server deletes the key.
        expires_in: Option<Duration>,
    },
    /// Replaces a text.
    SetText {
        /// The name of the key.
        name: KeyName,
        /// The text that the user saw.
        before: Vec<u8>,
        /// The new text.
        after: Vec<u8>,
    },
    /// Adds, replaces, or removes a named value of a hash.
    SetField {
        /// The name of the key.
        name: KeyName,
        /// The name of the value.
        field: Vec<u8>,
        /// The value that the user saw, or `None` for a new name.
        before: Option<Vec<u8>>,
        /// The new value, or `None` to remove the name.
        after: Option<Vec<u8>>,
        /// The field that the new value is from, or `None` for a value that the user added.
        /// The new value keeps the expiry of the field. Another field than `field` itself is
        /// the one on the server before all changes.
        source: Option<Vec<u8>>,
    },
    /// Replaces or removes an element of a list.
    SetItem {
        /// The name of the key.
        name: KeyName,
        /// The position from 0.
        index: u64,
        /// The element that the user saw.
        before: Vec<u8>,
        /// The new element, or `None` to remove it.
        after: Option<Vec<u8>>,
    },
    /// Adds an element to a list.
    Push {
        /// The name of the key.
        name: KeyName,
        /// The element.
        item: Vec<u8>,
        /// Whether the element becomes the first one.
        is_first: bool,
    },
    /// Adds or removes an element of a set.
    SetMember {
        /// The name of the key.
        name: KeyName,
        /// The element.
        member: Vec<u8>,
        /// Whether the set contains the element after the change.
        is_member: bool,
    },
    /// Adds, changes, or removes an element of a sorted set.
    SetScore {
        /// The name of the key.
        name: KeyName,
        /// The element.
        member: Vec<u8>,
        /// The number that the user saw, or `None` for a new element.
        before: Option<String>,
        /// The new number, or `None` to remove the element.
        after: Option<String>,
    },
    /// Appends an entry to a stream.
    AddEntry {
        /// The name of the key.
        name: KeyName,
        /// The names and the values.
        fields: Vec<(Vec<u8>, Vec<u8>)>,
    },
    /// Removes an entry of a stream.
    RemoveEntry {
        /// The name of the key.
        name: KeyName,
        /// The identifier of the entry.
        id: String,
    },
    /// Replaces a JSON document.
    SetJson {
        /// The name of the key.
        name: KeyName,
        /// The document that the user saw.
        before: Data,
        /// The new document.
        after: Data,
    },
    /// Changes the time until the server deletes the key.
    SetExpiry {
        /// The name of the key.
        name: KeyName,
        /// The new time, or `None` to keep the key.
        expires_in: Option<Duration>,
    },
    /// Changes the name of a key. The change fails if the new name exists.
    Rename {
        /// The name of the key.
        name: KeyName,
        /// The new name.
        to: KeyName,
    },
    /// Deletes a key.
    Delete {
        /// The name of the key.
        name: KeyName,
    },
    /// Creates a deleted key again from the serialized value of the server.
    Restore {
        /// The name of the key.
        name: KeyName,
        /// The output of the command `DUMP`.
        dump: Vec<u8>,
        /// The end of the key in milliseconds since 1970, or `None` for a key that stays.
        expires_at: Option<u64>,
    },
}

/// Reads and changes the keys of a [`Place`].
pub trait Keys: Send + Sync {
    /// Reads a part of the keys without blocking the other clients of the server.
    /// `after` is the value of [`KeyPage::next`] of the previous page.
    ///
    /// # Errors
    ///
    /// Returns an error if the server rejects the request.
    fn scan(
        &self,
        place: &Place,
        query: &KeyQuery,
        after: Option<&Mark>,
        control: &Control,
    ) -> Result<KeyPage, Error>;

    /// Reads the value of a key, or `None` if the key does not exist any more. `after` is
    /// the value of [`KeyContent::next`] of the previous part.
    ///
    /// # Errors
    ///
    /// Returns an error if the server rejects the request.
    fn read(
        &self,
        place: &Place,
        name: &KeyName,
        after: Option<&Mark>,
        control: &Control,
    ) -> Result<Option<KeyContent>, Error>;

    /// Writes the commands of the changes.
    fn plan(&self, changes: &[KeyChange]) -> ChangePlan;

    /// Performs the changes. See [`KeyChange`] for a change of another client.
    ///
    /// # Errors
    ///
    /// Returns an error if no change reached the server. A failure after the first change
    /// is a part of the report. Returns [`Error::Incomplete`] if the server performed other
    /// changes after the failure.
    fn apply(
        &self,
        place: &Place,
        changes: &[KeyChange],
        permit: Permit,
        control: &Control,
    ) -> Result<ChangeReport<KeyChange>, Error>;
}

impl KeyName {
    /// Creates the name from a text.
    pub fn new(text: impl Into<String>) -> Self {
        Self(text.into().into_bytes())
    }
}

/// Shows the text. Bytes that are not a part of a text appear as `\xff`.
impl fmt::Display for KeyName {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        for chunk in self.0.utf8_chunks() {
            formatter.write_str(chunk.valid())?;
            for byte in chunk.invalid() {
                write!(formatter, "\\x{byte:02x}")?;
            }
        }
        Ok(())
    }
}

impl TypeName {
    const CAPACITY: usize = 23;

    /// Creates the name from the answer of the server.
    pub fn new(name: &str) -> Self {
        let name = &name[..name.floor_char_boundary(Self::CAPACITY)];
        let mut bytes = [0; Self::CAPACITY];
        bytes[..name.len()].copy_from_slice(name.as_bytes());
        Self {
            bytes,
            length: name.len() as u8,
        }
    }

    /// Returns the name. The text is empty if the server did not supply a name.
    pub fn as_str(&self) -> &str {
        std::str::from_utf8(&self.bytes[..usize::from(self.length)]).unwrap_or_default()
    }
}

impl KeyKind {
    /// The types that a new key can have.
    pub const CREATABLE: [Self; 7] = [
        Self::Text,
        Self::Hash,
        Self::List,
        Self::Set,
        Self::SortedSet,
        Self::Stream,
        Self::Json,
    ];

    /// Returns the name for the screen.
    pub fn name(&self) -> &str {
        match self {
            Self::Text => "Text",
            Self::List => "List",
            Self::Set => "Set",
            Self::SortedSet => "Sorted set",
            Self::Hash => "Hash",
            Self::Stream => "Stream",
            Self::Json => "JSON",
            Self::Unknown(name) if name.as_str().is_empty() => "Unknown type",
            Self::Unknown(name) => name.as_str(),
            Self::Hidden => "No access",
        }
    }
}

impl KeyItems {
    /// Returns the type of the elements. The type of [`Self::Unknown`] has no name here,
    /// because only [`KeyEntry::kind`] has the name from the server.
    pub fn kind(&self) -> KeyKind {
        match self {
            Self::Text(_) => KeyKind::Text,
            Self::List(_) => KeyKind::List,
            Self::Set(_) => KeyKind::Set,
            Self::SortedSet(_) => KeyKind::SortedSet,
            Self::Hash(_) => KeyKind::Hash,
            Self::Stream(_) => KeyKind::Stream,
            Self::Json(_) => KeyKind::Json,
            Self::Unknown => KeyKind::Unknown(TypeName::default()),
        }
    }

    /// Returns the number of elements. A text and a document count as one element.
    pub fn len(&self) -> usize {
        match self {
            Self::Text(_) | Self::Json(_) => 1,
            Self::List(items) | Self::Set(items) => items.len(),
            Self::SortedSet(items) => items.len(),
            Self::Hash(items) => items.len(),
            Self::Stream(entries) => entries.len(),
            Self::Unknown => 0,
        }
    }

    /// Returns whether the value has no element.
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_name_shows_bytes_that_are_not_text() {
        assert_eq!(KeyName::new("session:日本").to_string(), "session:日本");
        let name = KeyName(b"a\xff\x00b".to_vec());
        assert_eq!(name.to_string(), "a\\xff\0b");
    }

    #[test]
    fn an_unknown_type_has_the_name_of_the_server() {
        let name = |name: &str| KeyKind::Unknown(TypeName::new(name)).name().to_owned();
        assert_eq!(name("TSDB-TYPE"), "TSDB-TYPE");
        assert_eq!(name(&"a".repeat(40)), "a".repeat(TypeName::CAPACITY));
        // The end of the name is never a part of a character.
        assert_eq!(name(&"日".repeat(40)), "日".repeat(TypeName::CAPACITY / 3));
        assert_eq!(KeyItems::Unknown.kind().name(), "Unknown type");
        assert_ne!(name("TSDB-TYPE"), KeyKind::Hidden.name());
    }
}
