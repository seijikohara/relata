//! Runs a request, and translates the answers of the server.

use mongodb::bson::{Bson, Document};

use super::{
    super::{
        access,
        changes::ID,
        channel::{Channel, documents_of},
        failure::{self, Failure},
        hub::Parts,
        values,
    },
    request::{Answer, Request},
};
use crate::{Data, Error, Reply};

/// The number of documents in an answer. The user sees the first ones early.
const BATCH: u32 = 1_000;
/// The size of a result in bytes. A larger result could exhaust the memory of the app.
const MAX_BYTES: usize = 64 << 20;
/// The fields that the server adds for the driver.
const PROTOCOL_FIELDS: [&str; 2] = ["$clusterTime", "operationTime"];
const NOTHING_FOUND: &str = "No document fits the condition.";
const STORED: &str = "The server stored the result.";
/// The note of the server about an index that exists.
const SAME_INDEXES: &str = "all indexes already exist";

/// Receives the parts of a result.
pub(super) enum Sink {
    /// Gives each part to the thread of the caller.
    Parts(Parts<Reply>),
    /// Keeps the parts until the end. A cancellation cannot hide a complete change then.
    Kept(Vec<Reply>),
}

impl Sink {
    async fn push(&mut self, reply: Reply) -> Result<(), Failure> {
        match self {
            // The caller does not wait for a canceled operation.
            Self::Parts(parts) => parts.send(reply).await.map_err(|_| Error::Canceled.into()),
            Self::Kept(replies) => {
                replies.push(reply);
                Ok(())
            }
        }
    }

    async fn message(&mut self, text: String) -> Result<(), Failure> {
        self.push(Reply::Message(text)).await
    }
}

/// Runs the commands of a request. Returns the parts that the sink kept.
pub(super) async fn perform(
    mut channel: Channel,
    database: String,
    request: Request,
    limit: usize,
    mut sink: Sink,
) -> Result<Vec<Reply>, Failure> {
    let Request {
        commands, answer, ..
    } = request;
    if let Answer::Changes { is_ordered } = answer {
        let text = change(&mut channel, &database, commands, is_ordered).await?;
        sink.message(text).await?;
    } else {
        for command in commands {
            single(&mut channel, &database, command, &answer, limit, &mut sink).await?;
        }
    }
    match sink {
        Sink::Parts(_) => Ok(Vec::new()),
        Sink::Kept(replies) => Ok(replies),
    }
}

async fn single(
    channel: &mut Channel,
    database: &str,
    command: Document,
    answer: &Answer,
    limit: usize,
    sink: &mut Sink,
) -> Result<(), Failure> {
    match answer {
        Answer::Documents => return documents(channel, database, command, limit, sink).await,
        Answer::First => {
            let document = channel.all(database, command, 1).await?.pop();
            return found(document.map(Bson::Document), sink).await;
        }
        Answer::Columns(names) => {
            let documents = channel.all(database, command, BATCH).await?;
            return columns(names, documents, limit, sink).await;
        }
        Answer::Count if command.contains_key("aggregate") => {
            let document = channel.all(database, command, 1).await?.pop();
            // A group without documents does not exist.
            let count = document.and_then(|mut document| document.remove("n"));
            return value(count.unwrap_or(Bson::Int32(0)), sink).await;
        }
        _ => {}
    }
    let mut result = channel.run(database, command).await?;
    match answer {
        Answer::Found => found(result.remove("value"), sink).await,
        Answer::Count => value(result.remove("n").unwrap_or(Bson::Int32(0)), sink).await,
        Answer::Field(name) => value(result.remove(name).unwrap_or(Bson::Null), sink).await,
        Answer::Values(name) => {
            let rows = list(&mut result, "values")
                .into_iter()
                .map(|value| vec![value]);
            table(&[name], rows.collect(), limit, sink).await
        }
        Answer::Databases => {
            let documents = list(&mut result, "databases");
            let documents = documents.into_iter().filter_map(|database| match database {
                Bson::Document(database) => Some(database),
                _ => None,
            });
            let names = ["name", "sizeOnDisk", "empty"];
            columns(&names, documents.collect(), limit, sink).await
        }
        Answer::Operations => {
            let operations = list(&mut result, "inprog");
            let has_more = operations.len() > limit;
            let operations = operations.iter().take(limit).map(values::from_bson);
            let operations = operations.collect::<Result<_, _>>()?;
            sink.push(Reply::Documents(operations)).await?;
            truncated(has_more, sink).await
        }
        Answer::Indexes(names) => {
            let is_old = result
                .get_str("note")
                .is_ok_and(|note| note == SAME_INDEXES);
            let verb = if is_old {
                "The server already has"
            } else {
                "Created"
            };
            let noun = if names.len() == 1 { "index" } else { "indexes" };
            sink.message(format!("{verb} the {noun} {}.", names.join(", ")))
                .await
        }
        Answer::Message(text) => sink.message(text.clone()).await,
        _ => {
            for name in PROTOCOL_FIELDS {
                result.remove(name);
            }
            value(result.into(), sink).await
        }
    }
}

