//! The rows of a table and of a materialized view of Cassandra.

mod changes;
mod unclear;
mod values;

use yorozu_core::Direction;

use super::{
    demo::stores::{Request, TIMELINE, TimelineServer},
    *,
};

const CUSTOMERS: &str = "customers";
const ORDERS: &str = "orders_by_customer";

fn table(name: &str) -> Place {
    Place::new(PlaceKind::Table, ["shop", name])
}

fn view() -> Place {
    Place::new(PlaceKind::View, ["shop", "orders_by_status"])
}

impl Desk<'_> {
    fn open_rows(&mut self, place: &Place) -> TimelineServer {
        let server = self.open_timeline();
        self.open_place(TIMELINE, place);
        server
    }

    /// Finds a row in the table by a part of its content.
    fn row_with(&mut self, name: &str, accept: impl Fn(&Data) -> bool) -> usize {
        let mut rows = 0..self.document_count();
        let is_found = |row: &usize| accept(&self.document_value(*row, name).unwrap());
        rows.find(is_found).unwrap()
    }
}

#[gpui_kit::test]
fn a_table_and_a_view_show_rows(cx: &mut TestAppContext) {
    let mut desk = Desk::new(cx);
    desk.open_timeline();
    // The sidebar names the product of every connection.
    desk.press("alt-cmd-s");
    for (place, titles) in [
        (table(ORDERS), ["customer", "placed_at", "categories"]),
        (view(), ["status", "placed_at", "customer"]),
    ] {
        desk.open_place(TIMELINE, &place);
        assert_eq!(desk.document_titles()[..3], titles);
        assert_eq!(desk.document_count(), PAGE);
        for text in ["Rows", "Count all rows", "Read the rows again"] {
            assert!(desk.says(text), "{text}");
        }
        assert_eq!(desk.says("New row"), place.kind == PlaceKind::Table);
        assert!(!desk.says("DynamoDB"));
        desk.select_document(PAGE - 1, "number");
        assert_eq!(desk.document_count(), 2 * PAGE);
        desk.click("count");
        assert_eq!(desk.total(), Some(2_400));
    }
}

