//! The conditions and the commands that the menu writes, in the languages of the databases.

use yorozu_core::{Data, PlaceKind, store::neo4j::write_condition};

use super::columns::Column;

/// The number of neighbors in the graph. More of them do not fit on the screen.
const NEIGHBOR_LIMIT: usize = 100;

/// Writes the condition for all documents with a value. `None` means that the documents do not
/// have the field. Returns nothing if the language has no such condition.
pub fn condition(kind: PlaceKind, column: &Column, value: Option<&Data>) -> Option<String> {
    let variable = match kind {
        PlaceKind::Label => "n",
        PlaceKind::RelationshipType => "r",
        _ => return document_condition(column, value),
    };
    let target = match column {
        Column::Id => format!("elementId({variable})"),
        Column::From => format!("elementId(startNode({variable}))"),
        Column::To => format!("elementId(endNode({variable}))"),
        Column::Labels => return None,
        Column::Field(name) => {
            let property = format!("{variable}.{}", name_in_cypher(name));
            return write_condition(&property, value);
        }
    };
    // A new part of the graph has no identifier yet.
    write_condition(&target, Some(value?))
}

fn document_condition(column: &Column, value: Option<&Data>) -> Option<String> {
    let name = Data::text(column.sort_name()?).to_text();
    Some(match value {
        None => format!("{{{name}: {{\"$exists\": false}}}}"),
        // The condition `null` also finds the documents without the field.
        Some(Data::Null) => format!("{{{name}: {{\"$type\": \"null\"}}}}"),
        // MongoDB reads operators in an object, and a pattern in a regular expression.
        Some(value @ Data::Object(_)) => format!("{{{name}: {{\"$eq\": {}}}}}", value.to_text()),
        Some(Data::Typed(typed)) if typed.name == "RegExp" => {
            let value = Data::Typed(typed.clone()).to_text();
            format!("{{{name}: {{\"$eq\": {value}}}}}")
        }
        Some(value) => format!("{{{name}: {}}}", value.to_text()),
    })
}

/// Writes a name of a property. Backticks permit every character.
fn name_in_cypher(name: &str) -> String {
    let mut characters = name.chars();
    let is_simple = characters
        .next()
        .is_some_and(|first| first.is_alphabetic() || first == '_')
        && characters.all(|part| part.is_alphanumeric() || part == '_');
    if is_simple {
        name.to_owned()
    } else {
        format!("`{}`", name.replace('`', "``"))
    }
}

/// Writes the command for a node with its neighbors, or for a relationship with its nodes. A
/// document has no graph.
pub fn graph(document: &Data) -> Option<String> {
    let (pattern, variable, id) = match document {
        // The length 0 is the node itself, because a node can be without neighbors.
        Data::Node(node) => ("(n)-[*0..1]-()", "n", &node.id),
        Data::Relationship(relationship) => ("()-[r]->()", "r", &relationship.id),
        _ => return None,
    };
    if id.is_empty() {
        return None;
    }
    let id = Data::text(id).to_text();
    Some(format!(
        "MATCH p = {pattern}\nWHERE elementId({variable}) = {id}\nRETURN p LIMIT {NEIGHBOR_LIMIT}"
    ))
}

#[cfg(test)]
mod tests {
    use yorozu_core::Node;

    use super::*;

    #[test]
    fn a_document_condition_is_an_object() {
        let write = |value: Option<&Data>| {
            let column = Column::Field("a b".to_owned());
            condition(PlaceKind::Collection, &column, value).unwrap()
        };
        assert_eq!(write(Some(&Data::text("x\"y"))), r#"{"a b": "x\"y"}"#);
        assert_eq!(write(Some(&Data::Null)), r#"{"a b": {"$type": "null"}}"#);
        assert_eq!(write(None), r#"{"a b": {"$exists": false}}"#);
        let size = Data::Object(vec![("w".to_owned(), Data::integer(1))]);
        assert_eq!(write(Some(&size)), r#"{"a b": {"$eq": {"w": 1}}}"#);
        for text in [write(Some(&size)), write(None)] {
            assert!(Data::parse(&text).is_ok(), "{text}");
        }
    }

    #[test]
    fn a_graph_condition_names_the_variable() {
        let write = |kind, column: &str, value: Option<&Data>| {
            condition(kind, &Column::Field(column.to_owned()), value).unwrap()
        };
        let city = Data::text("Kyoto");
        assert_eq!(
            write(PlaceKind::Label, "city", Some(&city)),
            "n.city = 'Kyoto'"
        );
        let place = Data::typed("Point", [Data::text("SRID=4326;POINT (139.7 35.6)")]);
        assert_eq!(
            write(PlaceKind::Label, "place", Some(&place)),
            "n.place = point({srid: 4326, x: 139.7, y: 35.6})"
        );
        assert_eq!(
            write(PlaceKind::RelationshipType, "first name", None),
            "r.`first name` IS NULL"
        );
        let id = Data::text("4:a:1");
        assert_eq!(
            condition(PlaceKind::Label, &Column::Id, Some(&id)).unwrap(),
            "elementId(n) = '4:a:1'"
        );
        let bytes = Data::typed("Base64", [Data::text("AQID")]);
        let column = Column::Field("photo".to_owned());
        assert_eq!(condition(PlaceKind::Label, &column, Some(&bytes)), None);
        assert_eq!(condition(PlaceKind::Label, &Column::Id, None), None);
        assert_eq!(condition(PlaceKind::Label, &Column::Labels, None), None);
    }

    #[test]
    fn a_new_node_has_no_graph() {
        let node = |id: &str| {
            Data::Node(Box::new(Node {
                id: id.to_owned(),
                labels: Vec::new(),
                properties: Vec::new(),
            }))
        };
        assert_eq!(graph(&node("")), None);
        let text = graph(&node("4:a:1")).unwrap();
        assert!(text.contains(r#"elementId(n) = "4:a:1""#), "{text}");
        assert_eq!(graph(&Data::Null), None);
    }
}
