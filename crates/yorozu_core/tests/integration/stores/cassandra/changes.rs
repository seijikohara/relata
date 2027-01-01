//! The changes of rows, and their reversal.

use std::{thread, time::Duration};

use yorozu_core::{Control, DocumentChange, Error, Place, PlaceKind, Tls};

use super::{
    TestServer, apply, data, documents, relay, replace, table, texts, try_apply, try_open,
};
use crate::servers::PASSWORD;

const ORDERS: &str = "shop text, id int, city text static, \"Note\" text, tags set<text>, \
                      total int, PRIMARY KEY (shop, id)";

fn insertion(text: &str) -> DocumentChange {
    DocumentChange::Insert(data(text))
}

#[test]
#[ignore = "needs a server, see docs/development.md"]
fn each_change_has_a_reversal() {
    let server = TestServer::shared();
    let cql = server.prepare("reversal", ORDERS);
    cql.run("INSERT INTO reversal.t (shop, id, city) VALUES ('a', 1, 'Chiba')");
    cql.run("INSERT INTO reversal.t (shop, id, \"Note\", tags) VALUES ('a', 2, 'x', {'t'})");
    let store = server.open();
    let place = table("reversal");
    let before = documents(&store, &place, "");
    let changes = [
        insertion(r#"{"shop": "it's; --", "id": 3, "total": 7, "tags": Set([])}"#),
        replace(
            &before[0],
            r#"{"shop": "a", "id": 1, "city": "Tokyo", "total": 5}"#,
        ),
        DocumentChange::Delete(before[1].clone()),
    ];
    // The third change expects the old value of the static column, which has no effect.
    let plan = store.documents().unwrap().plan(&place, &changes).unwrap();
    assert_eq!(plan.commands.len(), 4);
    assert!(!plan.is_atomic);
    let report = apply(&store, &place, &changes);
    assert_eq!((report.applied, report.failure), (3, None));
    assert_eq!(
        texts(&store, &place, "shop IN ('a', 'it''s; --')"),
        [
            r#"{"shop": "a", "id": 1, "city": "Tokyo", "Note": null, "tags": null, "total": 5}"#,
            r#"{"shop": "it's; --", "id": 3, "city": null, "Note": null, "tags": null, "total": 7}"#,
        ]
    );
    let report = apply(&store, &place, &report.undo);
    assert_eq!((report.applied, report.failure), (3, None));
    assert_eq!(documents(&store, &place, ""), before);
    // The reversal of the reversal performs the changes again.
    let report = apply(&store, &place, &report.undo);
    assert_eq!((report.applied, report.failure), (3, None));
    assert_eq!(documents(&store, &place, "shop = 'a'").len(), 1);
}

#[test]
#[ignore = "needs a server, see docs/development.md"]
fn a_change_of_another_user_stays() {
    let server = TestServer::shared();
    let cql = server.prepare("conflict", ORDERS);
    for id in 1..=3 {
        cql.run(&format!(
            "INSERT INTO conflict.t (shop, id, \"Note\", tags, total) VALUES ('a', {id}, 'x', \
             {{'t'}}, 5)"
        ));
    }
    let store = server.open();
    let place = table("conflict");
    let rows = documents(&store, &place, "");
    cql.run("UPDATE conflict.t SET total = 6 WHERE shop = 'a' AND id IN (1, 2)");
    let expected = texts(&store, &place, "");
    let after = r#"{"shop": "a", "id": 1, "Note": "x", "tags": Set(["t"]), "total": 9}"#;
    for change in [
        replace(&rows[0], after),
        DocumentChange::Delete(rows[0].clone()),
    ] {
        let error = try_apply(&store, &place, &[change]).unwrap_err();
        assert_eq!(
            error,
            Error::Conflict("the row shop = 'a', id = 1".to_owned())
        );
        assert_eq!(texts(&store, &place, ""), expected);
    }
    let insertion = insertion(r#"{"shop": "a", "id": 1, "total": 1}"#);
    let error = try_apply(&store, &place, &[insertion]).unwrap_err();
    assert!(error.to_string().contains("already contains"), "{error}");
    assert_eq!(texts(&store, &place, ""), expected);

    // Another column of the same row has no effect on a replacement.
    let note = r#"{"shop": "a", "id": 1, "Note": "y", "tags": Set(["t"]), "total": 5}"#;
    let report = apply(
        &store,
        &place,
        &[
            replace(&rows[0], note),
            DocumentChange::Delete(rows[1].clone()),
            DocumentChange::Delete(rows[2].clone()),
        ],
    );
    assert_eq!(report.applied, 1);
    assert!(
        matches!(report.failure, Some(Error::Conflict(_))),
        "{report:?}"
    );
    assert_eq!(documents(&store, &place, "").len(), 3);
    assert_eq!(report.undo.len(), 1);
    apply(&store, &place, &report.undo);
    assert_eq!(texts(&store, &place, ""), expected);
}

#[test]
#[ignore = "needs a server, see docs/development.md"]
fn a_replacement_does_not_create_a_deleted_row() {
    let server = TestServer::shared();
    let cql = server.prepare("deleted", ORDERS);
    cql.run("INSERT INTO deleted.t (shop, id, city, tags) VALUES ('a', 1, 'b', {'t'})");
    cql.run("INSERT INTO deleted.t (shop, id, \"Note\") VALUES ('a', 2, 'x')");
    let store = server.open();
    let place = table("deleted");
    let rows = documents(&store, &place, "");
    cql.run("DELETE FROM deleted.t WHERE shop = 'a' AND id = 1");
    cql.run("DELETE FROM deleted.t WHERE shop = 'a' AND id = 2");
    for (row, after) in [
        (
            &rows[0],
            r#"{"shop": "a", "id": 1, "city": "b", "tags": Set(["t"]), "total": 5}"#,
        ),
        (
            &rows[1],
            r#"{"shop": "a", "id": 2, "city": "b", "Note": "y"}"#,
        ),
        (&rows[1], r#"{"shop": "a", "id": 2, "city": "b"}"#),
    ] {
        let error = try_apply(&store, &place, &[replace(row, after)]).unwrap_err();
        assert!(matches!(error, Error::Conflict(_)), "{error:?}");
    }
    // The partition shows only its static value.
    let rest = documents(&store, &place, "");
    let text =
        r#"{"shop": "a", "id": null, "city": "b", "Note": null, "tags": null, "total": null}"#;
    assert_eq!(rest.len(), 1);
    assert_eq!(rest[0].value.to_text(), text);
    let error = try_apply(&store, &place, &[DocumentChange::Delete(rest[0].clone())]);
    assert!(error.unwrap_err().to_string().contains("no rows"));
}

#[test]
#[ignore = "needs a server, see docs/development.md"]
fn a_static_value_belongs_to_the_partition() {
    let server = TestServer::shared();
    let cql = server.prepare("shared", ORDERS);
    for id in 1..=2 {
        cql.run(&format!(
            "INSERT INTO shared.t (shop, id, city, total) VALUES ('a', {id}, 'b', 5)"
        ));
    }
    let store = server.open();
    let place = table("shared");
    let rows = documents(&store, &place, "");
    let after = r#"{"shop": "a", "id": 1, "city": "c", "total": 6}"#;
    let change = [replace(&rows[0], after)];
    let plan = store.documents().unwrap().plan(&place, &change).unwrap();
    assert!(plan.notes[0].contains("static"), "{plan:?}");
    let report = apply(&store, &place, &change);
    let city = |position: usize| {
        let rows = documents(&store, &place, "");
        rows[position].value.get("city").unwrap().to_text()
    };
    assert_eq!((city(0), city(1)), ("\"c\"".to_owned(), "\"c\"".to_owned()));
    apply(&store, &place, &report.undo);
    assert_eq!(documents(&store, &place, ""), rows);

    // Another user changes only the static value, so the second statement fails.
    cql.run("UPDATE shared.t SET city = 'z' WHERE shop = 'a'");
    let report = apply(&store, &place, &change);
    assert_eq!(report.applied, 0);
    let Some(Error::Incomplete(reason)) = &report.failure else {
        panic!("{report:?} is not incomplete");
    };
    assert!(reason.contains("static columns"), "{reason}");
    let found = documents(&store, &place, "");
    assert_eq!(found[0].value.get("total"), Some(&data("6")));
    apply(&store, &place, &report.undo);
    let found = documents(&store, &place, "");
    assert_eq!(found[0].value.get("total"), Some(&data("5")));
    assert_eq!(city(0), "\"z\"");

    // An insertion would replace the value without a comparison.
    for shop in ["a", "new"] {
        let value = insertion(&format!(r#"{{"shop": "{shop}", "id": 3, "city": "y"}}"#));
        let error = try_apply(&store, &place, &[value]).unwrap_err();
        assert!(error.to_string().contains("city is static"), "{error}");
    }
    assert_eq!(city(0), "\"z\"");
    assert_eq!(documents(&store, &place, "").len(), 2);
}

#[test]
#[ignore = "needs a server, see docs/development.md"]
fn a_static_value_does_not_create_a_deleted_partition() {
    let server = TestServer::shared();
    let cql = server.prepare(
        "gone",
        "shop text, id int, city text static, area text static, total int, \
         PRIMARY KEY (shop, id)",
    );
    cql.run("INSERT INTO gone.t (shop, id, area, total) VALUES ('a', 1, 'north', 5)");
    let store = server.open();
    let place = table("gone");
    let rows = documents(&store, &place, "");
    let after = r#"{"shop": "a", "id": 1, "city": "c", "area": "north", "total": 5}"#;
    let change = [replace(&rows[0], after)];
    let report = apply(&store, &place, &change);
    assert_eq!(texts(&store, &place, "").len(), 1);
    apply(&store, &place, &report.undo);
    assert_eq!(documents(&store, &place, ""), rows);

    cql.run("DELETE FROM gone.t WHERE shop = 'a'");
    let error = try_apply(&store, &place, &change).unwrap_err();
    assert!(matches!(error, Error::Conflict(_)), "{error:?}");
    assert_eq!(documents(&store, &place, ""), []);
}

#[test]
#[ignore = "needs a server, see docs/development.md"]
fn a_row_without_values_can_change() {
    let server = TestServer::shared();
    let cql = server.prepare("bare", "a int, b text, c int, PRIMARY KEY (a, b)");
    cql.run("INSERT INTO bare.t (a, b) VALUES (1, '')");
    cql.run("CREATE TABLE bare.keys (a int, b int, PRIMARY KEY (a, b))");
    let store = server.open();
    let place = table("bare");
    let before = documents(&store, &place, "");
    let change = [replace(&before[0], r#"{"a": 1, "b": "", "c": 2}"#)];
    let plan = store.documents().unwrap().plan(&place, &change).unwrap();
    assert!(plan.is_atomic);
    assert!(plan.notes[0].contains("creates it again"), "{plan:?}");
    let report = apply(&store, &place, &change);
    assert_eq!(texts(&store, &place, ""), [r#"{"a": 1, "b": "", "c": 2}"#]);
    apply(&store, &place, &report.undo);
    assert_eq!(documents(&store, &place, ""), before);

    let keys = Place::new(PlaceKind::Table, ["bare", "keys"]);
    assert_eq!(documents(&store, &keys, ""), []);
    apply(&store, &keys, &[insertion(r#"{"a": 1, "b": 2}"#)]);
    let rows = documents(&store, &keys, "");
    let report = apply(&store, &keys, &[DocumentChange::Delete(rows[0].clone())]);
    assert_eq!(documents(&store, &keys, ""), []);
    let error = try_apply(&store, &keys, &[DocumentChange::Delete(rows[0].clone())]);
    assert!(matches!(error, Err(Error::Conflict(_))), "{error:?}");
    apply(&store, &keys, &report.undo);
    assert_eq!(documents(&store, &keys, ""), rows);
}

#[test]
#[ignore = "needs a server, see docs/development.md"]
fn unusual_names_work() {
    let server = TestServer::shared();
    let cql = server.connect(crate::servers::USER, PASSWORD);
    cql.run(
        "CREATE KEYSPACE \"Shop\" WITH replication = {'class': 'SimpleStrategy', \
         'replication_factor': 1}",
    );
    // Only a column accepts all characters.
    cql.run("CREATE TABLE \"Shop\".\"Order\" (\"受注 \"\"番号\"\"; --\" int PRIMARY KEY, \"select\" text)");
    let store = server.open();
    let place = Place::new(PlaceKind::Table, ["Shop", "Order"]);
    assert_eq!(documents(&store, &place, ""), []);
    let row = r#"{"受注 \"番号\"; --": 1, "select": "a"}"#;
    apply(&store, &place, &[insertion(row)]);
    let filter = "\"受注 \"\"番号\"\"; --\" = 1";
    let rows = documents(&store, &place, filter);
    assert_eq!(rows[0].value, data(row));
    let after = r#"{"受注 \"番号\"; --": 1, "select": "b'"}"#;
    let report = apply(&store, &place, &[replace(&rows[0], after)]);
    assert_eq!(texts(&store, &place, filter), [after]);
    apply(&store, &place, &report.undo);
    assert_eq!(documents(&store, &place, filter), rows);
}

#[test]
#[ignore = "needs a server, see docs/development.md"]
fn a_protected_connection_accepts_no_change() {
    let server = TestServer::shared();
    server.prepare("protected", "id int PRIMARY KEY, a int");
    let mut profile = server.profile(|_| {});
    profile.is_protected = true;
    let store = try_open(profile, PASSWORD).unwrap();
    let place = table("protected");
    assert_eq!(documents(&store, &place, ""), []);
    let change = [insertion(r#"{"id": 1}"#)];
    assert_eq!(
        try_apply(&store, &place, &change).unwrap_err(),
        Error::Protected
    );
    assert_eq!(documents(&store, &place, ""), []);
    store.set_allows_changes(true);
    apply(&store, &place, &change);
    assert_eq!(documents(&store, &place, "").len(), 1);
}

#[test]
#[ignore = "needs a server, see docs/development.md"]
fn some_tables_accept_no_change() {
    let server = TestServer::shared();
    let cql = server.prepare("refused", "id int PRIMARY KEY, a int");
    cql.run("CREATE TABLE refused.counts (id int PRIMARY KEY, n counter)");
    cql.run("UPDATE refused.counts SET n = n + 5 WHERE id = 1");
    cql.run(
        "CREATE MATERIALIZED VIEW refused.by_a AS SELECT * FROM refused.t WHERE a IS NOT NULL \
         AND id IS NOT NULL PRIMARY KEY (a, id)",
    );
    cql.run(
        "CREATE TABLE refused.brief (id int PRIMARY KEY, a int) WITH default_time_to_live = 60",
    );
    let store = server.open();
    let table = |keyspace: &str, name: &str| Place::new(PlaceKind::Table, [keyspace, name]);
    let content = store.documents().unwrap();
    let unknown = table("refused", "t");
    let change = [insertion(r#"{"id": 1}"#)];
    let error = content.plan(&unknown, &change).unwrap_err();
    assert!(error.to_string().contains("first"), "{error}");
    for (place, part) in [
        (table("refused", "counts"), "SET n = n + 1"),
        (
            Place::new(PlaceKind::View, ["refused", "by_a"]),
            "materialized view",
        ),
        (table("system_auth", "roles"), "belongs to the server"),
        (table("system_views", "settings"), "virtual table"),
    ] {
        documents(&store, &place, "");
        let error = content.plan(&place, &change).unwrap_err();
        assert!(error.to_string().contains(part), "{error}");
        let error = try_apply(&store, &place, &change).unwrap_err();
        assert!(error.to_string().contains(part), "{error}");
    }
    let brief = table("refused", "brief");
    // The structure is also sufficient for a plan.
    store.structure(&brief, &Control::default()).unwrap();
    let plan = content.plan(&brief, &change).unwrap();
    assert!(plan.notes[0].contains("60 seconds"), "{plan:?}");
    apply(&store, &brief, &change);
}

#[test]
#[ignore = "needs a server, see docs/development.md"]
fn a_canceled_change_has_an_unknown_result() {
    let server = TestServer::shared();
    server.prepare("canceled", "id int PRIMARY KEY, a int");
    let port = relay(server.port, |request| {
        let is_slow = request.contains("VALUES (2, 7)");
        Some(Duration::from_secs(if is_slow { 5 } else { 0 }))
    });
    let profile = server.profile(|settings| {
        settings.port = port;
        settings.tls = Tls::Off;
    });
    let store = try_open(profile, PASSWORD).unwrap();
    let place = table("canceled");
    assert_eq!(documents(&store, &place, ""), []);
    let change = |id: i32| insertion(&format!(r#"{{"id": {id}, "a": 7}}"#));
    let control = Control::default();
    thread::scope(|scope| {
        scope.spawn(|| {
            thread::sleep(Duration::from_secs(1));
            control.cancel();
        });
        let content = store.documents().unwrap();
        let changes = [change(1), change(2), change(3)];
        let report = content.apply(&place, &changes, store.permit().unwrap(), &control);
        let report = report.unwrap();
        assert_eq!(report.applied, 1);
        assert!(
            matches!(report.failure, Some(Error::Unclear(_))),
            "{report:?}"
        );
        assert_eq!(report.refused, Some(1));
        assert_eq!(report.undo.len(), 1);
    });
    // The third change did not start.
    thread::sleep(Duration::from_secs(5));
    assert_eq!(documents(&store, &place, "").len(), 2);
}
