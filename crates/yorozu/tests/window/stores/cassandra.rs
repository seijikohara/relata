//! The tables of Cassandra in the sidebar and in a console, and the sample server itself.

use yorozu_core::{Data, Direction, Document, DocumentChange, DocumentQuery, Documents};

use super::*;

/// The position of the connection in the sidebar.
const CONNECTION: usize = FIRST_STORE + 5;
const CUSTOMERS: &str = "customers";
const ORDERS: &str = "orders_by_customer";

fn table(name: &str) -> Place {
    Place::new(PlaceKind::Table, ["shop", name])
}

fn view() -> Place {
    Place::new(PlaceKind::View, ["shop", "orders_by_status"])
}

fn query(filter: &str) -> DocumentQuery {
    DocumentQuery {
        filter: filter.to_owned(),
        sort: Vec::new(),
        page_size: 1_000,
    }
}

fn read(server: &TimelineServer, place: &Place, filter: &str) -> Vec<Document> {
    let page = server.page(place, &query(filter), None, &Control::default());
    page.unwrap_or_else(|error| panic!("{filter}: {error}"))
        .documents
}

/// Returns the row with another value of a column.
fn with(document: &Document, name: &str, value: &str) -> DocumentChange {
    let mut fields = document.fields().to_vec();
    let field = fields.iter_mut().find(|(field, _)| field == name);
    field.unwrap().1 = Data::parse(value).unwrap();
    DocumentChange::Replace {
        before: document.clone(),
        after: Data::Object(fields),
    }
}

#[gpui_kit::test]
fn the_keyspace_contains_its_tables_and_views(cx: &mut TestAppContext) {
    let mut desk = Desk::new(cx);
    desk.open_timeline();
    assert_eq!(
        desk.rows_below(CONNECTION),
        [
            "Table customers",
            "Table orders_by_customer",
            "View orders_by_status",
            "Keyspace system",
            "Keyspace system_schema",
        ]
    );
    desk.click_row(CONNECTION + 3);
    assert_eq!(desk.opened_place(), Some(view()));
}

#[gpui_kit::test]
fn the_filter_finds_a_view(cx: &mut TestAppContext) {
    let mut desk = Desk::new(cx);
    desk.open_timeline();
    desk.press("alt-cmd-f");
    desk.write("BY_STATUS");
    assert_eq!(
        desk.sidebar_rows(),
        ["Order timeline, connected", "View orders_by_status"]
    );
}

#[gpui_kit::test]
fn a_server_without_a_keyspace_shows_its_own_ones(cx: &mut TestAppContext) {
    let mut desk = Desk::new(cx);
    desk.show_store(TIMELINE, &TimelineServer::empty());
    let rows = desk.rows_below(CONNECTION);
    let own = ["Keyspace system", "Keyspace system_schema"];
    assert!(rows.ends_with(&own.map(str::to_owned)), "{rows:?}");
    assert!(desk.places(TIMELINE).is_empty());
}

#[gpui_kit::test]
fn the_list_of_all_names_has_no_names_of_the_server(cx: &mut TestAppContext) {
    let mut desk = Desk::new(cx);
    desk.open_timeline();
    let names = [CUSTOMERS, ORDERS, "orders_by_status"];
    let names = names.map(|name| (name.to_owned(), None));
    assert_eq!(desk.places(TIMELINE), names);
    desk.press("cmd-k");
    desk.write(ORDERS);
    desk.press("enter");
    assert_eq!(desk.opened_place(), Some(table(ORDERS)));
}

#[gpui_kit::test]
fn the_examples_of_cassandra_run(cx: &mut TestAppContext) {
    let mut desk = Desk::new(cx);
    desk.open_timeline();
    for (example, text) in [
        "SELECT * FROM \"customers\" LIMIT 25;",
        "DESCRIBE TABLE \"customers\";",
        "DESCRIBE KEYSPACES;",
    ]
    .into_iter()
    .enumerate()
    {
        assert_eq!(desk.run_example(TIMELINE, example), (text.to_owned(), 1));
    }
}

#[gpui_kit::test]
fn a_protected_server_accepts_only_reading(cx: &mut TestAppContext) {
    let mut desk = Desk::new(cx);
    desk.protect(TIMELINE);
    let server = desk.open_timeline();
    let console = desk.open_console(TIMELINE, "TRUNCATE shop.customers;");
    desk.press("cmd-enter");
    assert!(desk.console_results(&console).is_empty());
    let count = server.execute("SELECT COUNT(*) FROM shop.customers");
    assert_eq!(count, [[Data::integer(320)]]);
}

