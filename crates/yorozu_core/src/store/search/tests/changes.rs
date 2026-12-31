//! The changes of documents that the server finds only with their complete address.

use std::{collections::BTreeMap, time::Instant};

use super::*;
use crate::link::CANCEL_TIMEOUT;

/// The documents of the index `orders` with the identifier 1. Each one has another routing.
type Shards = BTreeMap<Option<String>, (usize, String)>;

/// Writes a document as the server does.
fn hit(routing: Option<&str>, (number, content): &(usize, String)) -> String {
    let routing = routing.map_or_else(String::new, |routing| {
        format!(r#""_routing": "{routing}", "#)
    });
    format!(
        r#"{{"_index": "orders", "_id": "1", {routing}"_seq_no": {number}, "_primary_term": 1,
            "found": true, "_source": {content}}}"#
    )
}

/// Performs a request for the document with the identifier 1. The server compares the routing,
/// because each document is in another shard.
fn answer(documents: &mut Shards, next: &mut usize, line: &str, body: &str) -> Answer {
    let (line, parameters) = line.split_once('?').unwrap_or((line, ""));
    let parameter = |name: &str| {
        let mut parameters = parameters
            .split('&')
            .filter_map(|part| part.split_once('='));
        parameters
            .find(|(other, _)| *other == name)
            .map(|(_, value)| value.replace("%20", " "))
    };
    let routing = parameter("routing");
    let known = documents.get(&routing);
    if let Some(number) = parameter("if_seq_no")
        && known.is_none_or(|(known, _)| known.to_string() != number)
    {
        return Answer::Json(409, CONFLICT.to_owned());
    }
    match (line, known) {
        ("GET /orders/_doc/1", Some(known)) => return ok(hit(routing.as_deref(), known)),
        ("GET /orders/_doc/1", None) => {
            return Answer::Json(404, r#"{"_id": "1", "found": false}"#.to_owned());
        }
        ("PUT /orders/_create/1", Some(_)) => return Answer::Json(409, CONFLICT.to_owned()),
        ("PUT /orders/_doc/1" | "PUT /orders/_create/1", _) => {
            documents.insert(routing, (*next, body.to_owned()));
        }
        ("DELETE /orders/_doc/1", _) => {
            documents.remove(&routing);
        }
        _ => return Answer::Json(400, "{}".to_owned()),
    }
    *next += 1;
    ok(format!(
        r#"{{"_index": "orders", "_id": "1", "_seq_no": {}, "_primary_term": 1}}"#,
        *next - 1
    ))
}

/// Starts a server with two documents that have the same identifier. The second one has a
/// routing.
fn host_with_two() -> (Host, Arc<Mutex<Shards>>) {
    let documents = Arc::new(Mutex::new(Shards::from([
        (None, (4, r#"{"n": 1}"#.to_owned())),
        (Some("mina k".to_owned()), (4, r#"{"n": 2}"#.to_owned())),
    ])));
    let next = Mutex::new(5);
    let host = Host::start_with("elastic", Password::text("pw"), {
        let documents = documents.clone();
        move |line, _, body| match line {
            "GET /" => ok(DESCRIPTION),
            "GET /orders?flat_settings=true" => ok(MAPPING),
            line if line.ends_with("/_refresh") => ok("{}"),
            line if line.contains("/_pit") => Answer::Json(403, FORBIDDEN.to_owned()),
            line if line.contains("/_search") => {
                let documents = lock(&documents);
                let hits = documents.iter();
                let hits: Vec<String> = hits
                    .map(|(routing, document)| hit(routing.as_deref(), document))
                    .collect();
                ok(format!(
                    r#"{{"hits": {{"total": {{"value": {}}}, "hits": [{}]}}}}"#,
                    hits.len(),
                    hits.join(", ")
                ))
            }
            line => answer(&mut lock(&documents), &mut lock(&next), line, body),
        }
    });
    (host.unwrap(), documents)
}

impl Host {
    /// Reads the documents of a place, as the window does.
    fn all(&self, place: &Place) -> Vec<Document> {
        let documents = self.store.documents().unwrap();
        let page = documents.page(place, &query(&[]), None, &Control::default());
        page.unwrap().documents
    }

    fn apply_to(
        &self,
        place: &Place,
        changes: &[DocumentChange],
    ) -> Result<ChangeReport<DocumentChange>, Error> {
        let permit = self.store.permit().unwrap();
        let documents = self.store.documents().unwrap();
        documents.apply(place, changes, permit, &Control::default())
    }
}

/// Returns a change of the field `n`.
fn set(before: &Document, n: i64) -> DocumentChange {
    let mut after = before.value.clone();
    if let Data::Object(fields) = &mut after {
        let mut fields = fields.iter_mut();
        fields.find(|(name, _)| name == "n").unwrap().1 = Data::integer(n);
    }
    DocumentChange::Replace {
        before: before.clone(),
        after,
    }
}

/// Returns the content of each document.
fn contents(documents: &Mutex<Shards>) -> Vec<(Option<String>, String)> {
    let documents = lock(documents);
    let contents = documents.iter();
    contents
        .map(|(routing, (_, content))| (routing.clone(), content.clone()))
        .collect()
}

#[test]
fn a_change_concerns_only_the_document_with_the_routing() {
    for place in [orders(), Place::new(PlaceKind::Alias, ["shop"])] {
        for position in [0, 1] {
            let (host, documents) = host_with_two();
            let start = contents(&documents);
            let other = 1 - position;
            let all = host.all(&place);
            assert_ne!(all[0].id, all[1].id);
            for is_deletion in [true, false] {
                // The reversal gives the document another version.
                let present = host.all(&place)[position].clone();
                let change = match is_deletion {
                    true => DocumentChange::Delete(present),
                    false => set(&present, 7),
                };
                let report = host.apply_to(&place, &[change]).unwrap();
                assert_eq!((report.applied, &report.failure), (1, &None));
                let changed = contents(&documents);
                assert!(changed.contains(&start[other]), "{changed:?}");
                assert!(!changed.contains(&start[position]), "{changed:?}");
                assert_eq!(changed.len(), if is_deletion { 1 } else { 2 });

                let undone = host.apply_to(&place, &report.undo).unwrap();
                assert_eq!((undone.applied, &undone.failure), (1, &None));
                assert_eq!(contents(&documents), start);
            }
        }
    }
}

#[test]
fn a_conflict_names_the_routing() {
    let subjects = ["the document \"1\"", "the document \"1\" (routing mina k)"];
    for (position, subject) in subjects.into_iter().enumerate() {
        let (host, documents) = host_with_two();
        let all = host.all(&orders());
        // Another user changes one of the documents.
        let routing = (position == 1).then(|| "mina k".to_owned());
        let theirs = (9, r#"{"n": 30}"#.to_owned());
        lock(&documents).insert(routing, theirs);
        let expected = contents(&documents);
        for change in [
            DocumentChange::Delete(all[position].clone()),
            set(&all[position], 7),
        ] {
            let error = host.apply_to(&orders(), &[change]).unwrap_err();
            assert_eq!(error, Error::Conflict(subject.to_owned()));
        }
        assert_eq!(contents(&documents), expected);
        // The change of the other document is still possible.
        let other = set(&all[1 - position], 7);
        let report = host.apply_to(&orders(), &[other]).unwrap();
        assert_eq!((report.applied, report.failure), (1, None));
    }
}

/// The document with the identifier 1 in an index of the data stream `logs`.
fn logged(index: &str) -> String {
    format!(
        r#"{{"_index": "{index}", "_id": "1", "_seq_no": 4, "_primary_term": 1, "found": true,
            "_source": {{"n": 1}}}}"#
    )
}

/// Starts a server with a data stream and other indexes. The server gives the answer to the
/// question for the indexes of the data stream.
fn host_with_stream(status: u16, indexes: &'static str) -> Host {
    let host = Host::start_with("elastic", Password::text("pw"), move |line, _, _| {
        let name = line.split('/').nth(1).unwrap_or_default();
        let index = name.split('?').next().unwrap_or_default();
        match line {
            "GET /" => ok(DESCRIPTION),
            "GET /_data_stream/logs" => Answer::Json(status, indexes.to_owned()),
            line if line.ends_with("?flat_settings=true") => {
                let stream = match index.starts_with(".ds-logs-") {
                    true => r#", "data_stream": "logs""#,
                    false => "",
                };
                ok(format!(r#"{{"{index}": {{"mappings": {{}}{stream}}}}}"#))
            }
            line if line.starts_with("GET") => ok(logged(index)),
            _ => ok(SAVED.replace("orders", index)),
        }
    });
    host.unwrap()
}

#[test]
fn only_the_newest_index_of_a_data_stream_gets_its_documents_back() {
    const STREAM: &str = r#"{"data_streams": [{"name": "logs", "indices": [
        {"index_name": ".ds-logs-1", "index_uuid": "a"},
        {"index_name": ".ds-logs-2", "index_uuid": "b"}]}]}"#;
    // The next new document creates another index.
    const ROLLOVER: &str = r#"{"data_streams": [{"name": "logs", "rollover_on_write": true,
        "indices": [{"index_name": ".ds-logs-2", "index_uuid": "b"}]}]}"#;
    const NO_ROLLOVER: &str = r#"{"data_streams": [{"name": "logs", "rollover_on_write": false,
        "indices": [{"index_name": ".ds-logs-2", "index_uuid": "b"}]}]}"#;
    let place = Place::new(PlaceKind::DataStream, ["logs"]);
    let present = |index: &str| {
        let mut hit = Data::parse(&logged(index)).unwrap();
        crate::store::search::changes::document(&place, &mut hit)
    };
    let [old, new] = [".ds-logs-1", ".ds-logs-2"].map(present);
    let delete = |document: &Document| DocumentChange::Delete(document.clone());
    for (changes, status, answer, undo) in [
        (vec![delete(&new)], 200, STREAM, 1),
        // The server would store the document in the newest index.
        (vec![delete(&old)], 200, STREAM, 0),
        (vec![delete(&new), delete(&old)], 200, STREAM, 0),
        (vec![set(&old, 2), delete(&new)], 200, STREAM, 2),
        (vec![delete(&new)], 200, ROLLOVER, 0),
        (vec![delete(&new)], 200, NO_ROLLOVER, 1),
        // The app does not know the newest index.
        (vec![delete(&new)], 403, FORBIDDEN, 0),
        (vec![delete(&new)], 200, r#"{"data_streams": []}"#, 0),
        // A change keeps its index.
        (vec![set(&old, 2)], 403, FORBIDDEN, 1),
    ] {
        let host = host_with_stream(status, answer);
        let report = host.apply_to(&place, &changes).unwrap();
        assert_eq!((report.applied, &report.failure), (changes.len(), &None));
        assert_eq!(report.undo.len(), undo, "{changes:?}");
    }
}

