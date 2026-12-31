//! The databases of an invented shop. The pictures and the tests use them.

#[allow(dead_code, reason = "The pictures change no data in the stores.")]
#[path = "stores.rs"]
pub mod stores;

use std::path::Path;

use anyhow::{Context as _, Result};
use yorozu::{model::SavedConnection, store::Store};
use yorozu_core::{Connection, Control, Password, Profile, Server, Statement, Target, Tls, Tunnel};

/// The tables, in an order that respects the references.
const STRUCTURE: &[&str] = &[
    "CREATE TABLE customers (
        id INTEGER PRIMARY KEY,
        name VARCHAR(80) NOT NULL,
        email VARCHAR(120) NOT NULL,
        city VARCHAR(40),
        preferences JSON,
        created_at DATETIME NOT NULL
    )",
    "CREATE TABLE products (
        id INTEGER PRIMARY KEY,
        name VARCHAR(80) NOT NULL,
        price DECIMAL(10, 2) NOT NULL,
        stock INTEGER NOT NULL DEFAULT 0,
        picture BLOB
    )",
    "CREATE TABLE orders (
        id INTEGER PRIMARY KEY,
        customer_id INTEGER NOT NULL REFERENCES customers (id),
        status VARCHAR(20) NOT NULL DEFAULT 'open',
        total DECIMAL(10, 2) NOT NULL,
        note TEXT,
        placed_at DATETIME NOT NULL
    )",
    "CREATE TABLE order_items (
        id INTEGER PRIMARY KEY,
        order_id INTEGER NOT NULL REFERENCES orders (id) ON DELETE CASCADE,
        product_id INTEGER NOT NULL REFERENCES products (id),
        quantity INTEGER NOT NULL,
        price DECIMAL(10, 2) NOT NULL
    )",
    "CREATE TABLE search_terms (term VARCHAR(40), hits INTEGER)",
    "CREATE INDEX orders_customer ON orders (customer_id)",
    "CREATE INDEX order_items_order ON order_items (order_id)",
    "CREATE UNIQUE INDEX customers_email ON customers (email)",
    "CREATE VIEW open_orders AS SELECT * FROM orders WHERE status = 'open'",
];

const CITIES: [&str; 5] = ["Lisbon", "Kyoto", "Bremen", "Porto", "Sapporo"];
const PEOPLE: [(&str, &str); 3] = [
    ("Mina Sato", "mina"),
    ("Leo Fischer", "leo"),
    ("Ana Silva", "ana"),
];
/// The other customers are shops, because the pictures name only three persons.
const SHOPS: [&str; 8] = [
    "Harbor Books",
    "Kite Studio",
    "Corner Bakery",
    "Lantern Hotel",
    "Tidal Cafe",
    "Paper Garden",
    "North Pier Market",
    "Moss and Fern",
];
const PRODUCTS: [(&str, &str); 12] = [
    ("Linen notebook", "12.50"),
    ("Brass pen", "24.00"),
    ("Tea towel", "9.80"),
    ("Enamel mug", "14.20"),
    ("Beeswax candle", "18.00"),
    ("Cedar soap", "7.40"),
    ("Wool blanket", "89.00"),
    ("Glass carafe", "32.60"),
    ("Olive wood spoon", "11.90"),
    ("Paper lantern", "16.75"),
    ("Cotton tote", "13.00"),
    ("Ceramic vase", "45.50"),
];
const STATUSES: [&str; 4] = ["paid", "shipped", "open", "shipped"];
const CUSTOMER_COUNT: usize = 60;
const ORDER_COUNT: usize = 1_240;
/// The customer of the pictures, and one of the orders.
const CUSTOMER: usize = 42;
const ORDERS_OF_CUSTOMER: [usize; 3] = [1_007, 1_102, 1_185];

/// Creates the file of a shop. `is_staging` changes a few rows and one column,
/// so a comparison finds differences.
pub fn create_shop(file: &Path, is_staging: bool) -> Result<()> {
    std::fs::write(file, "")?;
    let profile = Profile::new(Target::Sqlite(file.to_owned()));
    let control = Control::default();
    let connection = Connection::open(profile, Password::none(), &control)?;
    let run = |sql: &str| {
        connection
            .main()
            .run(&Statement::write(sql), 1, &control, &mut |_| {})
            .map(drop)
            .with_context(|| sql.chars().take(120).collect::<String>())
    };
    STRUCTURE.iter().try_for_each(|sql| run(sql))?;
    let insert = |table: &str, rows: Vec<String>| {
        run(&format!("INSERT INTO {table} VALUES {}", rows.join(", ")))
    };
    insert("customers", (1..=CUSTOMER_COUNT).map(customer).collect())?;
    insert(
        "products",
        PRODUCTS
            .iter()
            .enumerate()
            .map(|(index, (name, price))| {
                let stock = (index * 37 + 11) % 90;
                let picture = if index % 3 == 0 {
                    "x'89504e470d0a1a0a0000000d'"
                } else {
                    "NULL"
                };
                format!("({}, '{name}', {price}, {stock}, {picture})", index + 1)
            })
            .collect(),
    )?;
    let first = 1_001;
    let orders = first..first + ORDER_COUNT;
    insert("orders", orders.clone().map(order).collect())?;
    insert("order_items", items(orders))?;
    insert(
        "search_terms",
        vec!["('mug', 310)".to_owned(), "('candle', 180)".to_owned()],
    )?;
    if is_staging {
        for sql in [
            "ALTER TABLE products ADD COLUMN weight_grams INTEGER",
            "UPDATE products SET price = 26.00 WHERE id = 2",
            "UPDATE products SET stock = stock + 5, name = 'Enamel mug, blue' WHERE id = 4",
            "UPDATE products SET price = 47.00 WHERE id = 12",
            "INSERT INTO products VALUES (13, 'Rattan basket', 38.00, 12, NULL, 640)",
            "INSERT INTO products VALUES (14, 'Slate coaster', 6.20, 80, NULL, 210)",
            "DELETE FROM order_items WHERE product_id = 9",
            "DELETE FROM products WHERE id = 9",
        ] {
            run(sql)?;
        }
    }
    connection.close();
    Ok(())
}

