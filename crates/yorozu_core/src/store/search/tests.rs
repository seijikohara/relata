//! The requests for Elasticsearch, and the ends of requests that a real server does not
//! produce on demand. The answers follow the documentation of Elasticsearch.

mod changes;
mod console;

use std::{
    io::{Read as _, Write as _},
    net::{TcpListener, TcpStream},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicUsize, Ordering::SeqCst},
    },
    thread,
    time::{Duration, Instant},
};

use crate::{
    ChangeReport, Control, Data, DataStore, Direction, Document, DocumentChange, DocumentQuery,
    Error, Password, Place, PlaceKind, Profile, Server, Target, Tls, connection::lock,
    link::CANCEL_TIMEOUT,
};

/// The time between two looks at a condition.
const PAUSE: Duration = Duration::from_millis(5);
const DESCRIPTION: &str = r#"{"name": "node", "version": {"number": "9.2.0",
    "build_flavor": "default"}, "tagline": "You Know, for Search"}"#;
const MAPPING: &str = r#"{"orders": {"aliases": {}, "mappings": {"properties": {
    "title": {"type": "text", "fields": {"raw": {"type": "keyword"}}}}}, "settings": {}}}"#;
const FORBIDDEN: &str = r#"{"error": {"root_cause": [{"type": "security_exception",
    "reason": "action is unauthorized"}], "type": "security_exception",
    "reason": "action is unauthorized"}, "status": 403}"#;
const CONFLICT: &str = r#"{"error": {"type": "version_conflict_engine_exception",
    "reason": "[2]: version conflict"}, "status": 409}"#;
const SAVED: &str = r#"{"_index": "orders", "_id": "1", "_version": 2, "result": "updated",
    "_shards": {"total": 2, "successful": 1, "failed": 0}, "_seq_no": 9, "_primary_term": 1}"#;
const NO_TASKS: &str = r#"{"tasks": []}"#;

/// What the server sends for a request.
enum Answer {
    Json(u16, String),
    /// The end of the connection.
    Close,
}

fn ok(body: impl Into<String>) -> Answer {
    Answer::Json(200, body.into())
}

/// A server that answers as Elasticsearch.
struct Host {
    store: Arc<DataStore>,
    /// The method, the path, and the body of each request.
    log: Arc<Mutex<Vec<String>>>,
}