/// Reads the documents of a cursor up to the limit. The cursor ends with the function.
async fn documents(
    channel: &mut Channel,
    database: &str,
    mut command: Document,
    limit: usize,
    sink: &mut Sink,
) -> Result<(), Failure> {
    if access::is_stored(&command) {
        // A cursor would hide that the other servers do not confirm the change.
        channel.run(database, command).await?;
        return sink.message(STORED.to_owned()).await;
    }
    // One more document shows whether the result is complete.
    let needed = u32::try_from(limit).unwrap_or(u32::MAX).saturating_add(1);
    let batch = needed.min(BATCH);
    set_batch(&mut command, needed, batch);
    let mut cursor = channel.read(database, command, batch).await?;
    let (mut count, mut bytes) = (0, 0);
    while let Some(batch) = channel.next(&mut cursor).await? {
        let mut part = Vec::new();
        let mut has_more = false;
        for document in documents_of(&batch)? {
            has_more = count == limit || bytes >= MAX_BYTES;
            if has_more {
                break;
            }
            let document = document?;
            count += 1;
            bytes += document.as_bytes().len();
            part.push(values::read_document(document)?);
        }
        if !part.is_empty() {
            sink.push(Reply::Documents(part)).await?;
        }
        if has_more {
            return truncated(true, sink).await;
        }
    }
    match count {
        // The empty list shows that the command ran.
        0 => sink.push(Reply::Documents(Vec::new())).await,
        _ => Ok(()),
    }
}

/// Limits the documents that the server prepares.
fn set_batch(command: &mut Document, needed: u32, batch: u32) {
    let batch = i64::from(batch);
    if command.contains_key("find") {
        let limit = command.get("limit").and_then(values::as_count);
        let limit = limit.filter(|limit| (1..=u64::from(needed)).contains(limit));
        if limit.is_none() {
            command.insert("limit", i64::from(needed));
        }
        if !command.contains_key("batchSize") {
            command.insert("batchSize", batch);
        }
    } else if let Ok(cursor) = command.get_document_mut("cursor")
        && cursor.is_empty()
    {
        cursor.insert("batchSize", batch);
    }
}

async fn truncated(has_more: bool, sink: &mut Sink) -> Result<(), Failure> {
    match has_more {
        true => sink.push(Reply::Truncated).await,
        false => Ok(()),
    }
}

async fn value(value: Bson, sink: &mut Sink) -> Result<(), Failure> {
    sink.push(Reply::Value(values::from_bson(&value)?)).await
}

async fn found(document: Option<Bson>, sink: &mut Sink) -> Result<(), Failure> {
    match document {
        Some(document @ Bson::Document(_)) => {
            let document = values::from_bson(&document)?;
            sink.push(Reply::Documents(vec![document])).await
        }
        _ => sink.message(NOTHING_FOUND.to_owned()).await,
    }
}

fn list(answer: &mut Document, name: &str) -> Vec<Bson> {
    match answer.remove(name) {
        Some(Bson::Array(list)) => list,
        _ => Vec::new(),
    }
}

