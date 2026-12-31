//! Writes the requests of changes, and the changes that restore the previous content.

use std::{
    collections::hash_map::RandomState,
    hash::{BuildHasher as _, Hasher as _},
};

use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD};
use hyper::Method;

use super::{
    Document, DocumentChange, Place, PlaceKind,
    documents::take,
    json,
    request::{Message, Read, encode},
};
use crate::{Data, Error, Fields};

const INDEX: &str = "_index";
const ID: &str = "_id";
const ROUTING: &str = "_routing";
/// The values of a document that do not belong to its content. The server refuses a content
/// with one of the names, so both cannot be confused.
const NAMES: [&str; 3] = [INDEX, ID, ROUTING];
/// The calculated values that Elasticsearch adds to the content together with the vectors.
/// The server calculates them again for each change.
const INFERENCE: &str = "_inference_fields";
/// The number of random bytes in an identifier. Their text has 20 characters, as the
/// identifiers of the server.
const ID_BYTES: usize = 15;
/// The explanation for a new document without an identifier.
const NO_ID: &str = "The new document has no field _id, so Yorozu could not undo the change. Add \
                     the field with a text.";
/// The explanation for a document from another place.
const UNKNOWN: &str = "The document has no identifier of the server. Read the documents again.";

/// Writes the requests for changes, as the review shows them. A change without a difference
/// has no request.
///
/// # Errors
///
/// Returns an error if a change is not possible, or if JSON has no form for a value.
pub fn write_changes(place: &Place, changes: &[DocumentChange]) -> Result<Vec<String>, Error> {
    let drafts = drafts(place, changes)?;
    Ok(drafts.iter().flatten().map(Draft::text).collect())
}

/// The values of a document that do not belong to its content.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct Address {
    index: Option<String>,
    id: Option<String>,
    routing: Option<String>,
}

/// The request for one change.
#[derive(Debug)]
pub(super) struct Draft {
    pub message: Message,
    /// The name that receives the request. For a new document, it can be an alias.
    pub target: String,
    /// The document for a message.
    pub subject: String,
    content: Option<Data>,
}

impl Draft {
    /// Writes the request in the language of the console.
    fn text(&self) -> String {
        let line = format!("{} {}", self.message.method, self.message.path);
        match &self.content {
            Some(content) => format!("{line}\n{}", content.to_pretty_text()),
            None => line,
        }
    }
}

impl Address {
    /// Separates the values from the content.
    fn split(value: &Data) -> Result<(Self, Data), Error> {
        let Data::Object(fields) = value else {
            return Err(Error::NotPossible(
                "A document consists of fields. Write it as { name: value }.".to_owned(),
            ));
        };
        let read = |name| {
            let mut fields = fields.iter().filter(|(field, _)| field == name);
            match fields.next().map(|(_, value)| value) {
                None | Some(Data::Null) => Ok(None),
                Some(Data::Text(text)) if !text.is_empty() => Ok(Some(text.clone())),
                Some(_) => Err(Error::NotPossible(format!(
                    "The value of {name} must be a text between quotation marks."
                ))),
            }
        };
        let address = Self {
            index: read(INDEX)?,
            id: read(ID)?,
            routing: read(ROUTING)?,
        };
        let content = fields
            .iter()
            .filter(|(name, _)| !NAMES.contains(&name.as_str()));
        Ok((address, Data::Object(content.cloned().collect())))
    }

    /// Returns the values as fields. An index does not need its own name.
    fn fields(&self, place: &Place) -> Fields {
        let index = self.index.as_ref().filter(|_| has_index(place));
        let values = [
            (INDEX, index),
            (ID, self.id.as_ref()),
            (ROUTING, self.routing.as_ref()),
        ];
        let values = values.into_iter();
        values
            .filter_map(|(name, value)| Some((name.to_owned(), Data::text(value?))))
            .collect()
    }

    /// Adds the values to the start of a content.
    fn join(&self, place: &Place, content: Data) -> Data {
        let mut fields = self.fields(place);
        if let Data::Object(content) = content {
            fields.extend(content);
        }
        Data::Object(fields)
    }