/// The server accepts a new document in an index only if no data stream has the index.
#[test]
fn an_index_of_a_data_stream_gets_no_document_back() {
    for (place, index, undo) in [
        (
            Place::new(PlaceKind::Index, [".ds-logs-2"]),
            ".ds-logs-2",
            0,
        ),
        (Place::new(PlaceKind::Alias, ["shop"]), ".ds-logs-2", 0),
        // A request to an alias can name the index.
        (Place::new(PlaceKind::Alias, ["shop"]), "orders-1", 1),
        (Place::new(PlaceKind::Index, ["orders-1"]), "orders-1", 1),
    ] {
        let host = host_with_stream(403, FORBIDDEN);
        let mut hit = Data::parse(&logged(index)).unwrap();
        let present = crate::store::search::changes::document(&place, &mut hit);
        let delete = DocumentChange::Delete(present.clone());
        let report = host.apply_to(&place, &[delete]).unwrap();
        assert_eq!((report.applied, &report.failure), (1, &None));
        assert_eq!(report.undo.len(), undo, "{place:?} {index}");
        assert!(host.requests("_data_stream").is_empty());
        // A change keeps its index.
        let report = host.apply_to(&place, &[set(&present, 2)]).unwrap();
        assert_eq!((report.applied, report.undo.len()), (1, 1), "{place:?}");
    }
}