/// Shows certain fields of documents, in the order of the first field.
async fn columns(
    names: &[&str],
    documents: Vec<Document>,
    limit: usize,
    sink: &mut Sink,
) -> Result<(), Failure> {
    let rows = documents.into_iter().map(|mut document| {
        let fields = names.iter().map(|name| document.remove(name));
        fields.map(|field| field.unwrap_or(Bson::Null)).collect()
    });
    let mut rows: Vec<Vec<Bson>> = rows.collect();
    rows.sort_by(|a, b| {
        a.first()
            .and_then(Bson::as_str)
            .cmp(&b.first().and_then(Bson::as_str))
    });
    table(names, rows, limit, sink).await
}

async fn table(
    names: &[impl AsRef<str>],
    rows: Vec<Vec<Bson>>,
    limit: usize,
    sink: &mut Sink,
) -> Result<(), Failure> {
    let has_more = rows.len() > limit;
    let rows = rows.iter().take(limit);
    let rows = rows.map(|row| row.iter().map(values::from_bson).collect());
    let reply = Reply::Rows {
        columns: names.iter().map(|name| name.as_ref().to_owned()).collect(),
        rows: rows.collect::<Result<Vec<Vec<Data>>, Error>>()?,
    };
    sink.push(reply).await?;
    truncated(has_more, sink).await
}

/// The numbers of documents that the commands changed.
#[derive(Debug, Default)]
struct Changes {
    inserted: Option<u64>,
    matched: Option<u64>,
    modified: Option<u64>,
    deleted: Option<u64>,
    /// The identifiers of the documents that an update created.
    created: Vec<Bson>,
}

impl Changes {
    /// Adds the answer of a command.
    fn add(&mut self, name: &str, answer: &mut Document) {
        let number = |name: &str| {
            answer
                .get(name)
                .and_then(values::as_count)
                .unwrap_or_default()
        };
        let add = |total: &mut Option<u64>, count: u64| *total = Some(total.unwrap_or(0) + count);
        match name {
            "insert" => add(&mut self.inserted, number("n")),
            "delete" => add(&mut self.deleted, number("n")),
            _ => {
                let (matched, modified) = (number("n"), number("nModified"));
                let created = list(answer, "upserted");
                // The server counts a new document as one that fits.
                let new = u64::try_from(created.len()).unwrap_or_default();
                add(&mut self.matched, matched.saturating_sub(new));
                add(&mut self.modified, modified);
                self.created
                    .extend(created.into_iter().filter_map(|created| match created {
                        Bson::Document(mut created) => created.remove(ID),
                        _ => None,
                    }));
            }
        }
    }

    fn total(&self) -> u64 {
        let created = u64::try_from(self.created.len()).unwrap_or_default();
        let numbers = [self.inserted, self.modified, self.deleted];
        numbers.into_iter().flatten().sum::<u64>() + created
    }

    fn text(&self) -> String {
        let documents = |count: u64| match count {
            1 => "1 document".to_owned(),
            count => format!("{count} documents"),
        };
        let numbers = [
            ("Inserted", self.inserted),
            ("Found", self.matched),
            ("Changed", self.modified),
            ("Deleted", self.deleted),
        ];
        let numbers = numbers.into_iter().filter_map(|(verb, count)| {
            let count = documents(count?);
            Some(format!("{verb} {count}."))
        });
        let mut sentences: Vec<String> = numbers.collect();
        match self.created.as_slice() {
            [] => {}
            [id] => sentences.push(inserted(id)),
            ids => sentences.push(format!("Inserted {} new documents.", ids.len())),
        }
        sentences.join(" ")
    }
}

fn inserted(id: &Bson) -> String {
    let id = values::from_bson(id);
    let id = id.map_or_else(|error| error.to_string(), |id| id.to_text());
    format!("Inserted the document {id}.")
}