impl Host {
    /// Starts the server. The function receives the method with the path, and the body.
    fn start(answer: impl Fn(&str, &str) -> Answer + Send + Sync + 'static) -> Self {
        Self::start_with(
            "elastic",
            Password::text("pw"),
            move |line, _, body| match (line, looked_up(line)) {
                ("GET /", _) => ok(DESCRIPTION),
                // The content of `document`.
                (_, Some(id)) => stored(id, "4", r#"{"n": 1}"#),
                (line, None) => answer(line, body),
            },
        )
        .unwrap()
    }

    /// Starts a server that also decides about the sign-in. The function also receives the
    /// headers.
    fn start_with(
        user: &str,
        password: Password,
        answer: impl Fn(&str, &str, &str) -> Answer + Send + Sync + 'static,
    ) -> Result<Self, Error> {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let log = Arc::new(Mutex::new(Vec::new()));
        let answer = Arc::new(answer);
        thread::spawn({
            let log = log.clone();
            move || {
                for stream in listener.incoming() {
                    let (log, answer) = (log.clone(), answer.clone());
                    thread::spawn(move || serve(stream.unwrap(), &log, &*answer));
                }
            }
        });
        let profile = Profile::new(Target::Search(Server {
            host: "127.0.0.1".to_owned(),
            port,
            user: user.to_owned(),
            database: None,
            tls: Tls::Off,
            tunnel: None,
        }));
        let store = DataStore::open(profile, password, &Control::default())?;
        Ok(Self {
            store: Arc::new(store),
            log,
        })
    }

    fn page(&self, query: &DocumentQuery) -> Result<crate::DocumentPage, Error> {
        let documents = self.store.documents().unwrap();
        documents.page(&orders(), query, None, &Control::default())
    }

    fn apply(
        &self,
        changes: &[DocumentChange],
        control: &Control,
    ) -> Result<ChangeReport<DocumentChange>, Error> {
        let documents = self.store.documents().unwrap();
        documents.apply(&orders(), changes, self.store.permit().unwrap(), control)
    }

    /// Returns the requests with a text.
    fn requests(&self, part: &str) -> Vec<String> {
        let log = lock(&self.log);
        log.iter()
            .filter(|line| line.contains(part))
            .cloned()
            .collect()
    }

    fn wait_for(&self, part: &str) {
        while self.requests(part).is_empty() {
            thread::sleep(PAUSE);
        }
    }
}

fn orders() -> Place {
    Place::new(PlaceKind::Index, ["orders"])
}

fn serve(
    mut stream: TcpStream,
    log: &Mutex<Vec<String>>,
    answer: &dyn Fn(&str, &str, &str) -> Answer,
) -> Option<()> {
    loop {
        let mut head = Vec::new();
        let mut byte = [0];
        while !head.ends_with(b"\r\n\r\n") {
            stream.read_exact(&mut byte).ok()?;
            head.push(byte[0]);
        }
        let head = String::from_utf8(head).unwrap();
        let length = head.lines().find_map(|line| {
            let (name, value) = line.split_once(": ")?;
            let is_length = name.eq_ignore_ascii_case("content-length");
            is_length.then(|| value.parse().unwrap())
        });
        let mut body = vec![0; length.unwrap_or(0)];
        stream.read_exact(&mut body).ok()?;
        let body = String::from_utf8(body).unwrap();
        let line = head.lines().next()?.strip_suffix(" HTTP/1.1")?;
        lock(log).push(format!("{line} {body}"));
        match answer(line, &head, &body) {
            Answer::Close => return None,
            Answer::Json(status, body) => {
                let head = format!(
                    "HTTP/1.1 {status} X\r\nX-elastic-product: Elasticsearch\r\n\
                     Content-Length: {}\r\n\r\n",
                    body.len()
                );
                stream.write_all((head + &body).as_bytes()).ok()?;
            }
        }
    }
}

/// Returns the identifier in a request for one document.
fn looked_up(line: &str) -> Option<&str> {
    let id = line.strip_prefix("GET /orders/_doc/")?;
    id.strip_suffix("?_source_exclude_vectors=false")
}

/// Answers the request for one document.
fn stored(id: &str, number: &str, content: &str) -> Answer {
    ok(format!(
        r#"{{"_index": "orders", "_id": "{id}", "_version": 1, "_seq_no": {number},
            "_primary_term": 1, "found": true, "_source": {content}}}"#
    ))
}

fn hits(ids: &[usize]) -> Answer {
    let hits: Vec<String> = ids
        .iter()
        .map(|id| {
            format!(
                r#"{{"_index": "orders", "_id": "{id}", "_seq_no": {id}, "_primary_term": 1,
                    "_source": {{"n": {id}}}, "sort": [{id}, {id}]}}"#
            )
        })
        .collect();
    ok(format!(
        r#"{{"pit_id": "next", "took": 1, "timed_out": false, "hits": {{"total": {{"value": 3,
            "relation": "eq"}}, "hits": [{}]}}}}"#,
        hits.join(", ")
    ))
}

fn query(sort: &[&str]) -> DocumentQuery {
    let sort = sort
        .iter()
        .map(|name| ((*name).to_owned(), Direction::Ascending));
    DocumentQuery {
        filter: "n:>0".to_owned(),
        sort: sort.collect(),
        page_size: 2,
    }
}