#[test]
fn a_condition_selects_rows() {
    let server = TimelineServer::new();
    let orders = table(ORDERS);
    assert_eq!(server.example(&orders), "id = 42");
    let all = read(&server, &orders, "");
    assert_eq!(all.len(), 1_000);
    // The example for the user finds rows, and the newest one is the first.
    let example = server.example(&orders);
    assert_eq!(example, "customer = 'a-42'");
    let rows = read(&server, &orders, &example);
    let times = rows
        .iter()
        .map(|row| row.value.get("placed_at").unwrap().to_text());
    assert!(rows.len() > 1 && times.is_sorted_by(|left, right| left > right));
    let sorted = DocumentQuery {
        sort: vec![("placed_at".to_owned(), Direction::Ascending)],
        ..query(&example)
    };
    let page = server.page(&orders, &sorted, None, &Control::default());
    assert!(page.unwrap().documents.iter().eq(rows.iter().rev()));

    let count = |place: &Place, filter: &str| server.count(place, filter, &Control::default());
    assert_eq!(count(&view(), "status = 'open'"), Ok(600));
    let range = "customer = 'a-42' AND placed_at < '2026-12-31'";
    assert_eq!(count(&orders, range), Ok(rows.len() as u64));
    let set = "categories CONTAINS 'Bath' ALLOW FILTERING";
    assert!(count(&orders, set).unwrap() > 0);
    let error = count(&orders, "status = 'open'").unwrap_err();
    assert!(
        error.to_string().contains("end of the condition"),
        "{error}"
    );
    for (filter, range) in [
        ("customer = 'a", 11..12),
        ("customer = 'a'; x", 14..15),
        ("customer == 'a'", 10..11),
    ] {
        let Err(Error::Syntax(problem)) = count(&orders, filter) else {
            panic!("{filter}: the condition has no problem");
        };
        assert_eq!(problem.range, range, "{}", problem.message);
    }
}

#[test]
fn the_pages_contain_all_rows_once() {
    let server = TimelineServer::new();
    for place in [table(ORDERS), view()] {
        let (mut after, mut ids) = (None, Vec::new());
        loop {
            let page = server.page(&place, &query(""), after.as_ref(), &Control::default());
            let page = page.unwrap();
            ids.extend(page.documents.iter().map(|row| row.id.to_text()));
            after = page.next;
            if after.is_none() {
                break;
            }
        }
        ids.sort();
        ids.dedup();
        assert_eq!(ids.len(), 2_400);
    }
}

#[test]
fn the_changes_have_the_statements_of_the_connection() {
    let server = TimelineServer::new();
    let store = connect(TIMELINE, &server);
    let (control, permit) = (Control::default(), store.permit().unwrap());
    let orders = table(ORDERS);
    let rows = read(&server, &orders, "customer = 'a-42'");
    let time = |row: &Document| {
        let text = row.value.get("placed_at").unwrap().to_text();
        text.replace("Timestamp(\"", "'").replace("\")", "'")
    };
    let row = rows
        .iter()
        .find(|row| row.value.get("note") == Some(&Data::Null));
    let row = row.unwrap();
    let key = format!("customer = 'a-42' AND placed_at = {}", time(row));
    let new = r#"{"customer": "a-900", "placed_at": Timestamp("2026-12-31"), "number": 1,
                  "categories": Set(["Home"]), "items": {"it's": 2}}"#;
    let changes = [
        with(row, "note", "\"It's late\""),
        DocumentChange::Insert(Data::parse(new).unwrap()),
    ];
    let plan = Documents::plan(&server, &orders, &changes).unwrap();
    assert!(!plan.is_atomic);
    assert_eq!(
        plan.commands,
        [
            format!(
                "UPDATE shop.orders_by_customer SET note = 'It''s late' WHERE {key} IF note = \
                 null AND number != null"
            ),
            "INSERT INTO shop.orders_by_customer (customer, placed_at, categories, items, number) \
             VALUES ('a-900', '2026-12-31T00:00:00.000Z', {'Home'}, {'it''s': 2}, 1) IF NOT \
             EXISTS"
                .to_owned(),
        ]
    );
    let report = server.apply(&orders, &changes, permit, &control).unwrap();
    assert_eq!((report.applied, report.failure), (2, None));
    assert_eq!(
        read(&server, &orders, &key)[0].value.get("note"),
        Some(&Data::text("It's late"))
    );
    let error = server.apply(&orders, &changes, permit, &control);
    assert!(matches!(error, Err(Error::Conflict(_))), "{error:?}");
    let error = server.apply(&orders, &changes[1..], permit, &control);
    assert!(
        error
            .unwrap_err()
            .to_string()
            .contains("already contains the row")
    );
    let report = server.apply(&orders, &report.undo, permit, &control);
    assert_eq!(report.unwrap().failure, None);
    assert_eq!(read(&server, &orders, "customer = 'a-42'"), rows);
    assert!(read(&server, &orders, "customer = 'a-900'").is_empty());

    // A deletion compares all values.
    let deletion = [DocumentChange::Delete(row.clone())];
    server.execute(&format!("UPDATE shop.{ORDERS} SET paid = null WHERE {key}"));
    let error = server.apply(&orders, &deletion, permit, &control);
    assert!(matches!(error, Err(Error::Conflict(_))), "{error:?}");
}