#[gpui_kit::test]
fn a_place_without_rows_has_no_columns(cx: &mut TestAppContext) {
    let mut desk = Desk::new(cx);
    let server = desk.open_timeline();
    server.execute("TRUNCATE shop.orders_by_customer");
    for place in [view(), table(ORDERS)] {
        desk.open_place(TIMELINE, &place);
        assert_eq!(desk.document_count(), 0);
        assert_eq!(desk.reading_problem(), None);
    }
    // The first row shows the columns.
    desk.click("add-document");
    desk.write_text(r#"{"placed_at": Timestamp("2027-01-01"), "customer": "a-7", "number": 1}"#);
    desk.press("cmd-s");
    desk.click("apply-changes");
    assert_eq!(desk.pending_documents(), None);
    assert_eq!(desk.document_titles()[..2], ["customer", "placed_at"]);
    assert_eq!(desk.document_titles().len(), 9);
}

#[gpui_kit::test]
fn a_value_becomes_a_condition_in_cql(cx: &mut TestAppContext) {
    let mut desk = Desk::new(cx);
    desk.open_rows(&table(CUSTOMERS));
    let id = desk.document_value(3, "id").unwrap();
    let text = id.to_text().replace("UUID(\"", "").replace("\")", "");
    desk.choose(3, "id", 3);
    // The server finds the row with the complete key.
    assert_eq!(desk.condition(), format!("id = {text}"));
    assert_eq!(desk.document_count(), 1);
    desk.apply_text("condition", "");

    desk.open_place(TIMELINE, &table(ORDERS));
    for (name, position, start) in [
        ("customer", 3, "customer = 'a-"),
        ("placed_at", 3, "placed_at = '20"),
        ("status", 4, "status = '"),
        ("total", 4, "total = "),
        ("paid", 4, "paid = "),
    ] {
        desk.apply_text("condition", "");
        let value = desk.document_value(3, name);
        // The table scrolls to the selected value.
        desk.select_document(3, name);
        desk.choose(3, name, position);
        let condition = desk.condition();
        assert!(condition.starts_with(start), "{condition}");
        assert!(condition.ends_with(" ALLOW FILTERING"), "{condition}");
        assert_eq!(desk.reading_problem(), None, "{condition}");
        let count = desk.document_count();
        assert!(count > 0, "{condition}");
        for row in 0..count {
            assert_eq!(desk.document_value(row, name), value, "{condition}");
        }
    }

    // CQL has no condition for null and for a set, so the same position copies the value.
    desk.apply_text("condition", "");
    let row = desk.row_with("note", |note| *note == Data::Null);
    for name in ["note", "categories"] {
        desk.select_document(row, name);
        desk.choose(row, name, 4);
        assert_eq!(desk.condition(), "", "{name}");
    }
    assert!(desk.copied().starts_with("Set("), "{}", desk.copied());
}

#[gpui_kit::test]
fn a_wrong_condition_has_a_reason(cx: &mut TestAppContext) {
    let mut desk = Desk::new(cx);
    desk.open_rows(&table(ORDERS));
    for (condition, problem) in [
        ("customer = 'a", "The text has no end."),
        (
            "customer = 'a-7' LIMIT 5",
            "Write only the condition. Yorozu adds the order and the limit.",
        ),
    ] {
        desk.apply_text("condition", condition);
        assert_eq!(desk.query_problem().as_deref(), Some(problem));
        assert_eq!(desk.label("query-problem").as_deref(), Some(problem));
        assert_eq!(desk.document_count(), PAGE);
    }
    // The server finds the problem, and the field shows it.
    desk.apply_text("condition", "customer == 'a-7'");
    let problem = desk.query_problem().unwrap();
    assert!(problem.contains("no viable alternative"), "{problem}");
    assert_eq!(desk.label("query-problem"), Some(problem));
    desk.apply_text("condition", "status = 'open'");
    let problem = desk.reading_problem().unwrap();
    assert!(
        problem.contains("add ALLOW FILTERING to the end of the condition"),
        "{problem}"
    );
    assert_eq!(desk.document_count(), PAGE);
    desk.apply_text("condition", "status = 'open' ALLOW FILTERING");
    assert_eq!(desk.reading_problem(), None);
    desk.click("count");
    assert_eq!(desk.total(), Some(600));
}

#[gpui_kit::test]
fn only_the_rows_of_one_partition_have_an_order(cx: &mut TestAppContext) {
    let mut desk = Desk::new(cx);
    desk.open_rows(&table(ORDERS));
    desk.apply_text("order", "placed_at");
    let problem = desk.reading_problem().unwrap();
    assert!(
        problem.contains("only supported when the partition key is restricted"),
        "{problem}"
    );
    assert_eq!(desk.document_count(), PAGE);
    desk.apply_text("condition", "customer = 'a-7'");
    assert_eq!(desk.reading_problem(), None);
    let order = desk.of_documents(|tab, _| tab.query().1.to_vec());
    assert_eq!(order, [("placed_at".to_owned(), Direction::Ascending)]);
    let times = |desk: &mut Desk<'_>| -> Vec<String> {
        let rows = 0..desk.document_count();
        rows.map(|row| desk.document_value(row, "placed_at").unwrap().to_text())
            .collect()
    };
    let first = times(&mut desk);
    assert!(first.len() > 1 && first.is_sorted());
    // The header gives the opposite order, which the table has.
    desk.click_sort(1);
    assert_eq!(desk.reading_problem(), None);
    assert!(times(&mut desk).iter().eq(first.iter().rev()));
    desk.apply_text("order", "total");
    let problem = desk.reading_problem().unwrap();
    assert!(problem.contains("clustered columns"), "{problem}");
}

#[gpui_kit::test]
fn a_table_and_a_view_describe_themselves(cx: &mut TestAppContext) {
    let mut desk = Desk::new(cx);
    desk.open_timeline();
    for (place, start) in [
        (table(ORDERS), "CREATE TABLE shop.orders_by_customer ("),
        (view(), "CREATE MATERIALIZED VIEW shop.orders_by_status"),
    ] {
        desk.open_place(TIMELINE, &place);
        desk.show_view(View::Structure);
        for text in ["Columns", "placed_at", "map<text, int>"] {
            assert!(desk.says(text), "{text}");
        }
        let definition = desk.definition();
        assert!(definition.starts_with(start), "{definition}");
    }
}

#[gpui_kit::test]
fn a_file_contains_the_rows(cx: &mut TestAppContext) {
    let mut desk = Desk::new(cx);
    desk.open_rows(&table(ORDERS));
    desk.apply_text("condition", "customer = 'a-7'");
    let json: Vec<serde_json::Value> =
        serde_json::from_str(&desk.write_documents("orders.json", 0)).unwrap();
    assert_eq!(json.len(), desk.document_count());
    // A set becomes a list, and a time becomes a text.
    assert!(json[0]["categories"][0].is_string(), "{}", json[0]);
    assert!(json[0]["placed_at"].is_string(), "{}", json[0]);
    assert!(json[0]["items"].is_object(), "{}", json[0]);

    let lines = desk.write_documents("orders.csv", 2);
    let mut lines = lines.lines();
    assert_eq!(
        lines.next().unwrap(),
        "customer,placed_at,categories,items,note,number,paid,status,total"
    );
    let first = lines.next().unwrap();
    assert!(first.starts_with("a-7,20"), "{first}");
}
