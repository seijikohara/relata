//! Creates the indexes of the shop.

use yorozu_core::Data;

use super::{
    super::shop::{self, DAY, HOUR, NOW, amount, mix, pick},
    answers::{json, object},
    cluster::{Alias, Cluster, Index},
};

/// The index with the orders of the year. The alias has a shorter name.
const ORDERS: &str = "orders-2026";
const ORDERS_ALIAS: &str = "orders";
const PRODUCTS: &str = "products";
const VIEWS: &str = "page-views";
/// The index that contains the documents of the data stream.
const VIEWS_INDEX: &str = ".ds-page-views-000001";
const VIEW_COUNT: usize = 180;
const PAGES: [&str; 5] = ["/", "/products", "/cart", "/checkout", "/about"];
const DEVICES: [&str; 3] = ["phone", "desktop", "tablet"];

/// The field `note` contains only words, so it has no order.
const ORDER_FIELDS: &str = r#"{"properties": {
    "number": {"type": "integer"},
    "status": {"type": "keyword"},
    "customer": {"properties": {
        "id": {"type": "integer"},
        "name": {"type": "text", "fields": {"raw": {"type": "keyword"}}},
        "city": {"type": "keyword"}}},
    "total": {"type": "double"},
    "items": {"properties": {
        "sku": {"type": "keyword"},
        "quantity": {"type": "integer"}}},
    "placed_at": {"type": "date"},
    "note": {"type": "text"}}}"#;
const PRODUCT_FIELDS: &str = r#"{"properties": {
    "name": {"type": "text", "fields": {"raw": {"type": "keyword"}}},
    "category": {"type": "keyword"},
    "color": {"type": "keyword"},
    "tags": {"type": "keyword"},
    "price": {"type": "double"},
    "stock": {"type": "integer"}}}"#;
const VIEW_FIELDS: &str = r#"{"_data_stream_timestamp": {"enabled": true}, "properties": {
    "@timestamp": {"type": "date"},
    "path": {"type": "keyword"},
    "device": {"type": "keyword"},
    "duration_ms": {"type": "integer"}}}"#;

/// Creates a server that contains only an index of the product.
pub fn create_empty() -> Cluster {
    let mut cluster = Cluster::default();
    let index = Index::new(json("{}"), []);
    cluster
        .indexes
        .insert(".plugins-ml-config".to_owned(), index);
    cluster
}

pub fn create() -> Cluster {
    let mut cluster = Cluster::default();
    let orders = shop::orders().map(|value| (value.number.to_string(), order(&value)));
    let products = shop::products();
    let products = products
        .iter()
        .map(|value| (value.sku.clone(), product(value)));
    let views = (0..VIEW_COUNT).map(|number| (format!("{:016x}", mix(number)), view(number)));
    cluster.indexes = [
        (ORDERS, Index::new(json(ORDER_FIELDS), orders)),
        (PRODUCTS, Index::new(json(PRODUCT_FIELDS), products)),
        (VIEWS_INDEX, Index::new(json(VIEW_FIELDS), views)),
    ]
    .map(|(name, index)| (name.to_owned(), index))
    .into();
    let alias = Alias {
        index: ORDERS.to_owned(),
        is_write_index: false,
    };
    cluster.aliases.insert(ORDERS_ALIAS.to_owned(), vec![alias]);
    cluster
        .streams
        .insert(VIEWS.to_owned(), vec![VIEWS_INDEX.to_owned()]);
    cluster
}

/// Writes the amount as the shop sent it, with two decimal places.
fn decimal(cents: i64) -> Data {
    Data::Number(amount(cents))
}

fn date(seconds: i64) -> Data {
    Data::Text(format!("{}Z", shop::time(seconds)))
}

fn order(order: &shop::Order) -> Data {
    let customer = shop::customer(order.customer);
    let items = order.lines.iter().map(|(product, quantity)| {
        object([
            ("sku", Data::Text(shop::product(*product).sku)),
            ("quantity", Data::integer(*quantity)),
        ])
    });
    let mut person = vec![
        ("id".to_owned(), Data::integer(customer.id as i64)),
        ("name".to_owned(), Data::Text(customer.name)),
    ];
    let city = customer
        .city
        .map(|city| ("city".to_owned(), Data::text(city)));
    person.extend(city);
    let mut fields = vec![
        ("number".to_owned(), Data::integer(order.number as i64)),
        ("status".to_owned(), Data::text(order.status)),
        ("customer".to_owned(), Data::Object(person)),
        ("total".to_owned(), decimal(order.total())),
        ("items".to_owned(), Data::Array(items.collect())),
        ("placed_at".to_owned(), date(order.placed_at)),
    ];
    let note = order
        .note()
        .map(|note| ("note".to_owned(), Data::text(note)));
    fields.extend(note);
    Data::Object(fields)
}

fn product(product: &shop::Product) -> Data {
    let tags = product.tags.iter().map(|tag| Data::text(*tag));
    object([
        ("name", Data::text(&product.name)),
        ("category", Data::text(product.category)),
        ("color", Data::text(product.color)),
        ("tags", Data::Array(tags.collect())),
        ("price", decimal(product.price)),
        ("stock", Data::integer(product.stock)),
    ])
}

fn view(number: usize) -> Data {
    let time = NOW - DAY + number as i64 * HOUR / 10;
    object([
        ("@timestamp", date(time)),
        ("path", Data::text(PAGES[pick(number, PAGES.len())])),
        (
            "device",
            Data::text(DEVICES[pick(number * 3, DEVICES.len())]),
        ),
        (
            "duration_ms",
            Data::integer(pick(number * 5, 900) as i64 + 20),
        ),
    ])
}
