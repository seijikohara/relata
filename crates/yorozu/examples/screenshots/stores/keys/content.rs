//! Creates the keys of the shop.

use std::{collections::BTreeMap, time::Duration};

use yorozu_core::{Data, KeyItems, KeyName, StreamEntry};

use super::{
    super::shop::{self, CUSTOMER_COUNT, DAY, HOUR, MINUTE, NOW, amount, mix, pick},
    Databases, Key, Keyspace, Pair,
};

const SESSION_COUNT: usize = 800;
const CART_COUNT: usize = 267;
/// The number of days with a counter of the visits.
const VISIT_DAYS: i64 = 31;
const EMAIL_COUNT: usize = 240;
const EVENT_COUNT: usize = 240;
/// The seconds after which the server deletes a session or a cart.
const SESSION_TIME: usize = 2 * 60 * 60;
const CART_TIME: usize = 7 * 24 * 60 * 60;
/// The name of a key that is not a text, as programs with binary identifiers create it.
const BINARY_NAME: &[u8] = b"cache:\xff\x00\x9c";
const PAGES: [&str; 4] = ["/", "/products", "/cart", "/checkout"];
const TEMPLATES: [&str; 3] = ["order-confirmation", "parcel-sent", "newsletter"];
const EVENTS: [&str; 4] = ["sign-in", "add-to-cart", "order", "sign-out"];

fn pair(name: &str, value: impl Into<String>) -> Pair {
    (name.into(), value.into().into_bytes())
}

fn seconds(seed: usize, limit: usize) -> Option<Duration> {
    Some(Duration::from_secs(60 + pick(seed, limit - 60) as u64))
}

pub fn create() -> Databases {
    let mut keys = Keyspace::new();
    let mut add = |name: String, items: KeyItems, expires_in: Option<Duration>| {
        keys.insert(KeyName::new(name), Key { items, expires_in });
    };
    for number in 0..SESSION_COUNT {
        let name = format!("session:{:016x}", mix(number + 5_000));
        add(name, session(number), seconds(number, SESSION_TIME));
    }
    for number in 1..=CART_COUNT {
        let items = KeyItems::Json(cart(number));
        add(format!("cart:{number}"), items, seconds(number, CART_TIME));
    }
    let products = shop::products();
    for product in &products {
        let tags = product.tags.iter().map(|tag| tag.as_bytes().to_vec());
        add(
            format!("tags:{}", product.sku),
            KeyItems::Set(tags.collect()),
            None,
        );
        let stock = KeyItems::Text(product.stock.to_string().into_bytes());
        add(format!("stock:{}", product.sku), stock, None);
    }
    for day in 0..VISIT_DAYS {
        let date = &shop::time(NOW - day * DAY)[..10];
        let count = 900 + pick(day as usize, 2_000);
        let text = KeyItems::Text(count.to_string().into_bytes());
        add(
            format!("visits:{date}"),
            text,
            seconds(day as usize, CART_TIME),
        );
    }
    let emails = (0..EMAIL_COUNT).map(|number| email(number).to_text().into_bytes());
    add(
        "queue:emails".to_owned(),
        KeyItems::List(emails.collect()),
        None,
    );
    let events = (0..EVENT_COUNT).map(event);
    add(
        "events".to_owned(),
        KeyItems::Stream(events.collect()),
        None,
    );
    add(
        "ranking:products".to_owned(),
        KeyItems::SortedSet(ranking()),
        None,
    );
    let page = "<!doctype html>\n<title>Shop</title>\n<h1>Good morning</h1>\n";
    let page = KeyItems::Text(page.as_bytes().to_vec());
    add("page:home".to_owned(), page, None);
    let config = vec![
        pair("currency", "EUR"),
        pair("free-delivery-from", "50"),
        pair("maintenance", "0"),
    ];
    add("config:shop".to_owned(), KeyItems::Hash(config), None);
    let picture = KeyItems::Text(b"\x89PNG\r\n\x1a\n\x00\x00\x00\x0dIHDR".to_vec());
    keys.insert(
        KeyName(BINARY_NAME.to_vec()),
        Key {
            items: picture,
            expires_in: None,
        },
    );
    Databases {
        keys: BTreeMap::from([(0, keys)]),
        dumps: Vec::new(),
        next_entry: 0,
    }
}

fn session(number: usize) -> KeyItems {
    let customer = shop::customer(pick(number, CUSTOMER_COUNT) + 1);
    let started_at = NOW - pick(number + 1, 120) as i64 * MINUTE;
    KeyItems::Hash(vec![
        pair("customer", customer.id.to_string()),
        pair("name", customer.name),
        pair("email", customer.email),
        pair("address", shop::address(number)),
        pair("started_at", format!("{}Z", shop::time(started_at))),
        pair("last_page", PAGES[pick(number + 2, PAGES.len())]),
    ])
}

fn cart(number: usize) -> Data {
    let mut total = 0;
    let lines = (0..number % 3 + 1).map(|line| {
        let product = shop::product(pick(number * 5 + line, shop::PRODUCT_COUNT));
        let quantity = line as i64 + 1;
        total += product.price * quantity;
        let fields = [
            ("sku", Data::text(product.sku)),
            ("quantity", Data::integer(quantity)),
            ("price", Data::Number(amount(product.price))),
        ];
        Data::Object(fields.map(|(name, value)| (name.to_owned(), value)).into())
    });
    let lines = Data::Array(lines.collect());
    let updated_at = NOW - pick(number, 72) as i64 * HOUR;
    let fields = [
        ("customer", Data::integer(number as i64)),
        ("items", lines),
        ("total", Data::Number(amount(total))),
        ("voucher", Data::Null),
        (
            "updated_at",
            Data::Text(format!("{}Z", shop::time(updated_at))),
        ),
    ];
    Data::Object(fields.map(|(name, value)| (name.to_owned(), value)).into())
}

fn email(number: usize) -> Data {
    let customer = shop::customer(pick(number + 40, CUSTOMER_COUNT) + 1);
    let fields = [
        ("to", Data::text(customer.email)),
        ("template", Data::text(TEMPLATES[number % TEMPLATES.len()])),
        ("attempt", Data::integer(1)),
    ];
    Data::Object(fields.map(|(name, value)| (name.to_owned(), value)).into())
}

/// Creates an entry of the stream. The first one is the newest.
fn event(number: usize) -> StreamEntry {
    let time = NOW - number as i64 * 5 * MINUTE;
    let customer = pick(number + 70, CUSTOMER_COUNT) + 1;
    StreamEntry {
        id: format!("{}-0", time * 1_000),
        fields: vec![
            pair("type", EVENTS[number % EVENTS.len()]),
            pair("customer", customer.to_string()),
            pair("address", shop::address(number)),
        ],
    }
}

/// Counts the sold products. The product with the smallest number is the first one.
fn ranking() -> Vec<(Vec<u8>, String)> {
    let mut sold = vec![0; shop::PRODUCT_COUNT];
    for (index, quantity) in shop::orders().flat_map(|order| order.lines) {
        sold[index] += quantity;
    }
    let sold = sold.into_iter().enumerate();
    let ranking = sold.map(|(index, count)| {
        let sku = shop::product(index).sku.into_bytes();
        (sku, count.to_string())
    });
    ranking.collect()
}
