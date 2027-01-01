use std::{
    sync::atomic::{AtomicUsize, Ordering::SeqCst},
    time::Instant,
};

use super::*;
use crate::{Direction, Mark};

/// The time that a canceled read can take.
const SOON: Duration = Duration::from_secs(5);

fn ids(documents: &[Document]) -> Vec<&str> {
    let ids = documents.iter().map(|document| document.id.get("id"));
    ids.map(|id| id.and_then(Data::as_text).unwrap()).collect()
}

fn page(
    host: &Host,
    place: &Place,
    query: &DocumentQuery,
    after: Option<&Mark>,
) -> Result<crate::DocumentPage, Error> {
    let documents = host.store.documents().unwrap();
    documents.page(place, query, after, &Control::default())
}

#[test]
fn the_server_decides_about_the_sign_in() {
    let open = |code: &'static str| {
        Host::start_with(Password::text("s3cret"), move |_| failed(code)).map(|host| host.store)
    };
    for code in ["UnrecognizedClientException", "InvalidSignatureException"] {
        let error = open(code).unwrap_err();
        assert_eq!(error, Error::Authentication("The reason.".to_owned()));
    }
    // The server knows the user, who cannot list the tables.
    let store = open("AccessDeniedException").unwrap();
    let info = store.info();
    assert_eq!(
        (info.product.as_str(), info.version.as_str()),
        ("DynamoDB", "2012-08-10")
    );
    assert_eq!(info.database.as_deref(), Some("us-east-1"));
    let error = store.places(None, &Control::default()).unwrap_err();
    assert!(matches!(error, Error::Server(_)), "{error:?}");
}

#[test]
fn a_password_command_runs_again_for_an_expired_key() {
    let folder = tempfile::tempdir().unwrap();
    let file = folder.path().join("count");
    std::fs::write(&file, "").unwrap();
    let file = file.display();
    let command = format!(
        "printf x >> '{file}'; printf '{{\"Version\": 1, \"AccessKeyId\": \"%s\", \
         \"SecretAccessKey\": \"s\", \"SessionToken\": \"t\"}}' \"KEY$(cat '{file}')\""
    );
    let host = Host::start_with(Password::command(command), |request| {
        let is_old = request.head.contains("KEYx/");
        match request.operation.as_str() {
            "ListTables" if !is_old => ok(json!({"TableNames": []})),
            "ListTables" if lock(&FIRST).take().is_some() => ok(json!({"TableNames": []})),
            _ if is_old => failed("ExpiredTokenException"),
            "DescribeTable" => ok(json!({"Table": table("orders")})),
            _ => ok(json!({"Items": items(&["1"])})),
        }
    })
    .unwrap();
    let result = page(&host, &orders(), &query("", 10), None).unwrap();
    assert_eq!(ids(&result.documents), ["1"]);
    let requests = host.requests("DescribeTable");
    assert_eq!(requests.len(), 2);
    assert!(requests[1].head.contains("KEYxx/"), "{requests:?}");
    assert!(requests[1].head.contains("x-amz-security-token: t\r\n"));
    assert_eq!(
        std::fs::read_to_string(folder.path().join("count")).unwrap(),
        "xx"
    );
}

/// The permission for the first sign-in.
static FIRST: Mutex<Option<()>> = Mutex::new(Some(()));

#[test]
fn a_condition_reads_until_the_page_is_full() {
    let host = Host::start(|request| {
        let (ids, next): (&[&str], _) = match request.body["NextToken"].as_str() {
            None => (&["1"], json!("a")),
            // The server examined items without a match.
            Some("a") => (&[], json!("b")),
            Some("b") => (&["2", "3"], json!("c")),
            _ => (&["4"], Value::Null),
        };
        let mut answer = json!({ "Items": items(ids) });
        if !next.is_null() {
            answer["NextToken"] = next;
        }
        ok(answer)
    });
    let query = DocumentQuery {
        sort: vec![("id".to_owned(), Direction::Descending)],
        ..query(" \"id\" > '0' ", 2)
    };
    let first = page(&host, &orders(), &query, None).unwrap();
    // No item gets lost if the last answer has more items than the page needs.
    assert_eq!(ids(&first.documents), ["1", "2", "3"]);
    let last = page(&host, &orders(), &query, first.next.as_ref()).unwrap();
    assert_eq!((ids(&last.documents), last.next), (vec!["4"], None));
    let requests = host.requests("ExecuteStatement");
    assert_eq!(requests.len(), 4);
    for request in &requests {
        assert_eq!(
            request.body["Statement"],
            r#"SELECT * FROM "orders" WHERE "id" > '0' ORDER BY "id" DESC"#
        );
        assert_eq!(request.body["Limit"], 2);
        assert_eq!(request.body["ConsistentRead"], true);
    }
    // A mark belongs to its kind of list.
    let error = page(&host, &orders(), &super::query("", 2), first.next.as_ref()).unwrap_err();
    assert!(matches!(error, Error::NotPossible(_)), "{error:?}");
}