    /// Returns the value that identifies the document in a place.
    ///
    /// Each shard has identifiers of its own, and the routing selects the shard. An index can
    /// thus contain several documents with the same `_id`, so the routing is a part of the
    /// value. A document of an index without a routing needs only the text of its `_id`.
    fn key(&self, place: &Place) -> Data {
        let fields = self.fields(place);
        match fields.as_slice() {
            [(name, id)] if name == ID => id.clone(),
            _ => Data::Object(fields),
        }
    }

    /// Reads the value of [`Self::key`]. The server wrote all of its parts. The content is no
    /// source for the routing, because the content can be a text of the user.
    fn of(place: &Place, document: &Document) -> Result<Self, Error> {
        let text = |name| json::text_at(&document.id, &[name]).map(str::to_owned);
        let index = match has_index(place) {
            true => text(INDEX),
            false => Some(place.name().to_owned()),
        };
        let id = match &document.id {
            Data::Text(id) if !has_index(place) => Some(id.clone()),
            _ => text(ID),
        };
        if index.is_none() || id.is_none() {
            return Err(Error::NotPossible(UNKNOWN.to_owned()));
        }
        Ok(Self {
            index,
            id,
            routing: text(ROUTING),
        })
    }

    fn subject(&self) -> String {
        let id = Data::text(self.id.as_deref().unwrap_or_default());
        let id = id.to_text();
        match &self.routing {
            Some(routing) => format!("the document {id} (routing {routing})"),
            None => format!("the document {id}"),
        }
    }

    fn path(&self, index: &str, operation: &str, parameters: &[(&str, &str)]) -> String {
        let id = encode(self.id.as_deref().unwrap_or_default());
        let routing = self.routing.as_deref().map(|routing| ("routing", routing));
        let parameters = parameters.iter().copied().chain(routing);
        let parameters: Vec<String> = parameters
            .map(|(name, value)| format!("{name}={}", encode(value)))
            .collect();
        let start = if parameters.is_empty() { "" } else { "?" };
        format!(
            "/{}/{operation}/{id}{start}{}",
            encode(index),
            parameters.join("&")
        )
    }
}

/// Returns whether the documents of a place can belong to different indexes.
fn has_index(place: &Place) -> bool {
    place.kind != PlaceKind::Index
}

/// Creates the document for a result of a search.
pub(super) fn document(place: &Place, hit: &mut Data) -> Document {
    let text = |name| json::text_at(hit, &[name]).map(str::to_owned);
    let address = Address {
        index: text(INDEX),
        id: text(ID),
        routing: text(ROUTING),
    };
    let version = version(hit);
    let mut content = take(hit, "_source").unwrap_or(Data::Null);
    if let Data::Object(fields) = &mut content {
        fields.retain(|(name, _)| name != INFERENCE);
    }
    Document {
        id: address.key(place),
        value: address.join(place, content),
        version,
    }
}

/// Reads the version of a document in an answer, such as `12/1`.
fn version(answer: &Data) -> Option<String> {
    let number = |name| answer.get(name).and_then(Data::as_integer);
    Some(format!(
        "{}/{}",
        number("_seq_no")?,
        number("_primary_term")?
    ))
}

/// Adds the identifier to a new document. The user then sees the same identifier that the
/// server stores.
pub(super) fn settle(content: Data, is_new: bool) -> Result<Data, Error> {
    json::check(&content)?;
    let (address, _) = Address::split(&content)?;
    let Data::Object(mut fields) = content else {
        return Ok(content);
    };
    if is_new && address.id.is_none() {
        fields.retain(|(name, _)| name != ID);
        let position = usize::from(fields.first().is_some_and(|(name, _)| name == INDEX));
        fields.insert(position, (ID.to_owned(), Data::Text(new_id())));
    }
    Ok(Data::Object(fields))
}

fn new_id() -> String {
    let random = || RandomState::new().build_hasher().finish().to_ne_bytes();
    let bytes = [random(), random()].concat();
    URL_SAFE_NO_PAD.encode(&bytes[..ID_BYTES])
}