/// Runs the commands that change documents, and describes the result.
async fn change(
    channel: &mut Channel,
    database: &str,
    commands: Vec<Document>,
    is_ordered: bool,
) -> Result<String, Failure> {
    if let [command] = commands.as_slice()
        && let Some([Bson::Document(document)]) =
            command.get_array("documents").ok().map(Vec::as_slice)
    {
        let text = inserted(document.get(ID).unwrap_or(&Bson::Null));
        channel.run(database, command.clone()).await?;
        return Ok(text);
    }
    let mut changes = Changes::default();
    let mut failures: Vec<Failure> = Vec::new();
    // The answer of a command with a failure also counts the documents that it changed.
    let counted =
        |failures: &[Failure]| failures.iter().map(|failure| failure.changed).sum::<u64>();
    for command in commands {
        let name = command.keys().next().cloned().unwrap_or_default();
        match channel.run(database, command).await {
            Ok(mut answer) => changes.add(&name, &mut answer),
            Err(failure) if is_ordered || !matches!(failure.error, Error::Server(_)) => {
                let total = changes.total() + counted(&failures);
                return Err(with_total(failure, total));
            }
            Err(failure) => failures.push(failure),
        }
    }
    if failures.is_empty() {
        return Ok(changes.text());
    }
    let first = failures.remove(0);
    Err(with_total(first, changes.total() + counted(&failures)))
}

/// Adds the number of the changes in the other commands to an error.
fn with_total(mut failure: Failure, total: u64) -> Failure {
    if total > 0 {
        let text = format!("The other parts of the command changed {total} documents.");
        failure.error = failure::with_sentence(failure.error, &text);
    }
    failure
}

#[cfg(test)]
mod tests {
    use mongodb::bson::doc;

    use super::*;

    #[test]
    fn the_message_counts_each_kind_of_change() {
        let mut changes = Changes::default();
        changes.add("insert", &mut doc! { "n": 2 });
        changes.add("delete", &mut doc! { "n": 1 });
        changes.add("delete", &mut doc! { "n": 3_i64 });
        assert_eq!(changes.text(), "Inserted 2 documents. Deleted 4 documents.");
        assert_eq!(changes.total(), 6);
        let mut changes = Changes::default();
        let upserted = doc! { "index": 0, "_id": "a" };
        changes.add(
            "update",
            &mut doc! { "n": 1, "nModified": 0, "upserted": [upserted] },
        );
        let text = "Found 0 documents. Changed 0 documents. Inserted the document \"a\".";
        assert_eq!(changes.text(), text);
        assert_eq!(changes.total(), 1);
        changes.add("update", &mut doc! { "n": 2, "nModified": 1 });
        let text = "Found 2 documents. Changed 1 document. Inserted the document \"a\".";
        assert_eq!(changes.text(), text);
    }

    #[test]
    fn a_result_has_a_limit() {
        for (mut command, expected) in [
            (
                doc! { "find": "a" },
                doc! { "find": "a", "limit": 6_i64, "batchSize": 5_i64 },
            ),
            (
                doc! { "find": "a", "limit": 3 },
                doc! { "find": "a", "limit": 3, "batchSize": 5_i64 },
            ),
            (
                doc! { "find": "a", "limit": 0, "batchSize": 1 },
                doc! { "find": "a", "limit": 6_i64, "batchSize": 1 },
            ),
            (
                doc! { "aggregate": "a", "cursor": {} },
                doc! { "aggregate": "a", "cursor": { "batchSize": 5_i64 } },
            ),
            (doc! { "listIndexes": "a" }, doc! { "listIndexes": "a" }),
        ] {
            set_batch(&mut command, 6, 5);
            assert_eq!(command, expected);
        }
    }

    #[test]
    fn every_error_tells_the_number_of_the_other_changes() {
        let count = "The other parts of the command changed 3 documents.";
        let lost = "The connection to the server was lost: ended. ";
        for (error, start) in [
            (Error::Canceled, "The operation was canceled. "),
            (Error::Incomplete("Ended.".to_owned()), "Ended. "),
            (Error::ConnectionLost("ended".to_owned()), lost),
            (Error::NotPossible("ended".to_owned()), "ended. "),
            (Error::Closed, "The connection is closed. Connect again. "),
        ] {
            let text = with_total(error.clone().into(), 3).error.to_string();
            assert!(text.starts_with(&format!("{start}{count}")), "{text}");
            assert_eq!(with_total(error.clone().into(), 0).error, error);
        }
    }
}