#[test]
fn a_list_without_a_condition_continues_after_a_key() {
    let host = Host::start(|request| {
        let after = request.body["ExclusiveStartKey"]["id"]["S"].as_str();
        let last = |id: &str| json!({"id": {"S": id}});
        ok(match after {
            None => json!({"Items": items(&["1"]), "LastEvaluatedKey": last("1")}),
            Some("1") => json!({"Items": items(&["2"]), "LastEvaluatedKey": last("2")}),
            _ => json!({"Items": items(&["3"])}),
        })
    });
    let first = page(&host, &orders(), &query("", 2), None).unwrap();
    assert_eq!(ids(&first.documents), ["1", "2"]);
    let last = page(&host, &orders(), &query("", 2), first.next.as_ref()).unwrap();
    assert_eq!((ids(&last.documents), last.next), (vec!["3"], None));
    let limits: Vec<Value> = host
        .requests("Scan")
        .iter()
        .map(|request| request.body["Limit"].clone())
        .collect();
    assert_eq!(limits, [2, 1, 2]);
}

#[test]
fn only_a_global_index_reads_without_the_latest_changes() {
    let host = Host::start(|_| ok(json!({"Items": [], "Count": 0})));
    for (name, is_consistent) in [("by-status", false), ("local", true)] {
        let index = Place::new(PlaceKind::SecondaryIndex, ["orders", name]);
        page(&host, &index, &query("", 2), None).unwrap();
        let request = host.requests("Scan").pop().unwrap();
        assert_eq!(request.body["IndexName"], name);
        assert_eq!(request.body["ConsistentRead"], is_consistent);
        page(&host, &index, &query("a = 1", 2), None).unwrap();
        let request = host.requests("ExecuteStatement").pop().unwrap();
        let statement = format!(r#"SELECT * FROM "orders"."{name}" WHERE a = 1"#);
        assert_eq!(request.body["Statement"], statement);
        assert_eq!(request.body["ConsistentRead"], is_consistent);
    }
    let documents = host.store.documents().unwrap();
    let index = Place::new(PlaceKind::SecondaryIndex, ["orders", "by-status"]);
    assert_eq!(documents.example(&index), r#""status" = 42"#);
    assert_eq!(documents.example(&orders()), r#""id" = '42'"#);
}

#[test]
fn a_count_adds_all_answers() {
    let host = Host::start(|request| {
        let is_first = request.body["ExclusiveStartKey"].is_null();
        ok(match (request.operation.as_str(), is_first) {
            ("Scan", true) => json!({"Count": 5, "LastEvaluatedKey": {"id": {"S": "5"}}}),
            ("Scan", false) => json!({"Count": 2}),
            _ if request.body["NextToken"].is_null() => {
                json!({"Items": items(&["1", "2"]), "NextToken": "a"})
            }
            _ => json!({"Items": items(&["3"])}),
        })
    });
    let documents = host.store.documents().unwrap();
    let count = |filter: &str| documents.count(&orders(), filter, &Control::default());
    assert_eq!(count(""), Ok(7));
    assert_eq!(count("a = 1"), Ok(3));
    let request = host.requests("ExecuteStatement").pop().unwrap();
    assert_eq!(
        request.body["Statement"],
        r#"SELECT "id" FROM "orders" WHERE a = 1"#
    );
    assert!(matches!(count("a = 1; b"), Err(Error::Syntax(_))));
}

#[test]
fn a_mistake_has_its_position_in_the_condition() {
    let host = Host::start(|request| {
        let statement = request.body["Statement"].as_str().unwrap();
        let Some(mark) = statement.find(['@', '#']) else {
            return failed("ValidationException");
        };
        // The table of the condition contains the mark `#` in its name.
        let column = statement[..mark].chars().count() + 1;
        let message = format!("Unexpected word at line 1, column {column}");
        Answer::Json(
            400,
            json!({"__type": "a#ValidationException", "message": message}),
        )
    });
    let documents = host.store.documents().unwrap();
    let filter = "  \"注文\" @ 7 ";
    let sorted = DocumentQuery {
        sort: vec![("id".to_owned(), Direction::Ascending)],
        ..query(filter, 2)
    };
    let index = Place::new(PlaceKind::SecondaryIndex, ["orders", "by-status"]);
    for error in [
        page(&host, &orders(), &query(filter, 2), None).unwrap_err(),
        page(&host, &index, &sorted, None).unwrap_err(),
        // The statement of a count reads another attribute.
        documents
            .count(&orders(), filter, &Control::default())
            .unwrap_err(),
    ] {
        let Error::Syntax(problem) = error else {
            panic!("{error:?}");
        };
        assert_eq!(problem.message, "Unexpected word");
        assert_eq!(&filter[problem.range], "@");
    }

    // The mistake is not in the text of the user, so its position explains nothing.
    let other = Place::new(PlaceKind::Table, ["orders#"]);
    let error = page(&host, &other, &query("a = 1", 2), None).unwrap_err();
    assert!(matches!(error, Error::Server(_)), "{error:?}");
    assert_eq!(error.to_string(), "Unexpected word. (ValidationException)");
    let error = page(&host, &orders(), &query("a = 1", 2), None).unwrap_err();
    assert_eq!(error.to_string(), "The reason. (ValidationException)");
}

#[test]
fn a_busy_server_gets_pauses() {
    let count = AtomicUsize::new(0);
    let host = Host::start(move |_| match count.fetch_add(1, SeqCst) {
        0 => failed("ProvisionedThroughputExceededException"),
        1 => Answer::Json(500, json!({"__type": "a#InternalServerError"})),
        2 => Answer::Close,
        3 => ok(json!({"Items": items(&["1"])})),
        _ => failed("ThrottlingException"),
    });
    let result = page(&host, &orders(), &query("", 2), None).unwrap();
    assert_eq!(result.documents.len(), 1);
    assert_eq!(host.requests("Scan").len(), 4);
    let error = page(&host, &orders(), &query("", 2), None).unwrap_err();
    assert!(error.to_string().contains("ThrottlingException"), "{error}");
    assert_eq!(host.requests("Scan").len(), 4 + 6);
}

#[test]
fn a_cancellation_ends_a_read_at_once() {
    let host = Host::start(|_| {
        thread::sleep(SOON * 2);
        Answer::Close
    });
    let control = Control::default();
    let work = thread::spawn({
        let (store, control) = (host.store.clone(), control.clone());
        move || {
            let documents = store.documents().unwrap();
            documents.page(&orders(), &query("", 2), None, &control)
        }
    });
    host.wait_for("Scan");
    let start = Instant::now();
    control.cancel();
    assert_eq!(work.join().unwrap(), Err(Error::Canceled));
    assert!(start.elapsed() < SOON);
}

#[test]
fn a_list_has_tables_without_a_description() {
    let host = Host::start_with(Password::text("s3cret"), |request| {
        let name = request.body["TableName"].as_str().unwrap_or_default();
        match (request.operation.as_str(), name) {
            ("ListTables", _) if request.body["ExclusiveStartTableName"].is_null() => {
                let names: Vec<String> = (0..100).map(|index| format!("t{index:03}")).collect();
                ok(json!({"TableNames": names, "LastEvaluatedTableName": "t099"}))
            }
            ("ListTables", _) if request.body["ExclusiveStartTableName"] == "t099" => {
                let names: Vec<String> = (100..201).map(|index| format!("t{index:03}")).collect();
                ok(json!({ "TableNames": names }))
            }
            ("DescribeTable", "t001") => failed("AccessDeniedException"),
            ("DescribeTable", name) => ok(json!({"Table": table(name)})),
            _ => failed("ValidationException"),
        }
    })
    .unwrap();
    let places = host.store.places(None, &Control::default()).unwrap();
    // Each of the 199 described tables has two indexes.
    assert_eq!(places.len(), 201 + 199 * 2);
    let entry = |path: &[&str]| {
        let mut places = places.iter().enumerate();
        places.find(|(_, entry)| entry.place.path == path).unwrap()
    };
    assert_eq!(entry(&["t000"]).1.count, Some(3));
    let (position, index) = entry(&["t000", "by-status"]);
    assert_eq!((position, index.count), (1, Some(2)));
    assert_eq!(index.place.kind, PlaceKind::SecondaryIndex);
    assert_eq!(entry(&["t001"]).1.count, None);
    assert_eq!(entry(&["t200"]).1.count, None);
    assert_eq!(host.requests("DescribeTable").len(), 200);

    // The user can read the items of a table without its description.
    let error = host
        .store
        .structure(&Place::new(PlaceKind::Table, ["t001"]), &Control::default());
    assert!(error.is_err());
}

#[test]
fn a_user_without_the_description_can_read() {
    let host = Host::start_with(Password::text("s3cret"), |request| {
        match request.operation.as_str() {
            "Scan" => ok(json!({"Items": items(&["1"])})),
            _ => failed("AccessDeniedException"),
        }
    })
    .unwrap();
    let result = page(&host, &orders(), &query("", 2), None).unwrap();
    assert_eq!(result.documents[0].value, Data::parse("{id: '1'}").unwrap());
    let documents = host.store.documents().unwrap();
    let change = crate::DocumentChange::Delete(result.documents[0].clone());
    let error = documents.plan(&orders(), &[change]).unwrap_err();
    assert!(
        error.to_string().contains("key of the item is unknown"),
        "{error}"
    );
}
