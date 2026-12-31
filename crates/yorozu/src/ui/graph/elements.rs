//! The nodes and the relationships of a graph as a table.

use yorozu_core::{Column, Data, Kind, Row, Value};

use super::model::Graph;
use crate::ui::data_tree::preview::labels;

const COLUMNS: [(&str, Kind); 7] = [
    ("Element", Kind::Text),
    ("Label or type", Kind::Text),
    ("Name", Kind::Text),
    ("From", Kind::Text),
    ("To", Kind::Text),
    ("Properties", Kind::Json),
    ("Identifier", Kind::Text),
];

/// Returns the columns, and a row for each node and each relationship. The table has the
/// elements that the picture does not draw too.
pub fn elements(graph: &Graph) -> (Vec<Column>, Vec<Row>) {
    let columns = COLUMNS.map(|(name, kind)| Column {
        name: name.to_owned(),
        type_name: String::new(),
        kind,
    });
    let text = |text: &str| Value::Text(text.to_owned());
    let nodes = graph.nodes().iter().map(|node| {
        vec![
            text("Node"),
            Value::Text(labels(&node.node.labels)),
            Value::Text(node.caption()),
            Value::Null,
            Value::Null,
            Data::Object(node.node.properties.clone()).cell(),
            text(&node.node.id),
        ]
    });
    let links = graph.links().iter().map(|link| {
        let relationship = &link.relationship;
        vec![
            text("Relationship"),
            text(&relationship.kind),
            Value::Null,
            Value::Text(graph.nodes()[link.start].caption()),
            Value::Text(graph.nodes()[link.end].caption()),
            Data::Object(relationship.properties.clone()).cell(),
            text(&relationship.id),
        ]
    });
    (columns.to_vec(), nodes.chain(links).collect())
}

#[cfg(test)]
mod tests {
    use super::{super::model::tests::*, *};

    #[test]
    fn every_element_has_a_row() {
        let values = [
            node("a", "Person", &[("name", Data::text("Ann"))]),
            link("1", "a", "b"),
        ];
        let (columns, rows) = elements(&Graph::new(&values));
        assert_eq!(rows.len(), 3);
        assert!(rows.iter().all(|row| row.len() == columns.len()));
        assert_eq!(rows[2][3], Value::Text("Ann".to_owned()));
        assert_eq!(rows[2][1], Value::Text("KNOWS".to_owned()));
    }
}
