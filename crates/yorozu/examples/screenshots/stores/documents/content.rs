//! Creates the documents of the shop.

use std::collections::BTreeMap;

use yorozu_core::{Data, Fields, PlaceKind};

use super::{
    super::{
        condition::value,
        shop::{
            self, CUSTOMER_COUNT, Customer, DAY, MINUTE, NOW, Order, Product, amount, mix, pick,
        },
    },
    Collection, Collections, DATABASE, SYSTEM_DATABASE, VERSION,
};

/// The number of measurements, one for each minute of a day.
const VIEW_COUNT: usize = 1_440;
/// The pages of the shop for the measurements.
const PAGES: [&str; 5] = ["/", "/products", "/cart", "/checkout", "/about"];
const DEVICES: [&str; 3] = ["phone", "desktop", "tablet"];
const CARRIERS: [&str; 2] = ["Kite Express", "Harbor Post"];
const LANGUAGES: [&str; 3] = ["en", "ja", "de"];

/// The middle part of the identifiers. The numbers of the shops, of the orders, and of the
/// new documents never have the same part.
#[derive(Clone, Copy)]
enum Group {
    Product = 1,
    Customer,
    Order,
    View,
    New,
}

/// Creates an object from names and values.
fn object<const N: usize>(fields: [(&str, Data); N]) -> Data {
    Data::Object(fields.map(|(name, value)| (name.to_owned(), value)).into())
}

fn put(document: &mut Data, name: &str, value: Data) {
    if let Data::Object(fields) = document {
        fields.push((name.to_owned(), value));
    }
}

pub fn date(seconds: i64) -> Data {
    let text = format!("{}.000Z", shop::time(seconds));
    Data::typed("ISODate", [Data::Text(text)])
}

fn decimal(cents: i64) -> Data {
    Data::typed("NumberDecimal", [Data::Text(amount(cents))])
}

/// Creates an identifier. The first digits are the time, as on a real server.
fn object_id(seconds: i64, group: Group, number: usize) -> Data {
    let machine = mix(group as usize) >> 24;
    let text = format!("{seconds:08x}{machine:010x}{number:06x}");
    Data::typed("ObjectId", [Data::Text(text)])
}

/// Creates the identifier of a document that a user adds.
pub fn new_id(number: usize) -> Data {
    object_id(NOW, Group::New, number)
}

/// Creates the value of the call `UUID()`.
pub fn new_uuid(number: usize) -> Data {
    let text = format!("6f1c2b9e-0a4d-4c1b-8e57-{number:012x}");
    Data::typed("UUID", [Data::Text(text)])
}

fn customer_id(customer: &Customer) -> Data {
    object_id(customer.created_at, Group::Customer, customer.id)
}

/// Creates all collections.
pub fn create() -> Collections {
    let customers = (1..=CUSTOMER_COUNT).map(|id| customer(&shop::customer(id)));
    let products = shop::products();
    let version = object([
        ("_id", Data::text("featureCompatibilityVersion")),
        ("version", Data::text(&VERSION[..3])),
    ]);
    let stored = [
        (
            [SYSTEM_DATABASE, "system.version"],
            PlaceKind::Collection,
            vec![version],
        ),
        (
            [DATABASE, "customers"],
            PlaceKind::Collection,
            customers.collect(),
        ),
        (
            [DATABASE, "orders"],
            PlaceKind::Collection,
            shop::orders()
                .map(|value| order(&value, &products))
                .collect(),
        ),
        (
            [DATABASE, "page_views"],
            PlaceKind::TimeSeries,
            (0..VIEW_COUNT).map(page_view).collect(),
        ),
        (
            [DATABASE, "products"],
            PlaceKind::Collection,
            products.iter().map(product).collect(),
        ),
    ];
    let stored = stored.map(|(path, kind, documents)| {
        let collection = Collection { kind, documents };
        (path.map(str::to_owned), collection)
    });
    Collections {
        stored: stored.into(),
        next: 0,
    }
}

fn product(product: &Product) -> Data {
    let index = product.index;
    let created_at = NOW - (900 - index as i64 * 9) * DAY;
    let tags = product.tags.iter().map(|tag| Data::text(*tag));
    let mut document = object([
        ("_id", object_id(created_at, Group::Product, index + 1)),
        ("sku", Data::text(&product.sku)),
        ("name", Data::text(&product.name)),
        ("category", Data::text(product.category)),
        ("color", Data::text(product.color)),
        ("price", decimal(product.price)),
        ("stock", Data::integer(product.stock)),
        ("tags", Data::Array(tags.collect())),
        (
            "size",
            object([
                ("width_cm", Data::integer(8 + pick(index / 4, 40) as i64)),
                (
                    "height_cm",
                    Data::integer(5 + pick(index / 4 + 90, 30) as i64),
                ),
            ]),
        ),
    ]);
    // Nobody rated some of the products.
    if index % 5 != 4 {
        let rating = 30 + pick(index, 20);
        let rating = Data::Number(format!("{}.{}", rating / 10, rating % 10));
        put(&mut document, "rating", rating);
    }
    if product.stock == 0 {
        put(&mut document, "restock_at", date(NOW + 14 * DAY));
    }
    document
}