#[test]
fn a_new_identifier_belongs_to_no_row() {
    let server = TimelineServer::new();
    let rows = read(&server, &table(CUSTOMERS), "");
    for _ in 0..rows.len() {
        let row = Data::parse("{id: UUID()}").unwrap();
        let row = server.settle(row, true).unwrap();
        let id = row.get("id").unwrap();
        let is_known = rows.iter().any(|known| known.value.get("id") == Some(id));
        assert!(!is_known, "{id:?}");
    }
}

#[test]
fn some_rows_cannot_change() {
    let server = TimelineServer::new();
    let refusal = |place: &Place, change: DocumentChange| {
        let error = Documents::plan(&server, place, &[change]).unwrap_err();
        error.to_string()
    };
    let row = read(&server, &view(), "status = 'open'").remove(0);
    let text = refusal(&view(), DocumentChange::Delete(row));
    assert!(text.contains("materialized view"), "{text}");
    let system = Place::new(PlaceKind::Table, ["system", "local"]);
    let row = read(&server, &system, "").remove(0);
    let text = refusal(&system, DocumentChange::Delete(row));
    assert!(text.contains("belongs to the server"), "{text}");
    let customers = table(CUSTOMERS);
    let row = read(&server, &customers, "").remove(0);
    let text = refusal(
        &customers,
        with(&row, "id", "UUID(\"6774a1c0-0000-4000-8000-000000000000\")"),
    );
    assert!(text.contains("primary key of a row"), "{text}");
    let text = refusal(&customers, with(&row, "city", "4"));
    assert_eq!(text, "city: Write the value as \"text\".");
}

#[test]
fn the_console_runs_a_few_statements() {
    let store = connect(TIMELINE, &TimelineServer::new());
    let text = "-- the customers\nSELECT name FROM shop.customers; /* ; */ DESCRIBE KEYSPACES;";
    let commands = store.console().plan(text, 0..text.len());
    let commands: Vec<&str> = commands
        .iter()
        .map(|command| command.text.as_str())
        .collect();
    assert_eq!(
        commands,
        ["SELECT name FROM shop.customers", "DESCRIBE KEYSPACES"]
    );
    let replies = run(&store, commands[0], 250).unwrap();
    let counts = replies.iter().map(|reply| match reply {
        Reply::Rows { rows, .. } => rows.len(),
        _ => 0,
    });
    assert_eq!(counts.sum::<usize>(), 250);
    assert_eq!(replies.last(), Some(&Reply::Truncated));

    let change = "UPDATE shop.customers SET city = 'Oslo' WHERE id = \
                  6774a1c0-0000-4000-8000-000000000000";
    assert_eq!(
        run(&store, change, 10),
        Ok(vec![Reply::Message("Done.".to_owned())])
    );
    let error = run(&store, "USE shop", 10).unwrap_err();
    assert!(error.to_string().contains("no statement USE"), "{error}");
    let error = run(&store, "SELECT * FORM shop.customers", 10).unwrap_err();
    assert!(
        matches!(&error, Error::Syntax(problem) if problem.range == (9..13)),
        "{error:?}"
    );
    let delete = "DELETE FROM shop.orders_by_customer WHERE customer = 'a-42'";
    assert!(
        command(store.console(), delete)
            .danger
            .unwrap()
            .contains("more than one row")
    );
    store
        .structure(&table(ORDERS), &Control::default())
        .unwrap();
    assert!(
        command(store.console(), delete)
            .danger
            .unwrap()
            .contains("(customer, placed_at)")
    );
    let role = store
        .console()
        .mask_secrets("CREATE ROLE a WITH PASSWORD = 'secret'");
    assert!(!role.contains("secret"), "{role}");
}

#[test]
fn a_table_describes_itself() {
    let server = TimelineServer::new();
    let structure = server
        .structure(&table(ORDERS), &Control::default())
        .unwrap();
    let titles: Vec<&str> = structure
        .listings
        .iter()
        .map(|list| list.title.as_str())
        .collect();
    assert_eq!(titles, ["Columns", "Materialized views", "Settings"]);
    assert_eq!(
        structure.listings[1].rows,
        [["orders_by_status", "status, placed_at, customer"]]
    );
    let definition = structure.definition.unwrap();
    assert!(definition.contains("CREATE TABLE shop.orders_by_customer (\n    customer text,"));
    assert!(definition.contains("\n\nCREATE MATERIALIZED VIEW shop.orders_by_status AS"));
}
