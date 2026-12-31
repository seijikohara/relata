//! Reads and changes the documents of a collection.

use std::{collections::VecDeque, time::Instant};

use mongodb::bson::{Document as Fields, RawDocument, RawDocumentBuf, doc};

use super::{
    Mongo, apply,
    changes::{self, ID},
    channel::{Channel, documents_of},
    cursors::{self, Open, Position},
    failure::{self, Failure},
    fields, values,
};
use crate::{
    Control, Data, Direction, Error, SyntaxProblem,
    store::{
        ChangePlan, ChangeReport, Document, DocumentChange, DocumentPage, DocumentQuery, Documents,
        Mark, Permit, Place, PlaceKind,
    },
};

const EXAMPLE: &str = r#"{ status: "open", total: { $gt: 100 } }"#;
/// The size of a page in bytes. A page with large documents contains fewer documents.
const PAGE_BYTES: usize = 32 << 20;
/// The number of documents of a page that supply names for the suggestions.
const LEARNED: usize = 50;

/// The documents that the server sent for a page.
struct Part {
    documents: Vec<RawDocumentBuf>,
    /// The cursor, or `None` if there are no more documents.
    open: Option<Open>,
}

impl Documents for Mongo {
    fn example(&self, _: &Place) -> String {
        EXAMPLE.to_owned()
    }

    fn check(&self, filter: &str) -> Result<(), SyntaxProblem> {
        values::read_condition(filter).map(drop)
    }

    fn page(
        &self,
        place: &Place,
        query: &DocumentQuery,
        after: Option<&Mark>,
        control: &Control,
    ) -> Result<DocumentPage, Error> {
        let start = Instant::now();
        let filter = values::read_condition(&query.filter).map_err(Error::Syntax)?;
        let mut position = Position {
            place: place.clone(),
            query: query.clone(),
            documents: after
                .and_then(cursors::read)
                .map_or(0, |(_, documents)| documents),
        };
        let size = query.page_size.max(1);
        let part = match after.and_then(|mark| self.cursors.take(mark, &position)) {
            Some(open) => {
                let channel = open.channel;
                let (cursor, rest, losses) = (open.cursor, open.rest, open.losses);
                let result = self.hub.resume(channel, control, |channel| {
                    let open = Open {
                        channel,
                        cursor,
                        rest,
                        losses,
                    };
                    fill(open, size)
                });
                match result {
                    Ok(part) => Some(part),
                    // The server closes a cursor after some minutes without a request.
                    Err(failure) if is_lost(&failure) => None,
                    Err(failure) => return Err(self.hub.explain(failure.error)),
                }
            }
            None => None,
        };
        let part = match part {
            Some(part) => part,
            None => {
                let command = find(place.name(), &filter, query, position.documents);
                let database = place.root().to_owned();
                self.hub.read(control, |channel| {
                    first(channel, database.clone(), command.clone(), size)
                })?
            }
        };
        self.learn(place, &part.documents);
        let documents = part.documents.iter();
        let documents = documents
            .map(|document| read(document))
            .collect::<Result<Vec<_>, _>>()?;
        position.documents += u64::try_from(documents.len()).unwrap_or_default();
        Ok(DocumentPage {
            documents,
            next: part.open.map(|open| self.cursors.keep(position, open)),
            elapsed: start.elapsed(),
        })
    }

    fn count(&self, place: &Place, filter: &str, control: &Control) -> Result<u64, Error> {
        let filter = values::read_condition(filter).map_err(Error::Syntax)?;
        let (database, name) = (place.root(), place.name());
        let command = count(name, filter);
        self.hub.read(control, |mut channel| {
            let (database, command) = (database.to_owned(), command.clone());
            async move { count_documents(&mut channel, &database, command).await }
        })
    }

    fn settle(&self, content: Data) -> Result<Data, Error> {
        values::settle(content).map_err(Error::NotPossible)
    }

    fn plan(&self, place: &Place, changes: &[DocumentChange]) -> Result<ChangePlan, Error> {
        changes::check(place, changes)?;
        let steps = changes.iter().map(|change| changes::step(place, change));
        let steps = steps.collect::<Result<Vec<_>, _>>()?;
        Ok(ChangePlan {
            commands: steps.into_iter().filter_map(|step| step.text).collect(),
            is_atomic: self.is_atomic(place),
        })
    }

