//! Creates the customers, the products, and the purchases.

use yorozu_core::{Data, Fields, Node, Relationship};

use super::{
    super::{
        super::CUSTOMER_COUNT,
        shop::{self, CATEGORIES, DAY, NOW, PRODUCT_COUNT, Product, pick},
    },
    Graph, ordered,
};

/// The number of orders of each customer in the graph, the newest ones. The purchases of
/// one customer then fit into a picture.
const RECENT_ORDERS: usize = 5;
/// The number of products that each customer viewed.
const VIEWS: usize = 3;
/// The identifier of the database, which is a part of each identifier.
const STORE: &str = "7c9e6679-7425-40de-944b-e07fc1f90ae7";

/// Collects the parts of the graph.
struct Builder(Graph);

impl Builder {
    fn node(&mut self, label: &str, properties: Fields) -> String {
        let id = node_id(self.0.nodes.len());
        self.0.nodes.push(Node {
            id: id.clone(),
            labels: vec![label.to_owned()],
            properties: ordered(properties),
        });
        id
    }

    fn step(&mut self, start: &str, kind: &str, end: &str, properties: Fields) {
        let id = step_id(self.0.relationships.len());
        self.0.relationships.push(Relationship {
            id,
            kind: kind.to_owned(),
            start: start.to_owned(),
            end: end.to_owned(),
            properties: ordered(properties),
        });
    }
}

pub fn node_id(number: usize) -> String {
    format!("4:{STORE}:{number}")
}

pub fn step_id(number: usize) -> String {
    format!("5:{STORE}:{number}")
}

fn fields<const N: usize>(fields: [(&str, Data); N]) -> Fields {
    fields.map(|(name, value)| (name.to_owned(), value)).into()
}

fn time(seconds: i64) -> Data {
    let text = format!("{}Z", shop::time(seconds));
    Data::typed("OffsetDateTime", [Data::Text(text)])
}

fn date(seconds: i64) -> Data {
    let text = shop::time(seconds)[..10].to_owned();
    Data::typed("Date", [Data::Text(text)])
}

/// Writes a price as a floating-point number, because Neo4j has no exact decimals.
fn price(product: &Product) -> Data {
    let text = shop::amount(product.price);
    let text = text.strip_suffix('0').unwrap_or(&text);
    Data::Number(text.to_owned())
}

pub fn create() -> Graph {
    let mut builder = Builder(Graph {
        nodes: Vec::new(),
        relationships: Vec::new(),
        next: 0,
    });
    let categories =
        CATEGORIES.map(|name| builder.node("Category", fields([("name", Data::text(name))])));
    let mut products = Vec::with_capacity(PRODUCT_COUNT);
    for product in shop::products() {
        let tags = product.tags.iter().map(|tag| Data::text(*tag));
        let id = builder.node(
            "Product",
            fields([
                ("sku", Data::text(&product.sku)),
                ("name", Data::text(&product.name)),
                ("price", price(&product)),
                ("tags", Data::Array(tags.collect())),
            ]),
        );
        let category = CATEGORIES.iter().zip(&categories);
        for (_, category) in category.filter(|(name, _)| **name == product.category) {
            builder.step(&id, "IN_CATEGORY", category, Fields::new());
        }
        products.push(id);
    }
    let mut orders: Vec<_> = shop::orders().collect();
    orders.reverse();
    for number in 1..=CUSTOMER_COUNT {
        let customer = shop::customer(number);
        let mut properties = fields([
            ("name", Data::text(&customer.name)),
            ("email", Data::text(&customer.email)),
            ("since", date(customer.created_at)),
        ]);
        if let Some(city) = customer.city {
            properties.insert(2, ("city".to_owned(), Data::text(city)));
        }
        let id = builder.node("Customer", properties);
        let recent = orders.iter().filter(|order| order.customer == number);
        for order in recent.take(RECENT_ORDERS) {
            for (product, quantity) in &order.lines {
                let purchase = fields([
                    ("order", Data::integer(order.number as i64)),
                    ("quantity", Data::integer(*quantity)),
                    ("at", time(order.placed_at)),
                ]);
                builder.step(&id, "BOUGHT", &products[*product], purchase);
            }
        }
        for view in 0..VIEWS {
            let seed = number * VIEWS + view;
            let view = fields([
                ("times", Data::integer(1 + pick(seed, 8) as i64)),
                ("last_at", time(NOW - pick(seed, 30) as i64 * DAY)),
            ]);
            builder.step(
                &id,
                "VIEWED",
                &products[pick(seed + 9, PRODUCT_COUNT)],
                view,
            );
        }
    }
    let mut graph = builder.0;
    graph.next = graph.nodes.len().max(graph.relationships.len());
    graph
}
