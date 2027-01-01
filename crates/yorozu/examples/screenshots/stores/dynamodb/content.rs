//! Creates the tables of the shop.

use serde_json::{Value, json};

use super::{
    super::shop::{self, CUSTOMER_COUNT, Customer, DAY, Order, amount, pick, product, time},
    Account,
    table::{Index, Item, Key, Kind, Table},
};

/// The time after an order until DynamoDB deletes the item.
const RETENTION: i64 = 730 * DAY;
const PAYMENTS: [&str; 3] = ["card", "invoice", "transfer"];

pub fn create() -> Account {
    let customers = Table::new(
        "customers",
        vec![Key::new("id", Kind::Number)],
        (1..=CUSTOMER_COUNT).map(|id| customer(&shop::customer(id))),
    );
    let mut orders = Table::new(
        "orders",
        vec![
            Key::new("customer", Kind::Text),
            Key::new("placed_at", Kind::Text),
        ],
        shop::orders().map(|value| order(&value)),
    );
    orders.indexes = vec![Index {
        name: "by-status",
        keys: vec![
            Key::new("status", Kind::Text),
            Key::new("placed_at", Kind::Text),
        ],
    }];
    orders.time_to_live = Some("expires_at");
    Account {
        tables: vec![customers, orders],
    }
}

fn text(value: impl Into<String>) -> Value {
    json!({ "S": value.into() })
}

fn number(value: impl ToString) -> Value {
    json!({ "N": value.to_string() })
}

/// Writes an amount in the form of the server, which stores no zeros at the end.
fn money(cents: i64) -> Value {
    let text = amount(cents);
    number(text.trim_end_matches('0').trim_end_matches('.'))
}

fn item<const N: usize>(fields: [(&str, Value); N]) -> Item {
    let fields = fields.into_iter();
    fields
        .map(|(name, value)| (name.to_owned(), value))
        .collect()
}

fn order(order: &Order) -> Item {
    let lines = order.lines.iter().map(|(index, quantity)| {
        let product = product(*index);
        json!({ "M": {
            "sku": text(product.sku),
            "quantity": number(quantity),
            "price": money(product.price),
        }})
    });
    let mut categories: Vec<&str> = order
        .lines
        .iter()
        .map(|(index, _)| product(*index).category)
        .collect();
    categories.sort_unstable();
    categories.dedup();
    let customer = shop::customer(order.customer);
    let mut item = item([
        ("customer", text(order.customer.to_string())),
        ("placed_at", text(format!("{}Z", time(order.placed_at)))),
        ("number", number(order.number)),
        ("status", text(order.status)),
        ("paid", json!({ "BOOL": order.status != "open" })),
        ("total", money(order.total())),
        ("items", json!({ "L": lines.collect::<Vec<Value>>() })),
        ("categories", json!({ "SS": categories })),
        ("expires_at", number(order.placed_at + RETENTION)),
    ]);
    if order.status != "open" {
        let method = PAYMENTS[pick(order.number, PAYMENTS.len())];
        item.insert("payment".to_owned(), text(method));
    }
    if order.status == "shipped" {
        let city = customer.city.map_or(json!({ "NULL": true }), text);
        let address = json!({ "M": { "name": text(customer.name), "city": city }});
        item.insert("address".to_owned(), address);
    }
    if let Some(note) = order.note() {
        item.insert("note".to_owned(), text(note));
    }
    item
}

fn customer(customer: &Customer) -> Item {
    item([
        ("id", number(customer.id)),
        ("name", text(&customer.name)),
        ("email", text(&customer.email)),
        ("city", customer.city.map_or(json!({ "NULL": true }), text)),
        (
            "created_at",
            text(format!("{}Z", time(customer.created_at))),
        ),
    ])
}
