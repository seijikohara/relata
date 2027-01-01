//! Creates the keyspaces of the shop and of the server.

use yorozu_core::Data;

use super::{
    super::shop::{self, CUSTOMER_COUNT, Order, amount, mix, product, time},
    Keyspaces, VERSION,
    table::{Column, Kind, Role, Table},
};

/// The bits of a UUID for the version.
const VERSION_SHIFT: u32 = 12;

pub fn create() -> Keyspaces {
    let mut keyspaces = create_empty();
    let newest_first = Role::Clustering {
        is_descending: true,
    };
    let first = Role::Clustering {
        is_descending: false,
    };
    let customer = |role| Column::new("customer", Kind::Text, role);
    let placed_at = Column::new("placed_at", Kind::Timestamp, newest_first);
    let status = |role| Column::new("status", Kind::Text, role);
    let others = [
        Column::new("categories", Kind::Set, Role::Regular),
        Column::new("items", Kind::Map, Role::Regular),
        Column::new("note", Kind::Text, Role::Regular),
        Column::new("number", Kind::Int, Role::Regular),
        Column::new("paid", Kind::Boolean, Role::Regular),
    ];
    let total = Column::new("total", Kind::Decimal, Role::Regular);
    let table = |comment, columns, rows| Table {
        comment,
        columns,
        rows,
        source: None,
    };
    let mut columns = vec![customer(Role::Partition), placed_at];
    columns.extend(others);
    columns.extend([status(Role::Regular), total]);
    let orders = shop::orders().map(|value| order(&value)).collect();
    let orders = table(
        "The orders of each customer, the newest first",
        columns,
        orders,
    );
    let mut columns = vec![status(Role::Partition), placed_at, customer(first)];
    columns.extend(others);
    columns.push(total);
    let view = Table {
        source: Some("orders_by_customer"),
        ..table("", columns, Vec::new())
    };
    let customers = (1..=CUSTOMER_COUNT).map(customer_row).collect();
    let customers = table(
        "",
        vec![
            Column::new("id", Kind::Uuid, Role::Partition),
            Column::new("city", Kind::Text, Role::Regular),
            Column::new("created_at", Kind::Timestamp, Role::Regular),
            Column::new("email", Kind::Text, Role::Regular),
            Column::new("name", Kind::Text, Role::Regular),
        ],
        customers,
    );
    for (name, table) in [
        ("customers", customers),
        ("orders_by_customer", orders),
        ("orders_by_status", view),
    ] {
        keyspaces.add("shop", name, table);
    }
    keyspaces
}

/// Creates the shelves of two stores. All shelves of a store share its city.
pub fn shelves() -> Table {
    let clustering = Role::Clustering {
        is_descending: false,
    };
    let shelf = |store: &str, number, city: &str| {
        row([
            ("store", Data::text(store)),
            ("number", Data::integer(number)),
            ("city", Data::text(city)),
            ("category", Data::text("Books")),
        ])
    };
    Table {
        comment: "",
        columns: vec![
            Column::new("store", Kind::Text, Role::Partition),
            Column::new("number", Kind::Int, clustering),
            Column::new("city", Kind::Text, Role::Static),
            Column::new("category", Kind::Text, Role::Regular),
        ],
        rows: vec![shelf("east", 1, "Tokyo"), shelf("west", 1, "Osaka")],
        source: None,
    }
}

/// Creates a server that has only its own keyspaces.
pub fn create_empty() -> Keyspaces {
    let mut keyspaces = Keyspaces::default();
    let text = |name, role| Column::new(name, Kind::Text, role);
    let local = Table {
        comment: "information about the local node",
        columns: vec![
            text("key", Role::Partition),
            text("cluster_name", Role::Regular),
            text("release_version", Role::Regular),
        ],
        rows: vec![row([
            ("key", Data::text("local")),
            ("cluster_name", Data::text("Shop")),
            ("release_version", Data::text(VERSION)),
        ])],
        source: None,
    };
    let keyspace = |name: &str| {
        row([
            ("keyspace_name", Data::text(name)),
            ("durable_writes", Data::Bool(true)),
        ])
    };
    let names = Table {
        comment: "keyspace definitions",
        columns: vec![
            text("keyspace_name", Role::Partition),
            Column::new("durable_writes", Kind::Boolean, Role::Regular),
        ],
        rows: ["system", "system_schema"].map(keyspace).into(),
        source: None,
    };
    keyspaces.add("system", "local", local);
    keyspaces.add("system_schema", "keyspaces", names);
    keyspaces
}

fn row<const N: usize>(fields: [(&str, Data); N]) -> Data {
    Data::Object(fields.map(|(name, value)| (name.to_owned(), value)).into())
}

/// Creates a UUID that is always the same for a seed.
pub fn uuid(seed: usize, version: u16) -> Data {
    let (left, right) = (mix(seed), mix(seed + (1 << 32)));
    let (middle, rest) = ((left >> 32) as u16, (right >> 48) as u16 & 0x3fff | 0x8000);
    let high = left as u16 & 0x0fff | version << VERSION_SHIFT;
    let first = (left >> 16) as u32 ^ right as u32;
    let node = right & 0xffff_ffff_ffff;
    let text = format!("{first:08x}-{middle:04x}-{high:04x}-{rest:04x}-{node:012x}");
    Data::typed("UUID", [Data::Text(text)])
}

pub fn timestamp(seconds: i64) -> Data {
    Data::typed("Timestamp", [Data::text(format!("{}.000Z", time(seconds)))])
}

/// Creates a set. The server sorts the parts.
fn set(mut parts: Vec<&str>) -> Data {
    parts.sort_unstable();
    parts.dedup();
    let parts = parts.into_iter().map(Data::text).collect();
    Data::typed("Set", [Data::Array(parts)])
}

fn order(order: &Order) -> Data {
    let lines = order.lines.iter();
    let categories = lines.clone().map(|(index, _)| product(*index).category);
    let mut items: Vec<(String, Data)> = lines
        .map(|(index, quantity)| (product(*index).sku, Data::integer(*quantity)))
        .collect();
    items.sort_by(|left, right| left.0.cmp(&right.0));
    items.dedup_by(|left, right| left.0 == right.0);
    row([
        ("customer", Data::text(format!("a-{}", order.customer))),
        ("placed_at", timestamp(order.placed_at)),
        ("categories", set(categories.collect())),
        ("items", Data::Object(items)),
        ("note", order.note().map_or(Data::Null, Data::text)),
        ("number", Data::integer(order.number as i64)),
        ("paid", Data::Bool(order.status != "open")),
        ("status", Data::text(order.status)),
        ("total", Data::Number(amount(order.total()))),
    ])
}

fn customer_row(id: usize) -> Data {
    let customer = shop::customer(id);
    row([
        ("id", uuid(id, 4)),
        ("city", customer.city.map_or(Data::Null, Data::text)),
        ("created_at", timestamp(customer.created_at)),
        ("email", Data::text(customer.email)),
        ("name", Data::text(customer.name)),
    ])
}