/// Returns the name and the first part of the mail address of a customer.
fn identity(id: usize) -> (String, String) {
    match id {
        CUSTOMER => (PEOPLE[0].0.to_owned(), PEOPLE[0].1.to_owned()),
        7 => (PEOPLE[1].0.to_owned(), PEOPLE[1].1.to_owned()),
        19 => (PEOPLE[2].0.to_owned(), PEOPLE[2].1.to_owned()),
        _ => {
            let shop = SHOPS[id % SHOPS.len()];
            (
                format!("{shop} {}", id / SHOPS.len() + 1),
                format!("{}.{id}", shop.to_lowercase().replace(' ', ".")),
            )
        }
    }
}

/// Returns the city of a customer. Some customers did not give it.
fn city(id: usize) -> Option<&'static str> {
    (id % 11 != 0).then(|| CITIES[id % CITIES.len()])
}

fn customer(id: usize) -> String {
    let (name, email) = identity(id);
    let city = city(id).map_or("NULL".to_owned(), |city| format!("'{city}'"));
    let preferences = if id % 4 == 0 {
        "NULL".to_owned()
    } else {
        format!(
            r#"'{{"newsletter":{},"language":"{}","topics":["paper","home"]}}'"#,
            id % 2 == 0,
            ["en", "ja", "de"][id % 3]
        )
    };
    format!(
        "({id}, '{name}', '{email}@example.com', {city}, {preferences}, '2026-{:02}-{:02} 09:{:02}:00')",
        id % 12 + 1,
        id % 28 + 1,
        id % 60
    )
}

fn order(id: usize) -> String {
    let customer = match id {
        id if ORDERS_OF_CUSTOMER.contains(&id) => CUSTOMER,
        // No other order belongs to the customer of the pictures.
        _ => match id * 7 % CUSTOMER_COUNT + 1 {
            CUSTOMER => 1,
            other => other,
        },
    };
    let note = match id % 9 {
        0 => "'Leave the parcel at the reception'",
        4 => "'Gift wrap'",
        _ => "NULL",
    };
    format!(
        "({id}, {customer}, '{}', {}.{:02}, {note}, '2026-{:02}-{:02} {:02}:{:02}:00')",
        STATUSES[id % STATUSES.len()],
        20 + id * 13 % 180,
        id * 29 % 100,
        id % 12 + 1,
        id % 28 + 1,
        8 + id % 12,
        id * 7 % 60
    )
}

fn items(orders: std::ops::Range<usize>) -> Vec<String> {
    let count = |order: usize| {
        if order == ORDERS_OF_CUSTOMER[0] {
            5
        } else {
            order % 3 + 1
        }
    };
    orders
        .flat_map(|order| (0..count(order)).map(move |line| (order, line)))
        .enumerate()
        .map(|(index, (order, line))| {
            let product = (order * 5 + line * 3) % PRODUCTS.len();
            format!(
                "({}, {order}, {}, {}, {})",
                index + 1,
                product + 1,
                line % 3 + 1,
                PRODUCTS[product].1
            )
        })
        .collect()
}

/// Creates both shops, and the settings with all connections.
pub fn create(folder: &Path) -> Result<Store> {
    let (staging, production) = (folder.join("staging.db"), folder.join("production.db"));
    create_shop(&staging, true)?;
    create_shop(&production, false)?;
    let mut connections = vec![
        connection("staging", "Shop staging", 1, Target::Sqlite(staging)),
        connection(
            "production",
            "Shop production",
            3,
            Target::Sqlite(production),
        ),
        connection(
            "warehouse",
            "Warehouse",
            0,
            Target::PostgreSql(server("warehouse.example.com", 5432, "reports")),
        ),
        connection(
            "analytics",
            "Analytics",
            4,
            Target::MySql(server("192.168.4.20", 3306, "analytics")),
        ),
    ];
    connections[1].profile.is_protected = true;
    connections[2].profile.is_protected = true;
    connections.extend(stores::connections());
    let store = Store::in_folder(&folder.join("settings"));
    store.write("connections.json", &connections)?;
    Ok(store)
}

fn connection(id: &str, name: &str, color: u8, target: Target) -> SavedConnection {
    SavedConnection {
        id: id.to_owned().into(),
        ..SavedConnection::new(name.to_owned(), color, Profile::new(target))
    }
}

fn server(host: &str, port: u16, database: &str) -> Server {
    Server {
        host: host.to_owned(),
        port,
        user: "mina".to_owned(),
        database: Some(database.to_owned()),
        tls: Tls::Verified { ca_file: None },
        tunnel: Some(Tunnel {
            destination: "bastion".to_owned(),
            arguments: Vec::new(),
        }),
    }
}