#[test]
fn a_change_has_a_report_without_the_end_of_its_refresh() {
    let host = Host::start(|line, _| match line {
        "GET /orders?flat_settings=true" => ok(MAPPING),
        "GET /_tasks?group_by=none" => ok(NO_TASKS),
        "POST /orders/_refresh" => {
            thread::sleep(Duration::from_secs(60));
            Answer::Close
        }
        _ => ok(SAVED),
    });
    let control = Control::default();
    let (report, time) = thread::scope(|scope| {
        let report = scope.spawn(|| host.apply(&[replace("1")], &control));
        host.wait_for("_refresh");
        let start = Instant::now();
        control.cancel();
        (report.join().unwrap().unwrap(), start.elapsed())
    });
    assert_eq!((report.applied, report.failure), (1, None));
    assert_eq!(report.undo.len(), 1);
    assert!(time < CANCEL_TIMEOUT, "{time:?}");
}

#[test]
fn a_canceled_check_changes_nothing() {
    let host = Host::start(|line, _| match line {
        "GET /orders?flat_settings=true" => {
            thread::sleep(Duration::from_secs(60));
            Answer::Close
        }
        "GET /_tasks?group_by=none" => ok(NO_TASKS),
        _ => ok(SAVED),
    });
    let control = Control::default();
    let result = thread::scope(|scope| {
        let report = scope.spawn(|| host.apply(&[replace("1")], &control));
        host.wait_for("flat_settings");
        control.cancel();
        report.join().unwrap()
    });
    assert!(result.is_err(), "{result:?}");
    assert!(host.requests("PUT").is_empty());
    assert!(host.requests("_refresh").is_empty());
}
