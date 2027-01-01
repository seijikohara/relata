//! The rows of a table.

use std::{
    thread,
    time::{Duration, Instant},
};

use yorozu_core::{Control, Direction, DocumentQuery, Error, Place, PlaceKind};

use super::{TestServer, all, documents, matching, relay, table, texts, try_open, try_page};
use crate::servers::PASSWORD;

fn sorted(filter: &str, column: &str, direction: Direction) -> DocumentQuery {
    DocumentQuery {
        sort: vec![(column.to_owned(), direction)],
        ..matching(filter)
    }
}

#[test]
#[ignore = "needs a server, see docs/development.md"]
fn the_pages_contain_each_row_once() {
    let server = TestServer::shared();
    let cql = server.prepare("pages", "day int, n int, PRIMARY KEY (day, n)");
    for n in 0..250 {
        cql.run(&format!(
            "INSERT INTO pages.t (day, n) VALUES ({}, {n})",
            n % 3
        ));
    }
    let store = server.open();
    let place = table("pages");
    let content = store.documents().unwrap();
    let control = Control::default();
    for page_size in [7, 100, 250, 1_000] {
        let query = DocumentQuery { page_size, ..all() };
        let mut numbers = Vec::new();
        let mut mark = None;
        loop {
            let page = content.page(&place, &query, mark.as_ref(), &control);
            let page = page.unwrap();
            assert!(page.documents.len() <= page_size);
            if page.next.is_some() {
                assert_eq!(page.documents.len(), page_size);
            }
            let rows = page.documents.iter();
            numbers.extend(rows.map(|row| row.value.get("n").unwrap().as_integer().unwrap()));
            mark = page.next;
            if mark.is_none() {
                break;
            }
        }
        numbers.sort_unstable();
        assert!(numbers.into_iter().eq(0..250), "{page_size}");
    }
    assert_eq!(content.count(&place, "", &control), Ok(250));
    assert_eq!(content.count(&place, "day = 1", &control), Ok(83));
    let first = content.page(&place, &all(), None, &control).unwrap();
    let wrong = yorozu_core::Mark("zz".to_owned());
    let error = content.page(&place, &all(), Some(&wrong), &control);
    assert!(matches!(error, Err(Error::NotPossible(_))), "{error:?}");

    // Another user adds a column between two pages.
    cql.run("ALTER TABLE pages.t ADD note text");
    let second = content.page(&place, &all(), first.next.as_ref(), &control);
    let second = second.unwrap();
    assert_eq!(second.documents.len(), 100);
    assert!(
        second.documents[0].value.get("note").is_some(),
        "{second:?}"
    );
}

#[test]
#[ignore = "needs a server, see docs/development.md"]
fn a_large_page_arrives_in_parts() {
    let server = TestServer::shared();
    let cql = server.prepare("large", "id int PRIMARY KEY, a text");
    let text = "x".repeat(2 << 20);
    for id in 0..40 {
        cql.run(&format!(
            "INSERT INTO large.t (id, a) VALUES ({id}, '{text}')"
        ));
    }
    let store = server.open();
    let place = table("large");
    let content = store.documents().unwrap();
    let control = Control::default();
    let first = content.page(&place, &all(), None, &control).unwrap();
    // The size of a page has a limit.
    assert!(
        (32..40).contains(&first.documents.len()),
        "{}",
        first.documents.len()
    );
    let second = content.page(&place, &all(), first.next.as_ref(), &control);
    let second = second.unwrap();
    assert_eq!(first.documents.len() + second.documents.len(), 40);
    assert_eq!(second.next, None);
}

