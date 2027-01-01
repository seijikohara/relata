//! The tables of DynamoDB in the sidebar and in a console, and the sample server itself.

use yorozu_core::{Data, DocumentChange, DocumentQuery};

use super::*;

/// The position of the connection in the sidebar.
const CONNECTION: usize = FIRST_STORE + 4;

fn orders() -> Place {
    Place::new(PlaceKind::Table, ["orders"])
}

fn query(filter: &str) -> DocumentQuery {
    DocumentQuery {
        filter: filter.to_owned(),
        sort: Vec::new(),
        page_size: 1_000,
    }
}

#[gpui_kit::test]
fn the_tables_contain_their_indexes(cx: &mut TestAppContext) {
    let mut desk = Desk::new(cx);
    desk.open_archive();
    assert_eq!(
        desk.rows_below(CONNECTION),
        ["Table customers", "Table orders", "Index by-status"]
    );
    desk.click_row(CONNECTION + 3);
    let index = Place::new(PlaceKind::SecondaryIndex, ["orders", "by-status"]);
    assert_eq!(desk.opened_place(), Some(index));
}

#[gpui_kit::test]
fn the_filter_finds_a_table(cx: &mut TestAppContext) {
    let mut desk = Desk::new(cx);
    desk.open_archive();
    desk.press("alt-cmd-f");
    desk.write("CUSTOM");
    assert_eq!(
        desk.sidebar_rows(),
        ["Order archive, connected", "Table customers"]
    );
}

#[gpui_kit::test]
fn an_account_without_a_table_has_an_instruction(cx: &mut TestAppContext) {
    let mut desk = Desk::new(cx);
    desk.show_store(ARCHIVE, &ArchiveServer::empty());
    assert_eq!(
        desk.rows_below(CONNECTION),
        ["No tables yet. Create one in a console."]
    );
}

#[gpui_kit::test]
fn the_list_of_all_names_opens_an_index(cx: &mut TestAppContext) {
    let mut desk = Desk::new(cx);
    desk.open_archive();
    let names = [("customers", 320), ("orders", 2_400), ("by-status", 2_400)];
    let names = names.map(|(name, count)| (name.to_owned(), Some(count)));
    assert_eq!(desk.places(ARCHIVE), names);
    desk.press("cmd-k");
    desk.write("by-status");
    desk.press("enter");
    let index = Place::new(PlaceKind::SecondaryIndex, ["orders", "by-status"]);
    assert_eq!(desk.opened_place(), Some(index));
}

#[gpui_kit::test]
fn the_examples_of_dynamodb_run(cx: &mut TestAppContext) {
    let mut desk = Desk::new(cx);
    let server = desk.open_archive();
    for (example, text) in [
        "SELECT * FROM \"customers\"",
        "DescribeTable {\"TableName\": \"customers\"}",
        "ListTables",
    ]
    .into_iter()
    .enumerate()
    {
        assert_eq!(desk.run_example(ARCHIVE, example), (text.to_owned(), 1));
    }
    assert!(server.changes().is_empty());
}

#[gpui_kit::test]
fn a_protected_account_accepts_only_reading(cx: &mut TestAppContext) {
    let mut desk = Desk::new(cx);
    desk.protect(ARCHIVE);
    let server = desk.open_archive();
    let console = desk.open_console(ARCHIVE, "DELETE FROM \"customers\" WHERE \"id\" = 42");
    desk.press("cmd-enter");
    assert!(desk.console_results(&console).is_empty());
    assert!(server.changes().is_empty());
    let rest = server.execute("SELECT * FROM \"customers\" WHERE \"id\" = 42");
    assert_eq!(rest.len(), 1);
}

