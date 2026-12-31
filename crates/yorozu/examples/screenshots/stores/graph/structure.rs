//! Describes a label or a relationship type.

use std::collections::BTreeMap;

use yorozu_core::{Data, Place, PlaceKind, Structure};

use super::{super::listing, Graph};

/// Returns the property that the server keeps unique for a label.
fn unique_property(label: &str) -> Option<&'static str> {
    match label {
        "Customer" => Some("email"),
        "Product" => Some("sku"),
        "Category" => Some("name"),
        _ => None,
    }
}

pub fn describe(graph: &Graph, place: &Place) -> Structure {
    if place.kind == PlaceKind::Database {
        return Structure::default();
    }
    let documents: Vec<_> = graph.read(place).collect();
    let mut properties: Vec<(&str, &str, usize)> = Vec::new();
    for (name, value) in documents.iter().flat_map(|document| document.fields()) {
        match properties.iter_mut().find(|(known, _, _)| known == name) {
            Some((_, _, count)) => *count += 1,
            None => properties.push((name, type_name(value), 1)),
        }
    }
    let rows = properties.into_iter().map(|(name, kind, count)| {
        let share = count * 100 / documents.len();
        [name.to_owned(), kind.to_owned(), format!("{share}%")]
    });
    let note = format!(
        "The table comes from a sample of {} items.",
        documents.len()
    );
    let mut listings = vec![listing(
        "Properties",
        ["Property", "Types", "Share"],
        rows,
        Some(note),
    )];
    listings.push(relationships(graph, place));
    let label = place.name();
    let property = unique_property(label).filter(|_| place.kind == PlaceKind::Label);
    let mut definition = None;
    if let Some(property) = property {
        let name = format!("{}_{property}", label.to_lowercase());
        definition = Some(format!(
            "CREATE CONSTRAINT {name} FOR (n:{label}) REQUIRE n.{property} IS UNIQUE;"
        ));
        let row = [name, "Uniqueness".to_owned(), property.to_owned()];
        let columns = ["Name", "Type", "Properties"];
        listings.push(listing("Constraints", columns, [row], None));
    }
    Structure {
        listings,
        definition,
    }
}

/// Lists the relationships of a label, or the labels at the ends of a relationship type.
fn relationships(graph: &Graph, place: &Place) -> yorozu_core::Listing {
    let label = |id: &str| {
        let node = graph.nodes.iter().find(|node| node.id == id);
        node.and_then(|node| node.labels.first())
            .map_or("", String::as_str)
    };
    let mut patterns: BTreeMap<[&str; 3], usize> = BTreeMap::new();
    for step in &graph.relationships {
        let pattern = [label(&step.start), step.kind.as_str(), label(&step.end)];
        let position = if place.kind == PlaceKind::Label {
            pattern[0] == place.name() || pattern[2] == place.name()
        } else {
            pattern[1] == place.name()
        };
        if position {
            *patterns.entry(pattern).or_default() += 1;
        }
    }
    let rows = patterns.into_iter().map(|([start, kind, end], count)| {
        [start, kind, end, &count.to_string()].map(str::to_owned)
    });
    let columns = ["From", "Relationship", "To", "Count"];
    listing("Relationships", columns, rows, None)
}

/// Returns the name of a type as Neo4j writes it.
fn type_name(data: &Data) -> &'static str {
    match data {
        Data::Bool(_) => "BOOLEAN",
        Data::Number(text) if text.contains('.') => "FLOAT",
        Data::Number(_) => "INTEGER",
        Data::Text(_) => "STRING",
        Data::Array(_) => "LIST",
        Data::Typed(typed) if typed.name == "Date" => "DATE",
        Data::Typed(typed) if typed.name == "OffsetDateTime" => "ZONED DATETIME",
        _ => "ANY",
    }
}