    fn apply(
        &self,
        place: &Place,
        changes: &[DocumentChange],
        permit: Permit,
        control: &Control,
    ) -> Result<ChangeReport<DocumentChange>, Error> {
        changes::check(place, changes)?;
        // The commands, their repetition, and the reversal contain the same values.
        let changes = changes.iter().map(changes::settled);
        let changes = changes.collect::<Result<Vec<_>, _>>()?;
        let is_atomic = self.is_atomic(place);
        // An invalid value of a later change prevents all changes.
        for change in &changes {
            changes::step(place, change)?;
        }
        self.hub.change(permit, control, |channel| {
            let steps = changes.iter().map(|change| changes::step(place, change));
            let steps = steps.collect::<Result<Vec<_>, _>>();
            let database = place.root().to_owned();
            async move {
                let steps = steps?;
                // One change needs no transaction. Some collections do not support one.
                match is_atomic && steps.len() > 1 {
                    true => apply::together(channel, &database, steps).await,
                    false => apply::each(channel, &database, steps).await,
                }
            }
        })
    }
}

impl Mongo {
    /// Returns whether the server can perform all changes or none. A transaction cannot
    /// contain a change of a time series.
    fn is_atomic(&self, place: &Place) -> bool {
        self.hub.has_transactions() && place.kind != PlaceKind::TimeSeries
    }

    /// Remembers the names of the fields for the suggestions.
    fn learn(&self, place: &Place, documents: &[RawDocumentBuf]) {
        let mut fields = fields::Fields::default();
        for document in documents.iter().take(LEARNED) {
            fields.add(document);
        }
        self.hub.known.learn_fields(place, fields.paths());
    }
}

/// Writes the command for a query. The identifier decides the order of documents with
/// equal values, so no document occurs on two pages.
fn find(name: &str, filter: &Fields, query: &DocumentQuery, skip: u64) -> Fields {
    let mut command = doc! { "find": name, "filter": filter.clone() };
    if !query.sort.is_empty() {
        let mut sort = Fields::new();
        for (name, direction) in &query.sort {
            let direction = match direction {
                Direction::Ascending => 1,
                Direction::Descending => -1,
            };
            sort.insert(name.clone(), direction);
        }
        if !sort.contains_key(ID) {
            sort.insert(ID, 1);
        }
        command.insert("sort", sort);
        // A sort without an index can need more memory than the server permits.
        command.insert("allowDiskUse", true);
    }
    if skip > 0 {
        command.insert("skip", i64::try_from(skip).unwrap_or(i64::MAX));
    }
    // One more document shows whether another page follows.
    command.insert("batchSize", i64::from(batch(query.page_size)) + 1);
    command
}

fn batch(size: usize) -> u32 {
    u32::try_from(size.max(1)).unwrap_or(u32::MAX)
}

async fn first(
    mut channel: Channel,
    database: String,
    command: Fields,
    size: usize,
) -> Result<Part, Failure> {
    let losses = channel.link.health.losses();
    let cursor = channel.read(&database, command, batch(size)).await?;
    let open = Open {
        channel,
        cursor,
        rest: VecDeque::new(),
        losses,
    };
    fill(open, size).await
}

/// Reads until the page is complete and the next document is known.
async fn fill(mut open: Open, size: usize) -> Result<Part, Failure> {
    let mut documents = Vec::new();
    let mut bytes = 0;
    loop {
        while documents.len() < size
            && bytes < PAGE_BYTES
            && let Some(document) = open.rest.pop_front()
        {
            bytes += document.as_bytes().len();
            documents.push(document);
        }
        if !open.rest.is_empty() {
            let open = Some(open);
            return Ok(Part { documents, open });
        }
        let Some(batch) = open.channel.next(&mut open.cursor).await? else {
            let open = None;
            return Ok(Part { documents, open });
        };
        for document in documents_of(&batch)? {
            open.rest.push_back(document?.to_owned());
        }
    }
}

/// Returns whether a new cursor can continue after the error.
fn is_lost(failure: &Failure) -> bool {
    let is_closed = matches!(
        failure.code,
        failure::CURSOR_NOT_FOUND | failure::CURSOR_KILLED
    );
    is_closed || failure.can_repeat || matches!(failure.error, Error::Connect { .. })
}

fn read(document: &RawDocument) -> Result<Document, Error> {
    let value = values::read_document(document)?;
    Ok(Document {
        id: value.get(ID).cloned().unwrap_or(Data::Null),
        value,
        version: None,
    })
}

/// Writes the command that counts documents. Without a condition, the server knows the
/// number and reads no document.
fn count(name: &str, filter: Fields) -> Fields {
    if filter.is_empty() {
        return doc! { "count": name };
    }
    let group = doc! { "$group": { "_id": 1, "n": { "$sum": 1 } } };
    doc! { "aggregate": name, "pipeline": [{ "$match": filter }, group], "cursor": {} }
}

async fn count_documents(
    channel: &mut Channel,
    database: &str,
    command: Fields,
) -> Result<u64, Failure> {
    let answer = match command.contains_key("count") {
        true => Some(channel.run(database, command).await?),
        false => channel.all(database, command, 1).await?.pop(),
    };
    // A group without documents does not exist.
    let count = answer.and_then(|answer| answer.get("n").and_then(values::as_count));
    Ok(count.unwrap_or_default())
}
