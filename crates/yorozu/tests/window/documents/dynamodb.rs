//! The items of a table and of an index of DynamoDB.

mod changes;
mod pages;
mod unclear;
mod values;

use yorozu_core::Direction;

use super::{
    demo::stores::{ARCHIVE, ArchiveServer, Request},
    *,
};

const CUSTOMERS: &str = "customers";
const ORDERS: &str = "orders";
const READ_TABLE: &str = "DynamoDB bills the reading of the complete table. Only a condition for \
                          the partition key reads less.";
const READ_INDEX: &str = "DynamoDB bills the reading of the complete index. Only a condition for \
                          the partition key reads less.";

fn table(name: &str) -> Place {
    Place::new(PlaceKind::Table, [name])
}

fn index() -> Place {
    Place::new(PlaceKind::SecondaryIndex, [ORDERS, "by-status"])
}

/// Returns an attribute of a customer on the server, such as `{"S": "Oslo"}`.
fn of_customer(server: &ArchiveServer, id: &str, name: &str) -> Option<String> {
    let statement = format!("SELECT * FROM \"customers\" WHERE \"id\" = {id}");
    let items = server.execute(&statement);
    Some(items.first()?.get(name)?.to_text())
}

/// Returns a text in the form of the server.
fn stored(text: &str) -> Option<String> {
    Some(format!("{{\"S\": {}}}", Data::text(text).to_text()))
}

impl Desk<'_> {
    fn open_items(&mut self, place: &Place) -> ArchiveServer {
        let server = self.open_archive();
        self.open_place(ARCHIVE, place);
        server
    }

    fn column_of(&mut self, title: &str) -> usize {
        let titles = self.document_titles();
        titles.iter().position(|name| name == title).unwrap()
    }
}

#[gpui_kit::test]
fn a_table_and_an_index_show_items(cx: &mut TestAppContext) {
    let mut desk = Desk::new(cx);
    desk.open_archive();
    for (place, price, titles) in [
        (table(ORDERS), READ_TABLE, ["customer", "placed_at"]),
        (index(), READ_INDEX, ["customer", "placed_at"]),
    ] {
        desk.open_place(ARCHIVE, &place);
        assert_eq!(desk.document_titles()[..2], titles);
        assert_eq!(desk.document_count(), PAGE);
        for text in ["Items", "Count all items", "Read the items again"] {
            assert!(desk.says(text), "{text}");
        }
        assert_eq!(desk.says("New item"), place.kind == PlaceKind::Table);

        // The count reads everything, so the button explains the price.
        assert!(desk.says(price), "{place:?}");
        desk.select_document(PAGE - 1, "number");
        assert_eq!(desk.document_count(), 2 * PAGE);
        desk.click("count");
        assert_eq!(desk.total(), Some(2_400));
        desk.apply_text("condition", "\"status\" = 'shipped'");
        assert_eq!(desk.total(), None);
        desk.click("count");
        assert_eq!(desk.total(), Some(1_200));
    }
}

#[gpui_kit::test]
fn a_place_without_items_has_no_columns(cx: &mut TestAppContext) {
    let mut desk = Desk::new(cx);
    let server = desk.open_archive();
    for item in server.execute("SELECT * FROM \"orders\"") {
        let key = |name| item.get(name).and_then(|key| key.get("S")?.as_text());
        server.execute(&format!(
            "DELETE FROM \"orders\" WHERE \"customer\" = '{}' AND \"placed_at\" = '{}'",
            key("customer").unwrap(),
            key("placed_at").unwrap()
        ));
    }
    for place in [index(), table(ORDERS)] {
        desk.open_place(ARCHIVE, &place);
        assert_eq!(desk.document_count(), 0);
        assert_eq!(desk.reading_problem(), None);
        assert!(desk.document_titles().is_empty());
    }
    // The first item shows the columns.
    desk.click("add-document");
    desk.write_text(r#"{"total": 1, "placed_at": "2027-01-01", "customer": "7"}"#);
    desk.press("cmd-s");
    desk.click("apply-changes");
    assert_eq!(desk.pending_documents(), None);
    assert_eq!(desk.document_titles(), ["customer", "placed_at", "total"]);
}

#[gpui_kit::test]
fn a_value_becomes_a_condition_in_partiql(cx: &mut TestAppContext) {
    let mut desk = Desk::new(cx);
    desk.open_items(&table(ORDERS));
    let find = |desk: &mut Desk<'_>, name: &str, value: Option<Data>| {
        let mut rows = 0..desk.document_count();
        rows.find(|row| desk.document_value(*row, name) == value)
            .unwrap()
    };
    let categories = "StringSet([\"Home\", \"Kitchen\"])";
    for (name, value, position, condition) in [
        ("customer", Some("\"148\""), 3, "\"customer\" = '148'"),
        ("status", Some("\"open\""), 4, "\"status\" = 'open'"),
        ("payment", None, 4, "\"payment\" IS MISSING"),
        ("paid", Some("true"), 4, "\"paid\" = TRUE"),
        (
            "categories",
            Some(categories),
            4,
            "\"categories\" = <<'Home', 'Kitchen'>>",
        ),
    ] {
        let value = value.map(|text| Data::parse(text).unwrap());
        desk.apply_text("condition", "");
        let row = find(&mut desk, name, value.clone());
        // The table scrolls to the selected value.
        desk.select_document(row, name);
        desk.choose(row, name, position);
        assert_eq!(desk.condition(), condition);
        assert_eq!(desk.reading_problem(), None);
        let count = desk.document_count();
        assert!(count > 0, "{condition}");
        for row in 0..count {
            assert_eq!(desk.document_value(row, name), value, "{condition}");
        }
    }

    // An index has no commands for changes, and the condition has the same form.
    desk.open_place(ARCHIVE, &index());
    desk.select_document(0, "total");
    desk.choose(0, "total", 1);
    assert!(desk.condition().starts_with("\"total\" = "));
    assert!(desk.document_count() > 0);

    // The value NULL is not a missing attribute.
    desk.open_place(ARCHIVE, &table(CUSTOMERS));
    let row = find(&mut desk, "city", Some(Data::Null));
    desk.choose(row, "city", 4);
    assert_eq!(desk.condition(), "\"city\" IS NULL");
    let count = desk.document_count();
    assert!(count > 0 && count < 320, "{count}");
}