#[test]
#[ignore = "needs a server, see docs/development.md"]
fn a_condition_selects_rows() {
    let server = TestServer::shared();
    let cql = server.prepare("filters", "id text, n int, a text, PRIMARY KEY (id, n)");
    for n in 1..=3 {
        cql.run(&format!(
            "INSERT INTO filters.t (id, n, a) VALUES ('it''s;', {n}, 'x{n}')"
        ));
    }
    let store = server.open();
    let place = table("filters");
    let content = store.documents().unwrap();
    let control = Control::default();
    let row = |n: i32| format!(r#"{{"id": "it's;", "n": {n}, "a": "x{n}"}}"#);
    assert_eq!(
        texts(&store, &place, "id = 'it''s;' AND n > 1"),
        [row(2), row(3)]
    );
    assert_eq!(texts(&store, &place, "a = 'x2' ALLOW FILTERING"), [row(2)]);
    assert_eq!(
        content.count(&place, "a = 'x2' allow filtering", &control),
        Ok(1)
    );
    let example = content.example(&place);
    assert_eq!(example, "id = 'a-42'");
    assert_eq!(documents(&store, &place, &example), []);

    // The server needs the permission to read all rows.
    let error = try_page(&store, &place, &matching("a = 'x2'")).unwrap_err();
    assert!(
        error.to_string().contains("end of the condition"),
        "{error}"
    );
    let filter = "  id = 'a' ANDD n = 1";
    match try_page(&store, &place, &matching(filter)).unwrap_err() {
        Error::Syntax(problem) => {
            assert!(
                filter[problem.range.start..].starts_with("ANDD"),
                "{problem:?}"
            );
        }
        other => panic!("{other:?} is no syntax error"),
    }
    for filter in [
        "id = 'a'; DROP TABLE filters.t",
        "id = 'a' -- x",
        "n = 1) OR (n = 2",
    ] {
        let error = try_page(&store, &place, &matching(filter)).unwrap_err();
        assert!(matches!(error, Error::Syntax(_)), "{error:?}");
        assert!(content.check(filter).is_err());
    }
    match try_page(&store, &place, &matching("missing = 1")).unwrap_err() {
        Error::Server(error) => assert_eq!(error.code, "2200"),
        other => panic!("{other:?} is no rejection"),
    }
    let missing = Place::new(PlaceKind::Table, ["filters", "missing"]);
    let error = try_page(&store, &missing, &all()).unwrap_err();
    assert!(error.to_string().contains("missing"), "{error}");
}

#[test]
#[ignore = "needs a server, see docs/development.md"]
fn a_partition_has_two_orders() {
    let server = TestServer::shared();
    let cql = server.prepare("orders", "id int, n int, a int, PRIMARY KEY (id, n)");
    for n in 1..=3 {
        cql.run(&format!(
            "INSERT INTO orders.t (id, n, a) VALUES (1, {n}, {n})"
        ));
    }
    let store = server.open();
    let place = table("orders");
    let numbers = |query: &DocumentQuery| {
        let page = try_page(&store, &place, query)?;
        let rows = page.documents.iter();
        let rows = rows.map(|row| row.value.get("n").unwrap().as_integer().unwrap());
        Ok::<Vec<i64>, Error>(rows.collect())
    };
    let descending = sorted("id = 1", "n", Direction::Descending);
    assert_eq!(numbers(&descending), Ok(vec![3, 2, 1]));
    let filtered = sorted(
        "id = 1 AND a > 1 ALLOW FILTERING",
        "n",
        Direction::Descending,
    );
    assert_eq!(numbers(&filtered), Ok(vec![3, 2]));
    for query in [
        sorted("", "n", Direction::Descending),
        sorted("id = 1", "a", Direction::Ascending),
    ] {
        match numbers(&query) {
            Err(Error::Server(error)) => {
                let message = error.message.to_lowercase();
                assert!(message.contains("order"), "{error:?}");
            }
            other => panic!("{other:?} is no rejection"),
        }
    }
}

#[test]
#[ignore = "needs a server, see docs/development.md"]
fn a_canceled_read_ends_at_once() {
    let server = TestServer::shared();
    server.prepare("slow", "id int PRIMARY KEY, a int");
    let port = relay(server.port, |request| {
        let is_slow = request.contains("id = 2");
        Some(Duration::from_secs(if is_slow { 5 } else { 0 }))
    });
    let profile = server.profile(|settings| settings.port = port);
    let store = try_open(profile, PASSWORD).unwrap();
    let place = table("slow");
    let control = Control::default();
    thread::scope(|scope| {
        scope.spawn(|| {
            thread::sleep(Duration::from_secs(1));
            control.cancel();
        });
        let start = Instant::now();
        let content = store.documents().unwrap();
        let page = content.page(&place, &matching("id = 2"), None, &control);
        assert_eq!(page.unwrap_err(), Error::Canceled);
        assert!(start.elapsed() < Duration::from_secs(3));
    });
    assert_eq!(documents(&store, &place, "id = 1"), []);
}