/// The sample answers as the real server, so the connection reads each answer.
#[test]
fn the_sample_server_answers_the_connection() {
    let store = connect(ARCHIVE, &ArchiveServer::new());
    let control = Control::default();
    let index = Place::new(PlaceKind::SecondaryIndex, ["orders", "by-status"]);
    for place in [&orders(), &index] {
        let structure = store.structure(place, &control).unwrap();
        assert!(!structure.listings[0].rows.is_empty(), "{place:?}");
        let documents = store.documents().unwrap();
        assert_eq!(documents.count(place, "", &control), Ok(2_400));
        // The example for the user finds items.
        let example = documents.example(place);
        assert!(documents.check(&example).is_ok());
        documents
            .page(place, &query(&example), None, &control)
            .unwrap();
    }
    let documents = store.documents().unwrap();
    let count = |filter: &str| documents.count(&orders(), filter, &control).unwrap();
    assert!(count(&documents.example(&orders())) > 0);
    assert_eq!(count("\"status\" = 'open' AND \"paid\" = false"), 600);
    assert_eq!(count("\"note\" IS MISSING") + count("\"note\" > ''"), 2_400);
    assert!(count("\"address\".\"city\" IS NULL") > 0);

    let replies = run(&store, "SELECT * FROM \"orders\"", 100).unwrap();
    assert!(replies.contains(&Reply::Truncated), "{}", replies.len());
    let error = run(&store, "SELECT * FORM \"orders\"", 100).unwrap_err();
    let Error::Server(error) = error else {
        panic!("{error:?}");
    };
    assert_eq!((error.position, error.line), (Some(9), Some(0)));
    let error = run(&store, "SELECT * FROM \"carts\"", 100).unwrap_err();
    assert!(error.to_string().contains("carts not found"), "{error}");
}

#[test]
fn the_pages_contain_all_items_once() {
    let store = connect(ARCHIVE, &ArchiveServer::new());
    let (documents, control) = (store.documents().unwrap(), Control::default());
    for (filter, expected) in [("", 2_400), ("\"status\" = 'shipped'", 1_200)] {
        let (mut after, mut ids) = (None, Vec::new());
        loop {
            let page = documents.page(&orders(), &query(filter), after.as_ref(), &control);
            let page = page.unwrap();
            ids.extend(page.documents.iter().map(|item| item.id.to_text()));
            after = page.next;
            if after.is_none() {
                break;
            }
        }
        ids.sort();
        ids.dedup();
        assert_eq!(ids.len(), expected, "{filter}");
    }
}

#[test]
fn the_changes_have_a_way_back_and_find_a_conflict() {
    let server = ArchiveServer::new();
    let store = connect(ARCHIVE, &server);
    let (documents, control) = (store.documents().unwrap(), Control::default());
    let permit = store.permit().unwrap();
    let place = Place::new(PlaceKind::Table, ["customers"]);
    let select = "SELECT * FROM \"customers\" WHERE \"id\" IN [1, 2, 900]";
    let read = |id: usize| {
        let page = documents.page(&place, &query(&format!("\"id\" = {id}")), None, &control);
        page.unwrap().documents.remove(0)
    };
    let (first, second) = (read(1), read(2));
    let after = Data::parse(r#"{"id": 1, "name": "Kai Lund", "tags": [1, {"a": null}]}"#).unwrap();
    let changes = [
        DocumentChange::Replace {
            before: first,
            after,
        },
        DocumentChange::Delete(second),
        DocumentChange::Insert(Data::parse(r#"{"id": 900, "name": "Noor"}"#).unwrap()),
    ];
    let before = server.execute(select);
    assert!(documents.plan(&place, &changes).unwrap().is_atomic);
    let report = documents.apply(&place, &changes, permit, &control).unwrap();
    assert_eq!((report.applied, report.failure), (3, None));
    assert_eq!(server.execute(select).len(), 2);
    // The same changes do not fit any more, and the server performs none of them.
    let refusal = documents.apply(&place, &changes, permit, &control).unwrap();
    assert_eq!((refusal.applied, refusal.refused), (0, Some(0)));
    let error = refusal.failure;
    assert!(matches!(error, Some(Error::Conflict(_))), "{error:?}");
    let undo = documents.apply(&place, &report.undo, permit, &control);
    assert_eq!(undo.unwrap().failure, None);
    assert_eq!(server.execute(select), before);
}