/// Prepares the changes. A change without a difference has no draft.
pub(super) fn drafts(
    place: &Place,
    changes: &[DocumentChange],
) -> Result<Vec<Option<Draft>>, Error> {
    let drafts = changes.iter().map(|change| match change {
        DocumentChange::Insert(value) => insert(place, value).map(Some),
        DocumentChange::Replace { before, after } => replace(place, before, after),
        DocumentChange::Delete(document) => {
            existing(place, document, Method::DELETE, None).map(Some)
        }
    });
    drafts.collect()
}

fn insert(place: &Place, value: &Data) -> Result<Draft, Error> {
    let (address, content) = Address::split(value)?;
    if address.id.is_none() {
        return Err(Error::NotPossible(NO_ID.to_owned()));
    }
    let name = place.name();
    let target = match (&address.index, place.kind) {
        // A data stream chooses the index itself, and an alias can do it.
        (_, PlaceKind::DataStream) | (None, _) => name,
        (Some(index), PlaceKind::Alias) => index,
        (Some(index), _) if index == name => name,
        (Some(index), _) => {
            return Err(Error::NotPossible(format!(
                "The new document belongs to the index {index}. Open {index} to add it."
            )));
        }
    };
    let message = Message::new(Method::PUT, address.path(target, "_create", &[]));
    Ok(Draft {
        message: message.with(&content)?,
        target: target.to_owned(),
        subject: address.subject(),
        content: Some(content),
    })
}

fn replace(place: &Place, before: &Document, after: &Data) -> Result<Option<Draft>, Error> {
    let (old, _) = Address::split(&before.value)?;
    let (new, content) = Address::split(after)?;
    if old != new {
        return Err(Error::NotPossible(
            "The fields _index, _id, and _routing identify the document, so they cannot change. \
             Add a new document, and delete the old one."
                .to_owned(),
        ));
    }
    if before.value == *after {
        return Ok(None);
    }
    existing(place, before, Method::PUT, Some(content)).map(Some)
}

/// Creates the request for a document that the user saw. The server refuses it after a change
/// of another user.
fn existing(
    place: &Place,
    document: &Document,
    method: Method,
    content: Option<Data>,
) -> Result<Draft, Error> {
    let address = Address::of(place, document)?;
    let unknown = || Error::NotPossible(UNKNOWN.to_owned());
    let version = document.version.as_deref().ok_or_else(unknown)?;
    let (number, term) = version.split_once('/').ok_or_else(unknown)?;
    let index = address.index.clone().unwrap_or_default();
    let parameters = [("if_seq_no", number), ("if_primary_term", term)];
    let mut message = Message::new(method, address.path(&index, "_doc", &parameters));
    if let Some(content) = &content {
        message = message.with(content)?;
    }
    Ok(Draft {
        message,
        target: index,
        subject: address.subject(),
        content,
    })
}

/// Creates the request for the current state of a document that the user saw.
pub(super) fn look(place: &Place, document: &Document, has_vectors: bool) -> Result<Read, Error> {
    let address = Address::of(place, document)?;
    Ok(Read::document(
        address.index.as_deref().unwrap_or_default(),
        address.id.as_deref().unwrap_or_default(),
        address.routing.as_deref(),
        has_vectors,
    ))
}

/// Returns the change that restores the previous content. `answer` is the answer of the
/// server, or `None` for a change without a difference. An alias can add the value `routing`
/// to a new document. Returns `None` if the answer does not identify the document.
pub(super) fn undo(
    place: &Place,
    change: &DocumentChange,
    answer: Option<&Data>,
    routing: Option<&str>,
) -> Option<DocumentChange> {
    let current = |value: &Data| {
        let answer = answer?;
        let (mut address, content) = Address::split(value).ok()?;
        address.index = json::text_at(answer, &[INDEX]).map(str::to_owned);
        address.routing = address.routing.or(routing.map(str::to_owned));
        Some(Document {
            id: address.key(place),
            value: address.join(place, content),
            version: Some(version(answer)?),
        })
    };
    match change {
        DocumentChange::Insert(value) => current(value).map(DocumentChange::Delete),
        DocumentChange::Replace { before, after } => Some(DocumentChange::Replace {
            before: current(after)?,
            after: before.value.clone(),
        }),
        DocumentChange::Delete(document) => Some(DocumentChange::Insert(document.value.clone())),
    }
}

#[cfg(test)]
mod tests;