#[gpui_kit::test]
fn a_wrong_condition_has_a_reason(cx: &mut TestAppContext) {
    let mut desk = Desk::new(cx);
    desk.open_items(&table(CUSTOMERS));
    for (condition, problem) in [
        (
            "\"city\" = 'Oslo",
            "The text has no quotation mark at its end",
        ),
        ("\"id\" IN (1, 2", "( has no )"),
        (
            "\"id\" = 7; x",
            "A condition is a part of one statement. Remove the semicolon",
        ),
    ] {
        desk.apply_text("condition", condition);
        assert_eq!(desk.query_problem().as_deref(), Some(problem));
        assert_eq!(desk.label("query-problem").as_deref(), Some(problem));
        // The items stay.
        assert_eq!(desk.document_count(), 320);
    }
    // Only the server finds the last one.
    desk.apply_text("condition", "\"id\" == 7");
    let problem = desk.query_problem().unwrap();
    assert!(problem.ends_with(": Unexpected word"), "{problem}");
    assert_eq!(desk.label("query-problem"), Some(problem));
    desk.apply_text("condition", "\"id\" = 7");
    assert_eq!(desk.query_problem(), None);
    assert_eq!(desk.reading_problem(), None);
    assert_eq!(desk.document_count(), 1);
}

#[gpui_kit::test]
fn only_the_items_of_one_partition_have_an_order(cx: &mut TestAppContext) {
    let mut desk = Desk::new(cx);
    desk.open_items(&table(ORDERS));
    let placed_at = desk.column_of("placed_at");
    desk.click_sort(placed_at);
    let problem = desk.reading_problem().unwrap();
    assert!(problem.contains("Must have WHERE clause"), "{problem}");
    assert_eq!(desk.document_count(), PAGE);

    desk.apply_text("condition", "\"customer\" = '148'");
    assert_eq!(desk.reading_problem(), None);
    let order = desk.of_documents(|tab, _| tab.query().1.to_vec());
    assert_eq!(order, [("placed_at".to_owned(), Direction::Descending)]);
    let times = (0..desk.document_count())
        .map(|row| desk.document_value(row, "placed_at").unwrap().to_text())
        .collect::<Vec<_>>();
    assert!(times.len() > 1 && times.is_sorted_by(|one, other| one > other));
    desk.apply_text("order", "total");
    let problem = desk.reading_problem().unwrap();
    assert!(
        problem.contains("must be part of the primary key"),
        "{problem}"
    );
}

#[gpui_kit::test]
fn a_table_and_an_index_describe_themselves(cx: &mut TestAppContext) {
    let mut desk = Desk::new(cx);
    let server = desk.open_archive();
    for place in [table(ORDERS), index()] {
        desk.open_place(ARCHIVE, &place);
        desk.show_view(View::Structure);
        for text in ["by-status", "placed_at"] {
            assert!(desk.says(text), "{text}");
        }
    }
    desk.open_place(ARCHIVE, &table(ORDERS));
    desk.show_view(View::Structure);
    let definition = desk.definition();
    assert!(definition.starts_with("CreateTable {"), "{definition}");
    assert!(definition.contains("\"by-status\""), "{definition}");
    assert!(server.changes().is_empty());
}

#[gpui_kit::test]
fn a_file_contains_the_items(cx: &mut TestAppContext) {
    let mut desk = Desk::new(cx);
    desk.open_items(&table(ORDERS));
    desk.apply_text(
        "condition",
        "\"customer\" = '148' AND \"status\" = 'shipped'",
    );
    let json: Vec<serde_json::Value> =
        serde_json::from_str(&desk.write_documents("orders.json", 0)).unwrap();
    assert_eq!(json.len(), desk.document_count());
    // A set becomes a list, and a number keeps its type.
    assert!(json[0]["categories"][0].is_string(), "{}", json[0]);
    assert!(json[0]["total"].is_number(), "{}", json[0]);
    assert!(json[0]["address"]["name"].is_string(), "{}", json[0]);

    let lines = desk.write_documents("orders.csv", 2);
    let mut lines = lines.lines();
    assert_eq!(
        lines.next().unwrap(),
        "customer,placed_at,address,categories,expires_at,items,number,paid,payment,status,\
         total"
    );
    let first = lines.next().unwrap();
    assert!(first.starts_with("148,20"), "{first}");
    assert!(first.contains("\"{\"\"city\"\": "), "{first}");
}