fn document(id: &str) -> Document {
    Document {
        id: Data::text(id),
        value: Data::parse(&format!(r#"{{"_id": "{id}", "n": 1}}"#)).unwrap(),
        version: Some("4/1".to_owned()),
    }
}

fn replace(id: &str) -> DocumentChange {
    DocumentChange::Replace {
        before: document(id),
        after: Data::parse(&format!(r#"{{"_id": "{id}", "n": 2}}"#)).unwrap(),
    }
}

#[test]
fn a_list_of_elasticsearch_uses_a_point_in_time() {
    let host = Host::start(|line, body| match line {
        "GET /orders/_mapping" => ok(MAPPING),
        "POST /orders/_pit?keep_alive=5m" => ok(r#"{"id": "first", "_shards": {}}"#),
        "DELETE /_pit" => ok(r#"{"succeeded": true, "num_freed": 1}"#),
        _ if body.contains("search_after") => hits(&[3]),
        _ => hits(&[1, 2, 3]),
    });
    let query = query(&["title"]);
    let page = host.page(&query).unwrap();
    assert_eq!(page.documents.len(), 2);
    assert_eq!(page.documents[0].version.as_deref(), Some("1/1"));
    assert_eq!(page.documents[0].value.to_text(), r#"{"_id": "1", "n": 1}"#);
    let documents = host.store.documents().unwrap();
    let last = documents.page(&orders(), &query, page.next.as_ref(), &Control::default());
    let last = last.unwrap();
    assert_eq!((last.documents.len(), last.next), (1, None));

    let searches = host.requests("/_search");
    assert_eq!(searches.len(), 2);
    let line = "POST /_search?allow_partial_search_results=false {";
    assert!(
        searches.iter().all(|search| search.starts_with(line)),
        "{searches:?}"
    );
    assert!(
        searches[0].contains(r#""pit": {"id": "first""#),
        "{searches:?}"
    );
    assert!(
        searches[1].contains(r#""pit": {"id": "next""#),
        "{searches:?}"
    );
    assert!(
        searches[1].contains(r#""search_after": [2, 2]"#),
        "{searches:?}"
    );
    assert!(
        searches[1].contains(r#""title.raw": {"order": "asc""#),
        "{searches:?}"
    );
    // A change needs the vectors, and this version leaves them out otherwise.
    assert!(
        searches[0].contains(r#""_source": {"exclude_vectors": false}"#),
        "{searches:?}"
    );
    assert_eq!(host.requests("DELETE"), [r#"DELETE /_pit {"id": "next"}"#]);
}

#[test]
fn a_list_without_a_point_in_time_skips_documents() {
    let host = Host::start(|line, _| match line {
        "POST /orders/_pit?keep_alive=5m" => Answer::Json(403, FORBIDDEN.to_owned()),
        _ => hits(&[1, 2]),
    });
    let page = host.page(&query(&[])).unwrap();
    assert_eq!(page.next.unwrap().0, r#"{"from": 2, "sort": []}"#);
    let searches = host.requests("/orders/_search");
    assert!(
        searches[0].contains(r#""from": 0, "size": 2"#),
        "{searches:?}"
    );
}

#[test]
fn a_point_in_time_can_expire() {
    // The answer has no explanation at its first level.
    let missing = r#"{"error": {"root_cause": [{"type": "search_context_missing_exception",
        "reason": "No search context found for id [7]"}],
        "type": "search_phase_execution_exception", "reason": "all shards failed",
        "phase": "query", "grouped": true, "failed_shards": [{"shard": 0, "index": null,
        "reason": {"type": "search_context_missing_exception",
        "reason": "No search context found for id [7]"}}]}, "status": 404}"#;
    let host = Host::start(|line, body| match line {
        "POST /orders/_pit?keep_alive=5m" => ok(r#"{"id": "first"}"#),
        _ if body.contains("search_after") => Answer::Json(404, missing.to_owned()),
        _ => hits(&[1, 2, 3]),
    });
    let next = host.page(&query(&[])).unwrap().next;
    let documents = host.store.documents().unwrap();
    let page = documents.page(&orders(), &query(&[]), next.as_ref(), &Control::default());
    let error = page.unwrap_err();
    assert!(error.to_string().contains("from its start"), "{error}");
}

#[test]
fn only_a_read_starts_again_after_the_loss_of_the_connection() {
    let count = Arc::new(AtomicUsize::new(0));
    let host = Host::start({
        let count = count.clone();
        move |line, _| match line {
            "GET /orders?flat_settings=true" => ok(MAPPING),
            "POST /orders/_count" if count.fetch_add(1, SeqCst) > 0 => ok(r#"{"count": 3}"#),
            _ => Answer::Close,
        }
    });
    let documents = host.store.documents().unwrap();
    assert_eq!(documents.count(&orders(), "", &Control::default()), Ok(3));
    assert_eq!(count.load(SeqCst), 2);

    let error = host
        .apply(&[replace("1")], &Control::default())
        .unwrap_err();
    assert!(matches!(error, Error::ConnectionLost(_)), "{error:?}");
    assert_eq!(host.requests("PUT").len(), 1);
}

#[test]
fn a_failure_ends_the_changes() {
    let host = Host::start(|line, _| match line {
        "GET /orders?flat_settings=true" => ok(MAPPING),
        "POST /orders/_refresh" => Answer::Json(403, FORBIDDEN.to_owned()),
        line if line.starts_with("PUT /orders/_doc/2") => Answer::Json(409, CONFLICT.to_owned()),
        _ => ok(SAVED),
    });
    let changes = [replace("1"), replace("2"), replace("3")];
    let report = host.apply(&changes, &Control::default()).unwrap();
    assert_eq!(report.applied, 1);
    assert_eq!(
        report.failure,
        Some(Error::Conflict("the document \"2\"".to_owned()))
    );
    let [DocumentChange::Replace { before, after }] = report.undo.as_slice() else {
        panic!("{:?}", report.undo);
    };
    assert_eq!(before.version.as_deref(), Some("9/1"));
    assert_eq!(*after, document("1").value);
    assert_eq!(host.requests("PUT").len(), 2);
    let error = host.apply(&changes[1..], &Control::default()).unwrap_err();
    assert!(matches!(error, Error::Conflict(_)), "{error:?}");
}

#[test]
fn a_canceled_change_reports_what_the_server_did() {
    let is_released = Arc::new(AtomicBool::new(false));
    let host = Host::start({
        let is_released = is_released.clone();
        move |line, _| match line {
            "GET /orders?flat_settings=true" => ok(MAPPING),
            "GET /_tasks?group_by=none" => {
                is_released.store(true, SeqCst);
                ok(NO_TASKS)
            }
            line if line.starts_with("PUT") => {
                while !is_released.load(SeqCst) {
                    thread::sleep(PAUSE);
                }
                ok(SAVED)
            }
            _ => ok("{}"),
        }
    });
    let control = Control::default();
    let report = thread::scope(|scope| {
        let report = scope.spawn(|| host.apply(&[replace("1"), replace("2")], &control));
        host.wait_for("PUT");
        control.cancel();
        report.join().unwrap().unwrap()
    });
    assert_eq!((report.applied, report.failure), (1, Some(Error::Canceled)));
    assert_eq!(report.undo.len(), 1);
    assert_eq!(host.requests("PUT").len(), 1);
    // The next search of the window shows the change.
    assert_eq!(host.requests("POST /orders/_refresh").len(), 1);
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

#[test]
fn a_canceled_search_needs_a_confirmation() {
    for (status, tasks, expected) in [
        (200, NO_TASKS, Some(Error::Canceled)),
        (403, FORBIDDEN, None),
    ] {
        let host = Host::start(move |line, _| match line {
            "GET /_tasks?group_by=none" => Answer::Json(status, tasks.to_owned()),
            _ => {
                thread::sleep(Duration::from_secs(60));
                Answer::Close
            }
        });
        let control = Control::default();
        let error = thread::scope(|scope| {
            let documents = host.store.documents().unwrap();
            let count = scope.spawn(|| documents.count(&orders(), "", &control));
            host.wait_for("_count");
            control.cancel();
            count.join().unwrap().unwrap_err()
        });
        match expected {
            Some(expected) => assert_eq!(error, expected),
            None => assert!(matches!(error, Error::CancelFailed(_)), "{error:?}"),
        }
    }
}

#[test]
fn an_index_without_its_content_accepts_only_some_changes() {
    let host = Host::start(|line, _| match line {
        "GET /orders?flat_settings=true" => {
            ok(r#"{"orders": {"mappings": {"_source": {"enabled": false}}}}"#)
        }
        _ => ok(SAVED),
    });
    let error = host
        .apply(&[replace("1")], &Control::default())
        .unwrap_err();
    assert!(error.to_string().contains("does not store"), "{error}");
    assert!(host.requests("PUT").is_empty());
    let delete = DocumentChange::Delete(document("1"));
    let report = host.apply(&[delete], &Control::default()).unwrap();
    assert_eq!((report.applied, report.undo.len()), (1, 0));
}

#[test]
fn an_api_key_signs_in() {
    let answer = |line: &str, head: &str, _: &str| {
        let is_valid = head
            .to_ascii_lowercase()
            .contains("authorization: apikey a2v5\r\n");
        match line {
            _ if !is_valid => Answer::Json(
                401,
                r#"{"error": {"type": "security_exception",
                "reason": "missing authentication credentials"}, "status": 401}"#
                    .to_owned(),
            ),
            "GET /" => ok(DESCRIPTION),
            _ => ok(r#"{"count": 1}"#),
        }
    };
    let host = Host::start_with("", Password::text("a2v5"), answer).unwrap();
    assert_eq!(host.store.info().product, "Elasticsearch");
    let documents = host.store.documents().unwrap();
    assert_eq!(documents.count(&orders(), "", &Control::default()), Ok(1));
    for (user, password) in [("elastic", Password::text("a2v5")), ("", Password::none())] {
        let error = Host::start_with(user, password, answer).err().unwrap();
        let text = "missing authentication credentials".to_owned();
        assert_eq!(error, Error::Authentication(text));
    }
}

#[test]
fn a_store_gets_a_new_password() {
    let file = tempfile::NamedTempFile::new().unwrap();
    std::fs::write(file.path(), "first").unwrap();
    // The server changes the password after the sign-in.
    let requests = AtomicUsize::new(0);
    let answer = move |line: &str, head: &str, _: &str| {
        let password = match requests.fetch_add(1, SeqCst) {
            0 => "ZWxhc3RpYzpmaXJzdA==",
            _ => "ZWxhc3RpYzpzZWNvbmQ=",
        };
        match line {
            _ if !head.contains(password) => Answer::Json(401, "{}".to_owned()),
            "GET /" => ok(DESCRIPTION),
            _ => ok(r#"{"count": 1}"#),
        }
    };
    let password = Password::command(format!("cat '{}'", file.path().display()));
    let host = Host::start_with("elastic", password, answer).unwrap();
    std::fs::write(file.path(), "second").unwrap();
    let documents = host.store.documents().unwrap();
    assert_eq!(documents.count(&orders(), "", &Control::default()), Ok(1));
}

/// Starts a server whose documents have another content than the user saw. The versions are
/// the same.
fn host_with(content: Option<&'static str>) -> Host {
    let answer = move |line: &str, _: &str, _: &str| match (line, looked_up(line), content) {
        ("GET /", ..) => ok(DESCRIPTION),
        ("GET /orders?flat_settings=true", ..) => ok(MAPPING),
        (_, Some(id), Some(content)) => stored(id, "4", content),
        (_, Some(_), None) => Answer::Json(
            404,
            r#"{"_index": "orders", "_id": "1", "found": false}"#.to_owned(),
        ),
        _ => ok(SAVED),
    };
    Host::start_with("elastic", Password::text("pw"), answer).unwrap()
}

#[test]
fn a_document_of_a_new_index_with_the_same_name_is_a_conflict() {
    for content in [Some(r#"{"n": 1.0}"#), Some(r#"{"n": 1, "m": 2}"#), None] {
        let host = host_with(content);
        for change in [replace("1"), DocumentChange::Delete(document("1"))] {
            let error = host.apply(&[change], &Control::default()).unwrap_err();
            let expected = Error::Conflict("the document \"1\"".to_owned());
            assert_eq!(error, expected, "{content:?}");
        }
        assert!(host.requests("PUT").is_empty());
        assert!(host.requests("DELETE").is_empty());
    }
}

#[test]
fn the_same_content_with_many_digits_can_change() {
    let content = r#"{"n": 12345678901234567890.10, "_inference_fields": {}}"#;
    let host = host_with(Some(content));
    let before = Document {
        value: Data::parse(r#"{"_id": "1", "n": 12345678901234567890.10}"#).unwrap(),
        ..document("1")
    };
    let delete = DocumentChange::Delete(before);
    let report = host.apply(&[delete], &Control::default()).unwrap();
    assert_eq!(report.applied, 1);
    let deletions = host.requests("DELETE");
    assert_eq!(
        deletions,
        ["DELETE /orders/_doc/1?if_seq_no=4&if_primary_term=1 "]
    );
}

#[test]
fn a_reversal_expects_the_content_that_the_server_stored() {
    // The server can add fields to a new content, and other users can change it at once.
    for (number, expected) in [
        ("9", r#"{"_id": "1", "n": 2, "at": 5}"#),
        ("10", r#"{"_id": "1", "n": 2}"#),
    ] {
        let is_changed = AtomicBool::new(false);
        let answer = move |line: &str, _: &str, _: &str| match (line, looked_up(line)) {
            ("GET /", _) => ok(DESCRIPTION),
            ("GET /orders?flat_settings=true", _) => ok(MAPPING),
            (_, Some(id)) if is_changed.load(SeqCst) => stored(id, number, r#"{"n": 2, "at": 5}"#),
            (_, Some(id)) => stored(id, "4", r#"{"n": 1}"#),
            (line, None) => {
                is_changed.fetch_or(line.starts_with("PUT"), SeqCst);
                ok(SAVED)
            }
        };
        let host = Host::start_with("elastic", Password::text("pw"), answer).unwrap();
        let report = host.apply(&[replace("1")], &Control::default()).unwrap();
        let [DocumentChange::Replace { before, after }] = report.undo.as_slice() else {
            panic!("{:?}", report.undo);
        };
        assert_eq!(before.value.to_text(), expected);
        assert_eq!(before.version.as_deref(), Some("9/1"));
        assert_eq!(*after, document("1").value);
    }
}

#[test]
fn the_reversal_of_a_new_document_uses_the_routing_of_the_alias() {
    let host = Host::start(|line, _| match line {
        "GET /shop?flat_settings=true" => ok(
            r#"{"orders": {"aliases": {"shop": {"index_routing": "r 1", "search_routing": "r 1"}},
                "mappings": {}}, "old": {"aliases": {"shop": {"index_routing": "2"}}}}"#,
        ),
        line if line.starts_with("GET") => Answer::Json(403, FORBIDDEN.to_owned()),
        _ => ok(SAVED),
    });
    let shop = Place::new(PlaceKind::Alias, ["shop"]);
    let documents = host.store.documents().unwrap();
    let apply = |change: &DocumentChange| {
        let permit = host.store.permit().unwrap();
        let changes = std::slice::from_ref(change);
        documents.apply(&shop, changes, permit, &Control::default())
    };
    for (text, routing) in [
        (r#"{"_id": "1", "n": 1}"#, "r 1"),
        (r#"{"_id": "1", "_routing": "own", "n": 1}"#, "own"),
    ] {
        let insert = DocumentChange::Insert(Data::parse(text).unwrap());
        let report = apply(&insert).unwrap();
        let [DocumentChange::Delete(document)] = report.undo.as_slice() else {
            panic!("{:?}", report.undo);
        };
        let expected =
            format!(r#"{{"_index": "orders", "_id": "1", "_routing": "{routing}", "n": 1}}"#);
        assert_eq!(document.value.to_text(), expected);
        let plan = documents.plan(&shop, &report.undo).unwrap();
        let end = format!("&routing={}", routing.replace(' ', "%20"));
        assert!(plan.commands[0].ends_with(&end), "{plan:?}");
    }
}

#[test]
fn a_list_of_places_needs_only_the_names() {
    let names = r#"{"indices": [{"name": "orders", "attributes": ["open"]}], "aliases": [],
        "data_streams": []}"#;
    for (status, expected) in [(200, Some(4)), (403, None), (500, None)] {
        let host = Host::start(move |line, _| match line {
            line if line.starts_with("GET /_resolve/index/") => ok(names),
            line if line.starts_with("GET /_cat/indices") => {
                ok(r#"[{"index": "orders", "docs.count": "4"}]"#)
            }
            line if line.starts_with("GET /_field_caps?") && status == 200 => ok("{}"),
            _ => Answer::Json(status, FORBIDDEN.to_owned()),
        });
        let places = host.store.places(None, &Control::default()).unwrap();
        assert_eq!(places.len(), 1);
        assert_eq!(places[0].count, expected, "{status}");
        let request = "GET /_field_caps?fields=*&include_unmapped=true&expand_wildcards=all\
                       &filter_path=fields.*.nested ";
        assert_eq!(host.requests("_field_caps"), [request]);
    }
}
