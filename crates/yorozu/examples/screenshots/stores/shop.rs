//! The content of the invented shop. The three servers describe the same products,
//! customers, and orders.

use super::super::{PRODUCTS, STATUSES, city, identity};

/// The time of every sample, 2026-12-31 09:00 UTC, in seconds since 1970.
pub const NOW: i64 = 1_798_707_600;
pub const MINUTE: i64 = 60;
pub const HOUR: i64 = 60 * MINUTE;
pub const DAY: i64 = 24 * HOUR;

pub const PRODUCT_COUNT: usize = PRODUCTS.len() * COLORS.len();
pub const CUSTOMER_COUNT: usize = 320;
pub const ORDER_COUNT: usize = 2_400;
const FIRST_ORDER: usize = 1_001;
/// The time between two orders. All orders belong to the last ten months.
const ORDER_INTERVAL: i64 = 3 * HOUR;
const COLORS: [&str; 4] = ["sand", "blue", "moss", "rose"];
/// The categories and the tags, in the order of the products.
const DETAILS: [(&str, &[&str]); PRODUCTS.len()] = [
    ("Stationery", &["paper", "desk"]),
    ("Stationery", &["paper", "metal"]),
    ("Kitchen", &["textile"]),
    ("Kitchen", &["metal", "drinks"]),
    ("Home", &["scent", "light"]),
    ("Bath", &["scent", "wood"]),
    ("Home", &["textile", "winter"]),
    ("Kitchen", &["glass", "drinks"]),
    ("Kitchen", &["wood"]),
    ("Home", &["paper", "light"]),
    ("Bags", &["textile"]),
    ("Home", &["ceramic"]),
];
pub const CATEGORIES: [&str; 5] = ["Bags", "Bath", "Home", "Kitchen", "Stationery"];

/// A product in one color.
#[derive(Clone, Debug)]
pub struct Product {
    pub index: usize,
    pub sku: String,
    pub name: String,
    pub color: &'static str,
    pub category: &'static str,
    pub tags: &'static [&'static str],
    /// The price in cents.
    pub price: i64,
    pub stock: i64,
}

#[derive(Clone, Debug)]
pub struct Customer {
    pub id: usize,
    pub name: String,
    pub email: String,
    pub city: Option<&'static str>,
    pub created_at: i64,
}

#[derive(Clone, Debug)]
pub struct Order {
    pub number: usize,
    pub customer: usize,
    pub status: &'static str,
    /// The positions of the products, and the quantities.
    pub lines: Vec<(usize, i64)>,
    pub placed_at: i64,
}

/// Returns a number that looks random, but is always the same for a seed. The function is
/// the output step of SplitMix64.
pub fn mix(seed: usize) -> u64 {
    let mut value = (seed as u64)
        .wrapping_add(1)
        .wrapping_mul(0x9e37_79b9_7f4a_7c15);
    value = (value ^ (value >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
    value = (value ^ (value >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
    value ^ (value >> 31)
}

/// Chooses a position in a list.
pub fn pick(seed: usize, count: usize) -> usize {
    (mix(seed) % count as u64) as usize
}

pub fn products() -> Vec<Product> {
    (0..PRODUCT_COUNT).map(product).collect()
}

/// Returns a product by its position.
pub fn product(index: usize) -> Product {
    let kind = index / COLORS.len();
    let color = COLORS[index % COLORS.len()];
    let (name, price) = PRODUCTS[kind];
    let (category, tags) = DETAILS[kind];
    Product {
        index,
        sku: format!("{}-{color}", name.to_lowercase().replace(' ', "-")),
        name: format!("{name}, {color}"),
        color,
        category,
        tags,
        price: price.replace('.', "").parse().unwrap_or_default(),
        stock: (index as i64 * 37 + 11) % 90,
    }
}

pub fn customer(id: usize) -> Customer {
    let (name, email) = identity(id);
    Customer {
        id,
        name,
        email: format!("{email}@example.com"),
        city: city(id),
        created_at: NOW - (400 + pick(id, 600) as i64) * DAY,
    }
}

pub fn orders() -> impl Iterator<Item = Order> {
    (0..ORDER_COUNT).map(|index| {
        let number = FIRST_ORDER + index;
        let lines = 0..number % 3 + 1;
        // The pause is shorter than the interval, so the orders keep their sequence.
        let pause = pick(number, 170) as i64 * MINUTE;
        Order {
            number,
            // All customers have orders, because 7 does not divide their number.
            customer: number * 7 % CUSTOMER_COUNT + 1,
            status: STATUSES[number % STATUSES.len()],
            lines: lines
                .map(|line| {
                    let product = pick(number * 8 + line, PRODUCT_COUNT);
                    (product, line as i64 % 3 + 1)
                })
                .collect(),
            placed_at: NOW - (ORDER_COUNT - index) as i64 * ORDER_INTERVAL + pause,
        }
    })
}

impl Order {
    /// Returns the sum of the lines in cents.
    pub fn total(&self) -> i64 {
        let lines = self.lines.iter();
        lines
            .map(|(index, quantity)| product(*index).price * quantity)
            .sum()
    }

    /// Returns the wish of the customer. Most orders have none.
    pub fn note(&self) -> Option<&'static str> {
        match self.number % 9 {
            0 => Some("Leave the parcel at the reception"),
            4 => Some("Gift wrap"),
            _ => None,
        }
    }
}

/// Returns the address of a computer. The network 192.0.2.0/24 exists only in examples.
pub fn address(seed: usize) -> String {
    format!("192.0.2.{}", pick(seed, 254) + 1)
}

/// Writes an amount with two decimal places.
pub fn amount(cents: i64) -> String {
    format!("{}.{:02}", cents / 100, cents % 100)
}

/// Returns the year, the month, and the day of a time.
pub fn date(seconds: i64) -> (i64, i64, i64) {
    // The algorithm counts from a March, so a leap day is the last day of a year.
    let days = seconds.div_euclid(DAY) + 719_468;
    let era = days.div_euclid(146_097);
    let day = days.rem_euclid(146_097);
    let year = (day - day / 1_460 + day / 36_524 - day / 146_096) / 365;
    let day = day - (365 * year + year / 4 - year / 100);
    let month = (5 * day + 2) / 153;
    let (day, month) = (day - (153 * month + 2) / 5 + 1, (month + 2) % 12 + 1);
    (year + era * 400 + i64::from(month <= 2), month, day)
}

/// Writes a time such as `2026-12-31T09:00:00`.
pub fn time(seconds: i64) -> String {
    let (year, month, day) = date(seconds);
    let rest = seconds.rem_euclid(DAY);
    format!(
        "{year}-{month:02}-{day:02}T{:02}:{:02}:{:02}",
        rest / HOUR,
        rest / MINUTE % 60,
        rest % 60
    )
}