fn customer(customer: &Customer) -> Data {
    let id = customer.id;
    let mut document = object([
        ("_id", customer_id(customer)),
        ("name", Data::text(&customer.name)),
        ("email", Data::text(&customer.email)),
    ]);
    if let Some(city) = customer.city {
        put(&mut document, "city", Data::text(city));
    }
    if id % 4 != 0 {
        let topics = ["paper", "home"].map(Data::text);
        let preferences = object([
            ("newsletter", Data::Bool(id.is_multiple_of(2))),
            ("language", Data::text(LANGUAGES[id % LANGUAGES.len()])),
            ("topics", Data::Array(topics.into())),
        ]);
        put(&mut document, "preferences", preferences);
    }
    let points = Data::text((pick(id, 900) * 10).to_string());
    put(&mut document, "points", Data::typed("NumberLong", [points]));
    put(&mut document, "created_at", date(customer.created_at));
    document
}

fn order(order: &Order, products: &[Product]) -> Data {
    let customer = shop::customer(order.customer);
    let items = order.lines.iter().map(|(index, quantity)| {
        let product = &products[*index];
        object([
            ("sku", Data::text(&product.sku)),
            ("name", Data::text(&product.name)),
            ("quantity", Data::integer(*quantity)),
            ("price", decimal(product.price)),
        ])
    });
    let buyer = object([
        ("id", customer_id(&customer)),
        ("name", Data::text(&customer.name)),
    ]);
    let mut document = object([
        (
            "_id",
            object_id(order.placed_at, Group::Order, order.number),
        ),
        ("number", Data::integer(order.number as i64)),
        ("status", Data::text(order.status)),
        ("customer", buyer),
        ("items", Data::Array(items.collect())),
        ("total", decimal(order.total())),
        ("placed_at", date(order.placed_at)),
    ]);
    if let Some(note) = order.note() {
        put(&mut document, "note", Data::text(note));
    }
    if order.status == "shipped" {
        let carrier = CARRIERS[order.number % CARRIERS.len()];
        // Some parcels are on their way, so the time of the arrival is null.
        let is_old = order.placed_at < NOW - 7 * DAY;
        let arrival = if is_old {
            date(order.placed_at + 3 * DAY)
        } else {
            Data::Null
        };
        let shipment = object([("carrier", Data::text(carrier)), ("delivered_at", arrival)]);
        put(&mut document, "shipment", shipment);
    }
    document
}

fn page_view(index: usize) -> Data {
    let measured_at = NOW - (VIEW_COUNT - index) as i64 * MINUTE;
    object([
        ("_id", object_id(measured_at, Group::View, index + 1)),
        ("measured_at", date(measured_at)),
        (
            "page",
            object([
                ("path", Data::text(PAGES[pick(index, PAGES.len())])),
                (
                    "device",
                    Data::text(DEVICES[pick(index + 7, DEVICES.len())]),
                ),
            ]),
        ),
        ("address", Data::text(shop::address(index / 3))),
        ("duration_ms", Data::integer(40 + pick(index, 400) as i64)),
    ])
}

/// Calculates the number and the sum of the orders in each month.
pub fn order_totals(orders: &[Data]) -> Vec<Data> {
    let mut months: BTreeMap<String, (i64, i64)> = BTreeMap::new();
    for order in orders {
        let text = |name: &str| match value(order, name) {
            Data::Typed(typed) => typed.arguments.first()?.as_text().map(str::to_owned),
            _ => None,
        };
        // A user can add an order without a time.
        let Some(month) = text("placed_at").and_then(|time| Some(time.get(..7)?.to_owned())) else {
            continue;
        };
        let cents = text("total").and_then(|total| total.replace('.', "").parse::<i64>().ok());
        let month = months.entry(month).or_default();
        month.0 += 1;
        month.1 += cents.unwrap_or_default();
    }
    let months = months.into_iter().map(|(month, (count, cents))| {
        let fields: Fields = vec![
            ("_id".to_owned(), Data::Text(month)),
            ("orders".to_owned(), Data::integer(count)),
            ("total".to_owned(), decimal(cents)),
        ];
        Data::Object(fields)
    });
    months.collect()
}
